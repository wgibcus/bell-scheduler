//! Small windowless program carried inside the installer (never installed).
//!
//!   stop <folder>    close the Bell Scheduler running from <folder>, noting what was open
//!   start <folder>   reopen what `stop` closed, so bells keep ringing after an update
//!   remove <folder>  close it and remove its sign-in entries (a real uninstall)
//!
//! Only programs inside <folder> are touched. Schedules, settings and music are left alone.
#![windows_subsystem = "windows"]

use std::{
    env, ffi::c_void, fs, iter::once,
    os::windows::{ffi::OsStrExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
    ptr::null_mut,
    time::{Duration, Instant},
};

type Handle = *mut c_void;

#[repr(C)]
struct ProcessEntry {
    size: u32,
    usage: u32,
    pid: u32,
    heap: usize,
    module: u32,
    threads: u32,
    parent: u32,
    priority: i32,
    flags: u32,
    name: [u16; 260],
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> Handle;
    fn Process32FirstW(snapshot: Handle, entry: *mut ProcessEntry) -> i32;
    fn Process32NextW(snapshot: Handle, entry: *mut ProcessEntry) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
    fn QueryFullProcessImageNameW(process: Handle, flags: u32, name: *mut u16, size: *mut u32) -> i32;
    fn TerminateProcess(process: Handle, code: u32) -> i32;
    fn WaitForSingleObject(handle: Handle, ms: u32) -> u32;
    fn CloseHandle(handle: Handle) -> i32;
}
#[link(name = "user32")]
extern "system" {
    fn EnumWindows(callback: extern "system" fn(Handle, isize) -> i32, data: isize) -> i32;
    fn GetWindowThreadProcessId(window: Handle, pid: *mut u32) -> u32;
    fn IsWindowVisible(window: Handle) -> i32;
    fn PostMessageW(window: Handle, message: u32, w: usize, l: isize) -> i32;
}
#[link(name = "advapi32")]
extern "system" {
    fn RegGetValueW(root: Handle, key: *const u16, value: *const u16, flags: u32, kind: *mut u32, data: *mut c_void, size: *mut u32) -> i32;
    fn RegDeleteKeyValueW(root: Handle, key: *const u16, value: *const u16) -> i32;
}

const EXE: &str = "Bell Scheduler.exe";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const CURRENT_USER: Handle = 0x8000_0001_u32 as i32 as isize as Handle;
const WM_CLOSE: u32 = 0x10;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(once(0)).collect()
}

/// Programs running from inside the folder: (process id, is it the scheduler itself).
fn running(folder: &str) -> Vec<(u32, bool)> {
    let mut found = Vec::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(2, 0);
        if snapshot as isize == -1 {
            return found;
        }
        let mut entry: ProcessEntry = std::mem::zeroed();
        entry.size = std::mem::size_of::<ProcessEntry>() as u32;
        let mut more = Process32FirstW(snapshot, &mut entry);
        while more != 0 {
            let process = OpenProcess(0x1000, 0, entry.pid);
            if !process.is_null() {
                let mut name = [0u16; 1024];
                let mut size = name.len() as u32;
                if QueryFullProcessImageNameW(process, 0, name.as_mut_ptr(), &mut size) != 0 {
                    let path = String::from_utf16_lossy(&name[..size as usize]).to_lowercase();
                    if let Some(rest) = path.strip_prefix(folder) {
                        found.push((entry.pid, rest == EXE.to_lowercase()));
                    }
                }
                CloseHandle(process);
            }
            more = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    found
}

extern "system" fn collect(window: Handle, data: isize) -> i32 {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(window, &mut pid);
        if IsWindowVisible(window) != 0 {
            (*(data as *mut Vec<(u32, isize)>)).push((pid, window as isize));
        }
    }
    1
}

/// The sign-in entry written by the app's Start service button, when it points at this folder.
fn sign_in_command(folder: &str) -> Option<String> {
    let mut data = [0u16; 4096];
    let mut size = std::mem::size_of_val(&data) as u32;
    let status = unsafe {
        RegGetValueW(CURRENT_USER, wide(RUN).as_ptr(), wide("BellScheduler").as_ptr(), 2, null_mut(), data.as_mut_ptr().cast(), &mut size)
    };
    if status != 0 {
        return None;
    }
    let end = data.iter().position(|&c| c == 0).unwrap_or(data.len());
    let command = String::from_utf16_lossy(&data[..end]);
    command.trim_start_matches('"').to_lowercase().starts_with(folder).then_some(command)
}

