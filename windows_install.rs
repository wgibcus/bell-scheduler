use crate::{
    storage,
    windows_service::install_service,
    windows_ui::{schedule_lock, system_directory, wide, MessageBoxW, ShellExecuteW},
    SETUP_PAYLOAD,
};
use std::{
    ffi::OsStr,
    fs,
    io::{self, Read},
    os::windows::{ffi::OsStrExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{self, Command},
    ptr, thread,
    time::{Duration, Instant},
};

#[link(name = "shell32")]
extern "system" {
    fn IsUserAnAdmin() -> i32;
}

const LICENSE: &[u8] = include_bytes!("../LICENSE.txt");

pub fn is_elevated() -> bool {
    unsafe { IsUserAnAdmin() != 0 }
}

pub fn launch_elevated(window: isize, arguments: &str) -> io::Result<()> {
    let exe: Vec<_> = std::env::current_exe()?
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    let result = unsafe {
        ShellExecuteW(
            window,
            wide("runas").as_ptr(),
            exe.as_ptr(),
            wide(arguments).as_ptr(),
            ptr::null(),
            1,
        )
    };
    if result <= 32 {
        return Err(io::Error::other(
            "Windows did not launch Bell Scheduler with administrator approval.",
        ));
    }
    Ok(())
}

fn dialog(window: isize, text: &str, flags: u32) -> i32 {
    unsafe {
        MessageBoxW(
            window,
            wide(text).as_ptr(),
            wide("Bell Scheduler Setup").as_ptr(),
            flags,
        )
    }
}

pub fn request(window: isize) -> bool {
    if dialog(
        window,
        "Install the Bell Scheduler Windows service?\n\n\
         Setup will close the desktop window and leave the service stopped. Reopen Bell Scheduler \
         and select Start service next to Allow through firewall when you're ready. To manage the schedule in your \
         browser while the service runs, enable browser access and save a password first.",
        0x124, // Yes/No, default No.
    ) != 6
    {
        return false;
    }
    elevate(window, true)
}

pub fn request_setup() {
    match dialog(
        0,
        "Install Bell Scheduler in Program Files and add a Start menu shortcut.\n\n\
         Yes: Install the desktop app and the Windows service. Start the service from the app when you're ready.\n\
         No: Install the desktop app for use when you sign in.\n\
         Cancel: Exit setup.\n\n\
         The GNU GPL 3.0 licence is included as LICENSE.txt.\n\
         Acknowledgements: Wayne Gibcus (wayne@gibcus.net).\n\n\
         Close any open Bell Scheduler window or tray icon before continuing. Windows will ask for administrator approval.",
        0x223, // Yes/No/Cancel, default Cancel.
    ) {
        6 => { elevate(0, true); }
        7 => { elevate(0, false); }
        _ => {}
    }
}

fn elevate(window: isize, service: bool) -> bool {
    let result = (|| {
        // Migrate data under the original user's account before requesting elevation.
        if service {
            let schedule = storage::schedule_path(true)?;
            if let Err(error) = schedule_lock(&schedule) {
                if error.raw_os_error() != Some(32) {
                    return Err(error);
                }
            }
        }
        let account = Command::new(system_directory()?.join("whoami.exe"))
            .creation_flags(0x08000000) // CREATE_NO_WINDOW
            .args(["/user", "/fo", "csv", "/nh"])
            .output()?;
        let output = String::from_utf8_lossy(&account.stdout);
        let sid = output
            .rsplit_once(',')
            .map(|(_, sid)| sid.trim().trim_matches('"'))
            .filter(|sid| account.status.success() && valid_sid(sid))
            .ok_or_else(|| io::Error::other("Could not identify your Windows user account."))?;
        let flag = if service {
            "--install-elevated"
        } else {
            "--desktop-install-elevated"
        };
        launch_elevated(window, &format!("{flag} {sid}"))
    })();
    if let Err(error) = result {
        dialog(window, &error.to_string(), 0x10);
        return false;
    }
    true
}

fn valid_sid(sid: &str) -> bool {
    sid.strip_prefix("S-1-").is_some_and(|parts| {
        parts
            .split('-')
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
    })
}

pub fn finish(owner: &OsStr, service: bool) -> bool {
    let result = owner
        .to_str()
        .filter(|sid| valid_sid(sid))
        .ok_or_else(|| io::Error::other("Setup did not receive a valid Windows user account."))
        .and_then(|owner| install(owner, service));
    match result {
        Ok(destination) => {
            let message = if service {
                "Bell Scheduler is installed and the Windows service is stopped. \
                 Open Bell Scheduler from the Start menu, then select Start service next to Allow through firewall when you're ready."
            } else {
                "Bell Scheduler is installed. Open Bell Scheduler from the Start menu."
            };
            dialog(0, &format!("{message}\n\n{}", destination.display()), 0x40);
            true
        }
        Err(error) => {
            dialog(
                0,
                &format!("Bell Scheduler setup could not finish.\n\n{error}"),
                0x10,
            );
            false
        }
    }
}

pub(super) fn installed_executable() -> io::Result<PathBuf> {
    Ok(storage::program_files_folder()?
        .join("Bell Scheduler")
        .join("bell-scheduler.exe"))
}

fn install(owner: &str, service: bool) -> io::Result<PathBuf> {
    let destination = installed_executable()?;
    if !service {
        install_program(&destination)?;
        return Ok(destination);
    }

    let schedule = storage::schedule_path(false)?;
    let data = schedule.parent().unwrap().parent().unwrap();
    let acl_tool = system_directory()?.join("icacls.exe");

    install_service(&destination, || {
        storage::prepare_folders(data)?;
        let deadline = Instant::now() + Duration::from_secs(10);
        let _lock = loop {
            match schedule_lock(&schedule) {
                Ok(lock) => break lock,
                Err(error) if error.raw_os_error() == Some(32) => {
                    if Instant::now() >= deadline {
                        return Err(io::Error::other("Close any open Bell Scheduler window or tray icon, then run setup again."));
                    }
                    thread::sleep(Duration::from_millis(100));
                }
                Err(error) => return Err(error),
            }
        };
        // Both the desktop user and Local Service need to edit files created by the other.
        let owner_grant = format!("*{owner}:(OI)(CI)M");
        let permissions = Command::new(acl_tool)
            .creation_flags(0x08000000) // CREATE_NO_WINDOW
            .arg(data)
            .args(["/grant", "*S-1-5-19:(OI)(CI)M", &owner_grant, "/q"])
            .output()?;
        if !permissions.status.success() {
            return Err(io::Error::other(format!(
                "Could not give the service access to saved data in {} (icacls exit status {}).",
                data.display(), permissions.status
            )));
        }
        install_program(&destination)
    }).map_err(|error| {
        io::Error::other(format!("{error}\n\nService log: {}", schedule.with_file_name("service-error.txt").display()))
    })?;
    Ok(destination)
}

fn install_program(destination: &Path) -> io::Result<()> {
    fs::create_dir_all(destination.parent().unwrap())?;
    if let Some(payload) = SETUP_PAYLOAD {
        copy_executable(payload, destination)?;
    } else {
        let source = std::env::current_exe()?;
        if !fs::canonicalize(destination).is_ok_and(|installed| {
            fs::canonicalize(&source).is_ok_and(|running| installed == running)
        }) {
            copy_executable(fs::File::open(source)?, destination)?;
        }
    }
    fs::write(destination.with_file_name("LICENSE.txt"), LICENSE)?;
    start_menu_shortcut(destination)
}

fn start_menu_shortcut(destination: &Path) -> io::Result<()> {
    let powershell = system_directory()?.join("WindowsPowerShell/v1.0/powershell.exe");
    let output = Command::new(powershell)
        .creation_flags(0x08000000)
        .args(["-NoProfile", "-NonInteractive", "-Command"])
        .arg(
            "$ErrorActionPreference = 'Stop'; \
             $programs = [Environment]::GetFolderPath('CommonPrograms'); \
             $shell = New-Object -ComObject WScript.Shell; \
             $shortcut = $shell.CreateShortcut((Join-Path $programs 'Bell Scheduler.lnk')); \
             $shortcut.TargetPath = $env:BELL_SCHEDULER_INSTALL_EXE; \
             $shortcut.WorkingDirectory = Split-Path -LiteralPath $shortcut.TargetPath; \
             $shortcut.Save()",
        )
        .env("BELL_SCHEDULER_INSTALL_EXE", destination)
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "Could not add Bell Scheduler to the Start menu.\n{}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(())
}

fn copy_executable(mut source: impl Read, destination: &Path) -> io::Result<()> {
    let staged = destination.with_extension(format!("{}.tmp", process::id()));
    let mut output = fs::File::create_new(&staged)?;
    let copied = io::copy(&mut source, &mut output).and_then(|_| output.sync_all());
    drop(output);
    let result = copied.and_then(|_| {
        fs::rename(&staged, destination).map_err(|error| {
            if matches!(error.raw_os_error(), Some(5 | 32)) {
                return io::Error::other(
                    "Could not replace the installed app. Close Bell Scheduler and stop its Windows service before retrying.",
                );
            }
            error
        })
    });
    if result.is_err() {
        let _ = fs::remove_file(staged);
    }
    result
}
