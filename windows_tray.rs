use super::{app_icon, wide, DestroyWindow, Handle, ShowWindow};
use std::{mem, sync::OnceLock};

pub(super) const MESSAGE: u32 = 0x8001; // WM_APP + 1
const ICON_ID: u32 = 1;
const OPEN: usize = 1;
const EXIT: usize = 2;
static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();

#[repr(C)]
struct IconData {
    size: u32,
    window: Handle,
    id: u32,
    flags: u32,
    callback: u32,
    icon: Handle,
    tip: [u16; 128],
    state: u32,
    state_mask: u32,
    info: [u16; 256],
    version: u32,
    info_title: [u16; 64],
    info_flags: u32,
    guid: [u32; 4],
    balloon_icon: Handle,
}

#[repr(C)]
#[derive(Default)]
struct Point {
    x: i32,
    y: i32,
}

#[link(name = "shell32")]
extern "system" {
    fn Shell_NotifyIconW(action: u32, data: &IconData) -> i32;
}

#[link(name = "user32")]
extern "system" {
    fn AppendMenuW(menu: Handle, flags: u32, id: usize, label: *const u16) -> i32;
    fn CreatePopupMenu() -> Handle;
    fn DestroyMenu(menu: Handle) -> i32;
    fn GetCursorPos(point: &mut Point) -> i32;
    fn IsIconic(window: Handle) -> i32;
    fn IsWindowVisible(window: Handle) -> i32;
    fn PostMessageW(window: Handle, message: u32, wparam: usize, lparam: isize) -> i32;
    fn RegisterWindowMessageW(name: *const u16) -> u32;
    fn SetForegroundWindow(window: Handle) -> i32;
    fn TrackPopupMenu(
        menu: Handle,
        flags: u32,
        x: i32,
        y: i32,
        reserved: i32,
        window: Handle,
        excluded: *const super::Rect,
    ) -> i32;
}

fn icon_data(window: Handle) -> IconData {
    let mut data: IconData = unsafe { mem::zeroed() };
    data.size = mem::size_of::<IconData>() as u32;
    data.window = window;
    data.id = ICON_ID;
    data
}

pub(super) fn init() {
    TASKBAR_CREATED.get_or_init(|| unsafe {
        RegisterWindowMessageW(wide("TaskbarCreated").as_ptr())
    });
}

fn add(window: Handle) -> bool {
    let mut data = icon_data(window);
    data.flags = 0x87; // NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP
    data.callback = MESSAGE;
    data.icon = app_icon(16);
    let tip = wide("Bell Scheduler");
    data.tip[..tip.len()].copy_from_slice(&tip);
    unsafe {
        if data.icon == 0 || Shell_NotifyIconW(0, &data) == 0 {
            return false;
        }
        data.version = 4; // NOTIFYICON_VERSION_4
        Shell_NotifyIconW(4, &data); // NIM_SETVERSION
    }
    true
}

pub(super) fn remove(window: Handle) {
    unsafe { Shell_NotifyIconW(2, &icon_data(window)) }; // NIM_DELETE
}

pub(super) fn minimize(window: Handle) {
    if add(window) {
        unsafe { ShowWindow(window, 0) }; // SW_HIDE
    }
}

pub(super) fn is_taskbar_created(message: u32) -> bool {
    message != 0 && TASKBAR_CREATED.get() == Some(&message)
}

pub(super) fn taskbar_created(window: Handle) {
    unsafe {
        if IsIconic(window) != 0 && IsWindowVisible(window) == 0 && !add(window) {
            ShowWindow(window, 7); // SW_SHOWMINNOACTIVE
        }
    }
}

fn restore(window: Handle) {
    remove(window);
    unsafe {
        ShowWindow(window, 9); // SW_RESTORE
        SetForegroundWindow(window);
    }
}

pub(super) fn callback(window: Handle, wparam: usize, lparam: isize) {
    match lparam as u16 {
        0x0400 | 0x0401 | 0x0203 => restore(window), // NIN_SELECT, NIN_KEYSELECT, WM_LBUTTONDBLCLK
        0x007b => menu(window, Point {
            x: wparam as i16 as i32,
            y: (wparam >> 16) as i16 as i32,
        }),
        0x0205 => {
            let mut point = Point::default();
            if unsafe { GetCursorPos(&mut point) } != 0 {
                menu(window, point);
            }
        }
        _ => {}
    }
}

fn menu(window: Handle, point: Point) {
    unsafe {
        let menu = CreatePopupMenu();
        if menu == 0 {
            return;
        }
        AppendMenuW(menu, 0, OPEN, wide("Open Bell Scheduler").as_ptr());
        AppendMenuW(menu, 0, EXIT, wide("Exit").as_ptr());
        SetForegroundWindow(window);
        // TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON
        let choice = TrackPopupMenu(menu, 0x0182, point.x, point.y, 0, window, std::ptr::null());
        PostMessageW(window, 0, 0, 0);
        DestroyMenu(menu);
        match choice as usize {
            OPEN => restore(window),
            EXIT => { DestroyWindow(window); }
            _ => {}
        }
    }
}