fn schedule(folder: &str) -> Option<PathBuf> {
    sign_in_command(folder)
        .and_then(|command| command.split('"').nth(3).map(PathBuf::from))
        .or_else(|| env::var_os("BELL_SCHEDULER_FILE").map(PathBuf::from))
        .or_else(|| env::home_dir().map(|home| home.join("Music/Bell Scheduler/Config/schedule.txt")))
}

fn note() -> PathBuf {
    env::temp_dir().join("Bell Scheduler update.txt")
}

fn wait(limit: u64, mut done: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while !done() {
        if start.elapsed() > Duration::from_secs(limit) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    true
}

fn stop(folder: &str, remember: bool) {
    let _ = fs::remove_file(note());
    let programs = running(folder);
    if programs.is_empty() {
        return;
    }
    let mut windows: Vec<(u32, isize)> = Vec::new();
    unsafe { EnumWindows(collect, &mut windows as *mut _ as isize) };
    windows.retain(|(pid, _)| programs.iter().any(|(id, main)| id == pid && *main));
    let background = programs.iter().any(|(id, main)| *main && !windows.iter().any(|(pid, _)| pid == id));
    if remember {
        let mut open = String::new();
        if background {
            open += "background\n";
        }
        if !windows.is_empty() {
            open += "window\n";
        }
        let _ = fs::write(note(), open);
    }
    for (_, window) in &windows {
        unsafe { PostMessageW(*window as Handle, WM_CLOSE, 0, 0) };
    }
    // The background scheduler stops by itself when it sees this file.
    if background {
        if let Some(path) = schedule(folder).filter(|path| path.with_extension("service.lock").is_file()) {
            let _ = fs::write(path.with_extension("service.stop"), b"stop");
        }
    }
    if !wait(8, || running(folder).is_empty()) {
        for (pid, _) in running(folder) {
            unsafe {
                let process = OpenProcess(0x0010_0001, 0, pid);
                if !process.is_null() {
                    TerminateProcess(process, 0);
                    WaitForSingleObject(process, 3000);
                    CloseHandle(process);
                }
            }
        }
    }
}

fn start(folder: &Path, key: &str) {
    let Ok(open) = fs::read_to_string(note()) else { return };
    let _ = fs::remove_file(note());
    let exe = folder.join(EXE);
    // After a failed update Windows may still be putting the previous version back.
    if !wait(120, || exe.is_file()) {
        return;
    }
    for line in open.lines() {
        let mut command = Command::new(&exe);
        command.current_dir(folder);
        if line == "background" {
            command.arg("--service");
            if let Some(path) = schedule(key) {
                command.arg(path);
            }
        }
        let _ = command.creation_flags(0x0000_0008).spawn();
    }
}

fn forget_sign_in(folder: &str) {
    if sign_in_command(folder).is_some() {
        unsafe { RegDeleteKeyValueW(CURRENT_USER, wide(RUN).as_ptr(), wide("BellScheduler").as_ptr()) };
    }
    let Some(roaming) = env::var_os("APPDATA") else { return };
    let link = Path::new(&roaming).join("Microsoft/Windows/Start Menu/Programs/Startup/Bell Scheduler.lnk");
    let Ok(bytes) = fs::read(&link) else { return };
    // A shortcut stores its target as plain and as wide text; ignore letter case in both.
    let lower = bytes.to_ascii_lowercase();
    let plain = folder.as_bytes();
    let double: Vec<u8> = Path::new(folder).as_os_str().encode_wide().flat_map(u16::to_le_bytes).collect();
    if [plain, &double].iter().any(|part| lower.windows(part.len()).any(|w| w == *part)) {
        let _ = fs::remove_file(link);
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let [mode, folder] = args.as_slice() else { return };
    // The installer passes the folder as `C:\...\Bell Scheduler\.`
    let folder = folder.trim_end_matches('.').trim_end_matches('\\');
    if folder.len() < 4 {
        return;
    }
    let key = format!("{}\\", folder.to_lowercase());
    match mode.as_str() {
        "stop" => stop(&key, true),
        "start" => start(Path::new(folder), &key),
        "remove" => {
            stop(&key, false);
            forget_sign_in(&key);
        }
        _ => {}
    }
}
