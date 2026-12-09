#[path = "windows_music.rs"]
pub(crate) mod audio;
#[path = "windows_help.rs"]
mod help;
#[path = "windows_theme.rs"]
mod theme;
#[path = "windows_tray.rs"]
mod tray;

use crate::{
    music::{self, Announcement, Settings, Slot, Source},
    schedule::{self, Bell, Clock, Ringer, Sound, DAYS, SOUNDS},
};
use crate::{web::Browser, web_password::Verifier, windows_service};
use std::{
    ffi::c_void,
    fs, io,
    net::{IpAddr, UdpSocket},
    os::windows::ffi::{OsStrExt, OsStringExt},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    ptr,
    sync::mpsc,
    time::{Duration, Instant},
};

type Handle = isize;
type WindowProc = unsafe extern "system" fn(Handle, u32, usize, isize) -> isize;
type SubclassProc = unsafe extern "system" fn(Handle, u32, usize, isize, usize, usize) -> isize;

#[repr(C)]
struct WindowClass {
    style: u32,
    procedure: WindowProc,
    class_extra: i32,
    window_extra: i32,
    instance: Handle,
    icon: Handle,
    cursor: Handle,
    background: Handle,
    menu: *const u16,
    name: *const u16,
}

#[repr(C)]
#[derive(Default)]
struct Message {
    window: Handle,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    x: i32,
    y: i32,
    private: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct MinMaxInfo {
    reserved: [i32; 2],
    max_size: [i32; 2],
    max_position: [i32; 2],
    min_track_size: [i32; 2],
    max_track_size: [i32; 2],
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> Handle;
    fn SetThreadExecutionState(flags: u32) -> u32;
    fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
}

struct KeepAwake;

impl KeepAwake {
    const CONTINUOUS: u32 = 0x8000_0000;
    const SYSTEM_REQUIRED: u32 = 0x0000_0001;

    fn acquire() -> Option<Self> {
        (unsafe { SetThreadExecutionState(Self::CONTINUOUS | Self::SYSTEM_REQUIRED) } != 0)
            .then_some(Self)
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        unsafe { SetThreadExecutionState(Self::CONTINUOUS) };
    }
}

#[link(name = "shell32")]
extern "system" {
    pub(crate) fn ShellExecuteW(
        window: Handle,
        verb: *const u16,
        file: *const u16,
        parameters: *const u16,
        directory: *const u16,
        show: i32,
    ) -> Handle;
}

#[link(name = "ole32")]
extern "system" {
    fn OleInitialize(reserved: *mut c_void) -> i32;
    fn OleUninitialize();
}

#[link(name = "comctl32")]
extern "system" {
    fn SetWindowSubclass(window: Handle, proc: SubclassProc, id: usize, data: usize) -> i32;
    fn RemoveWindowSubclass(window: Handle, proc: SubclassProc, id: usize) -> i32;
    fn DefSubclassProc(window: Handle, message: u32, wparam: usize, lparam: isize) -> isize;
}

#[link(name = "user32")]
extern "system" {
    fn DialogBoxParamW(
        instance: Handle, template: *const u16, owner: Handle, procedure: WindowProc, parameter: isize,
    ) -> isize;
    fn EnableWindow(window: Handle, enabled: i32) -> i32;
    fn EndDialog(window: Handle, result: isize) -> i32;
    fn RegisterClassW(class: &WindowClass) -> u16;
    fn LoadCursorW(instance: Handle, cursor: *const u16) -> Handle;
    fn SetCursor(cursor: Handle) -> Handle;
    fn LoadImageW(
        instance: Handle,
        name: *const u16,
        kind: u32,
        width: i32,
        height: i32,
        flags: u32,
    ) -> Handle;
    fn CreateWindowExW(
        extra: u32,
        class: *const u16,
        title: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: Handle,
        menu: Handle,
        instance: Handle,
        parameter: *const c_void,
    ) -> Handle;
    fn DefWindowProcW(window: Handle, message: u32, wparam: usize, lparam: isize) -> isize;
    fn GetWindowLongPtrW(window: Handle, index: i32) -> isize;
    fn SetWindowLongPtrW(window: Handle, index: i32, value: isize) -> isize;
    fn ShowWindow(window: Handle, state: i32) -> i32;
    fn SetFocus(window: Handle) -> Handle;
    fn GetClientRect(window: Handle, rect: &mut Rect) -> i32;
    fn AdjustWindowRectEx(rect: &mut Rect, style: u32, menu: i32, extra: u32) -> i32;
    fn InvalidateRect(window: Handle, rect: *const Rect, erase: i32) -> i32;
    fn RedrawWindow(window: Handle, rect: *const Rect, region: Handle, flags: u32) -> i32;
    fn SetWindowPos(
        window: Handle,
        after: Handle,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        flags: u32,
    ) -> i32;
    fn UpdateWindow(window: Handle) -> i32;
    fn DestroyWindow(window: Handle) -> i32;
    fn SetTimer(window: Handle, id: usize, interval: u32, callback: usize) -> usize;
    fn GetMessageW(message: &mut Message, window: Handle, min: u32, max: u32) -> i32;
    fn IsDialogMessageW(window: Handle, message: &mut Message) -> i32;
    fn TranslateMessage(message: &Message) -> i32;
    fn DispatchMessageW(message: &Message) -> isize;
    fn PostQuitMessage(code: i32);
    fn PostMessageW(window: Handle, message: u32, wparam: usize, lparam: isize) -> i32;
    fn SendMessageW(window: Handle, message: u32, wparam: usize, lparam: isize) -> isize;
    fn GetDlgItem(window: Handle, id: i32) -> Handle;
    fn SetWindowTextW(window: Handle, text: *const u16) -> i32;
    fn GetWindowTextLengthW(window: Handle) -> i32;
    fn GetWindowTextW(window: Handle, text: *mut u16, capacity: i32) -> i32;
    pub(crate) fn MessageBoxW(window: Handle, text: *const u16, title: *const u16, flags: u32) -> i32;
}

const WM_COMMAND: u32 = 0x0111;
const WM_TIMER: u32 = 0x0113;
const WM_DESTROY: u32 = 2;
const WM_SIZE: u32 = 5;
const WM_GETMINMAXINFO: u32 = 0x0024;
const WM_SETICON: u32 = 0x0080;
const WM_CTLCOLOREDIT: u32 = 0x0133;
const APP_ICON: usize = 1;
const SIZE_MINIMIZED: usize = 1;
const USER_DATA: i32 = -21;
const LAYOUT_DATA: i32 = 0;
const WINDOW_STYLE: u32 = 0x00cf0000; // WS_OVERLAPPEDWINDOW
const DESIGN_WIDTH: i32 = 888;
const DESIGN_HEIGHT: i32 = 754;
const CHILD: u32 = 0x50000000;
const INPUT: u32 = 0x00010000;
const BORDER: u32 = 0x00800000;
const SS_RIGHT: u32 = 2;
const SS_NOTIFY: u32 = 0x0100;
const ARM: u16 = 101;
const SHORT: u16 = 102;
const LIST: u16 = 103;
const ADD: u16 = 104;
const SAVE: u16 = 105;
const DELETE: u16 = 106;
const PREVIEW: u16 = 107;
const FILTER: u16 = 108;
const BROWSER_OPEN: u16 = 109;
const BROWSER_SAVE: u16 = 110;
const BROWSER_STOP: u16 = 111;
const RING: u16 = 112;
const ADD_TRACKS: u16 = 113;
const REMOVE_TRACK: u16 = 114;
const BROWSER_FIREWALL: u16 = 115;
const BELL_SOUND: u16 = 116;
const CANCEL_BELL: u16 = 117;
const BROWSER_PORT_SAVE: u16 = 118;
const EMERGENCY: u16 = 120;
const EMERGENCY_SETTINGS: u16 = 125;
const CHOOSE_ALARM: u16 = 126;
const RESET_ALARM: u16 = 127;
const SAVE_EMERGENCIES: u16 = 128;
const CANCEL_EMERGENCIES: u16 = 129;
const BELL_TIME: u16 = 130;
const PLAY_MUSIC: u16 = 131;
const MINIMISE_TO_TRAY: u16 = 132;
const HELP: u16 = 133;
const HELP_TOPIC: u16 = 134;
const INSTALL_SERVICE: u16 = 135;
const START_SERVICE: u16 = 136;
const CUSTOM_BELL_SOUND: usize = SOUNDS.len() + 1;
const CBN_SELENDOK: usize = 9;
const LBN_DBLCLK: usize = 2;
const EN_CHANGE: usize = 0x0300;

pub(crate) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

pub(crate) fn system_directory() -> io::Result<PathBuf> {
    let mut system = [0u16; 260];
    let length = unsafe { GetSystemDirectoryW(system.as_mut_ptr(), system.len() as u32) } as usize;
    if length == 0 || length >= system.len() {
        return Err(io::Error::other("Could not locate the Windows system directory."));
    }
    Ok(PathBuf::from(std::ffi::OsString::from_wide(&system[..length])))
}

fn send(window: Handle, message: u32, wparam: usize, lparam: isize) -> isize {
    unsafe { SendMessageW(window, message, wparam, lparam) }
}

fn set_text(window: Handle, text: &str) {
    unsafe { SetWindowTextW(window, wide(text).as_ptr()) };
}

fn read_text(window: Handle) -> String {
    let mut text = vec![0; unsafe { GetWindowTextLengthW(window) }.max(0) as usize + 1];
    let count = unsafe { GetWindowTextW(window, text.as_mut_ptr(), text.len() as i32) };
    String::from_utf16_lossy(&text[..count.max(0) as usize])
}

fn set_checked(window: Handle, checked: bool) {
    send(window, 0x00F1, usize::from(checked), 0);
}

fn checked(window: Handle) -> bool {
    send(window, 0x00F0, 0, 0) == 1
}

pub(crate) fn message(window: Handle, text: &str, flags: u32) -> i32 {
    let confirm = flags & 0xf == 4;
    let (title, body) = if confirm {
        (text, "This bell will be removed from the schedule.")
    } else {
        ("Bell Scheduler", text)
    };
    let result = unsafe { theme::prompt(window, title, body, confirm) };
    if result >= 0 {
        return if confirm && result == 1 { 6 } else { 2 };
    }
    unsafe {
        MessageBoxW(
            window,
            wide(text).as_ptr(),
            wide("Bell Scheduler").as_ptr(),
            flags,
        )
    }
}

fn control(
    parent: Handle,
    class: &str,
    label: &str,
    style: u32,
    id: u16,
    bounds: [i32; 4],
) -> Handle {
    let [x, y, width, height] = bounds;
    let window = unsafe {
        CreateWindowExW(
            0,
            wide(class).as_ptr(),
            wide(label).as_ptr(),
            CHILD | style,
            x,
            y,
            width,
            height,
            parent,
            id as isize,
            GetModuleHandleW(ptr::null()),
            ptr::null(),
        )
    };
    send(window, 0x0030, theme::font(id) as usize, 1);
    if class == "EDIT" {
        send(window, 0x00d3, 3, (7 << 16) | 7);
    }
    window
}

unsafe extern "system" fn help_link_proc(
    link: Handle,
    msg: u32,
    wparam: usize,
    lparam: isize,
    id: usize,
    _data: usize,
) -> isize {
    match msg {
        0x0020 => {
            SetCursor(LoadCursorW(0, 32649 as *const u16)); // IDC_HAND
            return 1;
        }
        0x0007 | 0x0008 => {
            InvalidateRect(link, ptr::null(), 1); // WM_SETFOCUS / WM_KILLFOCUS
        }
        0x0082 => {
            RemoveWindowSubclass(link, help_link_proc, id); // WM_NCDESTROY
        }
        _ => {}
    }
    DefSubclassProc(link, msg, wparam, lparam)
}

#[derive(Clone, Copy)]
struct LayoutScale {
    x: f64,
    y: f64,
}

impl LayoutScale {
    fn for_window(window: Handle) -> Self {
        let mut client = Rect::default();
        unsafe { GetClientRect(window, &mut client) };
        Self {
            x: f64::from(client.right) / f64::from(DESIGN_WIDTH),
            y: f64::from(client.bottom) / f64::from(DESIGN_HEIGHT),
        }
    }

    fn bounds(self, [left, top, width, height]: [i32; 4]) -> [i32; 4] {
        let scale_x = |value| (f64::from(value) * self.x).round() as i32;
        let scale_y = |value| (f64::from(value) * self.y).round() as i32;
        let x = scale_x(left);
        let y = scale_y(top);
        [x, y, scale_x(left + width) - x, scale_y(top + height) - y]
    }

    fn percent(self) -> i32 {
        (self.x.min(self.y) * 100.0).round() as i32
    }
}

struct PlacedControl {
    window: Handle,
    id: u16,
    bounds: [i32; 4],
    combo: bool,
    edit: bool,
}

#[derive(Default)]
struct Layout {
    controls: Vec<PlacedControl>,
    fonts: Option<(i32, theme::Fonts)>,
}

impl Layout {
    fn resize(&mut self, window: Handle) {
        let scale = LayoutScale::for_window(window);
        let percent = scale.percent();
        if percent == 0 {
            return;
        }
        let font_changed = self.fonts.as_ref().map_or(100, |(percent, _)| *percent) != percent;
        let new_fonts = (font_changed && percent != 100).then(|| theme::Fonts::new(percent));
        for control in &self.controls {
            if font_changed {
                let font = new_fonts.as_ref().map_or_else(
                    || theme::font(control.id),
                    |fonts| fonts.for_control(control.id),
                );
                send(control.window, 0x0030, font as usize, 0); // WM_SETFONT
                if control.edit {
                    let margin = ((7 * percent + 50) / 100) as isize;
                    send(control.window, 0x00d3, 3, (margin << 16) | margin);
                }
            }
            if control.id == LIST {
                send(control.window, 0x01a0, 0, (35.0 * scale.y).round() as isize);
            }
            if control.combo {
                let item_height = ((19 * percent + 50) / 100) as isize;
                send(control.window, 0x0153, usize::MAX, item_height);
                send(control.window, 0x0153, 0, item_height);
            }
            let [x, y, width, height] = scale.bounds(control.bounds);
            unsafe {
                // SWP_NOZORDER | SWP_NOREDRAW | SWP_NOACTIVATE
                SetWindowPos(control.window, 0, x, y, width, height, 0x001c);
            }
        }
        if font_changed {
            self.fonts = new_fonts.map(|fonts| (percent, fonts));
        }
        unsafe {
            // RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN
            RedrawWindow(window, ptr::null(), 0, 0x0085);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    Emergency,
    BellEditor,
    EmergencySettings,
}

struct AnnouncementFields {
    label: Handle,
    text: Handle,
    voice: Handle,
}

pub(crate) struct Desk {
    window: Handle,
    service: bool,
    pub(crate) data: PathBuf,
    pub(crate) bells: Vec<Bell>,
    pub(crate) settings: Settings,
    pub(crate) armed: bool,
    ringer: Ringer,
    audio_tx: mpsc::Sender<String>,
    audio_rx: mpsc::Receiver<String>,
    playlist: Handle,
    schedule_controls: Vec<Handle>,
    help_controls: [Handle; 4],
    showing_help: bool,
    start_service: bool,
    playlist_enabled: Handle,
    playlist_minutes: Handle,
    picker: Option<mpsc::Receiver<audio::Import>>,
    bell_picker: Option<mpsc::Receiver<audio::BellChoice>>,
    bell_file: Option<PathBuf>,
    bell_sound_selection: usize,
    music: audio::Playback,
    play_music_button: Handle,
    visible: Vec<usize>,
    selected: Option<usize>,
    list: Handle,
    filter: Handle,
    title: Handle,
    editor_controls: Vec<Handle>,
    emergency_controls: Vec<Handle>,
    emergency_buttons: [Handle; 4],
    emergency_settings_controls: Vec<Handle>,
    emergency_settings_button: Handle,
    announcement_fields: [AnnouncementFields; 4],
    alarm_name: Handle,
    alarm_file: Option<PathBuf>,
    emergency_playback: Option<mpsc::Receiver<Result<(), String>>>,
    add_button: Handle,
    delete_button: Handle,
    panel: Panel,
    time: Handle,
    time_invalid: bool,
    status: Handle,
    clock: Handle,
    ip_label: Handle,
    ip: Option<IpAddr>,
    last_ip_check: Instant,
    next: Handle,
    name: Handle,
    enabled: Handle,
    arm: Handle,
    short: Handle,
    days: [Handle; 8],
    sound: Handle,
    pub(crate) browser: Browser,
    browser_address: Handle,
    browser_port: u16,
    port_input: Handle,
    password: Handle,
    repeat: Handle,
}

impl Desk {
    fn new(window: Handle, screenshot: bool, service: bool, layout: &mut Layout, path: PathBuf) -> Self {
        let saved = if screenshot {
            Ok((true, schedule::examples(), Settings::default()))
        } else {
            schedule::load(&path)
        };
        let (armed, mut bells, settings, status) = match saved {
            Ok((armed, mut bells, mut settings)) => {
                let status = if screenshot || service {
                    String::new()
                } else {
                    crate::storage::adopt_saved_audio(&path, armed, &mut bells, &mut settings)
                        .unwrap_or_else(|error| Some(format!("Could not save copied audio paths. {error}")))
                        .unwrap_or_default()
                };
                (armed, bells, settings, status)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => (
                true,
                schedule::examples(),
                Settings::default(),
                String::new(),
            ),
            Err(error) => (
                false,
                Vec::new(),
                Settings::default(),
                format!("Could not load your schedule. {error}"),
            ),
        };
        bells.sort_by_key(|bell| bell.minute);
        let controls = std::cell::RefCell::new(&mut layout.controls);
        let control = |class, label, style, id, bounds| {
            let child = control(window, class, label, style, id, bounds);
            controls.borrow_mut().push(PlacedControl {
                window: child,
                id,
                bounds,
                combo: class == "COMBOBOX",
                edit: class == "EDIT",
            });
            child
        };
        let label = |text, bounds| control("STATIC", text, 0, 0, bounds);
        let button = |text, id, bounds| control("BUTTON", text, theme::BUTTON, id, bounds);
        let checkbox = |text, id, bounds| control("BUTTON", text, INPUT | 3, id, bounds);
        let edit = |bounds| control("EDIT", "", INPUT | BORDER | 0x80, 0, bounds);
        let combo = |id, bounds| control("COMBOBOX", "", INPUT | 3 | 0x00200000, id, bounds);

        let heading = |text, bounds| control("STATIC", text, 0, theme::HEADING, bounds);
        let banner = |text, id, bounds| control("STATIC", text, 0, id, bounds);
        banner("Bell Scheduler", theme::HERO_TITLE, [91, 26, 250, 34]);
        let clock = control("STATIC", "", SS_RIGHT, theme::HERO_CLOCK, [451, 24, 400, 34]);
        let ip = local_ip();
        let ip_caption = ip_text(ip);
        let ip_label = control("STATIC", &ip_caption, SS_RIGHT, theme::HERO_IP, [451, 58, 400, 22]);
        let next = banner("", theme::HERO_NEXT, [36, 83, 710, 26]);
        let help_link = control("STATIC", "Help", INPUT | SS_RIGHT | SS_NOTIFY, HELP, [756, 83, 95, 22]);
        unsafe { SetWindowSubclass(help_link, help_link_proc, 0, 0) };
        let arm = checkbox("Schedule active", ARM, [32, 136, 155, 28]);
        let short = checkbox("Use Short Day today", SHORT, [188, 136, 169, 28]);
        let minimise_to_tray = checkbox("Minimise to system tray", MINIMISE_TO_TRAY, [362, 136, 178, 28]);
        set_checked(minimise_to_tray, settings.minimise_to_tray);
        button("Ring bell now", RING, [705, 133, 150, 33]);
        let play_music_button = button("Play music now", PLAY_MUSIC, [545, 133, 150, 33]);

        let schedule_start = controls.borrow().len();
        heading("Bell schedule", [33, 200, 180, 25]);
        let add_button = button("New bell", ADD, [216, 198, 110, 30]);
        let filter = combo(FILTER, [337, 198, 144, 240]);
        for text in ["All days"].into_iter().chain(DAYS) {
            send(filter, 0x0143, 0, wide(text).as_ptr() as isize);
        }
        send(filter, 0x014e, 0, 0);
        let list = control(
            "LISTBOX",
            "",
            INPUT | BORDER | 0x00200151, // Scrollbar, fixed owner-draw rows, strings and notifications.
            LIST,
            [33, 236, 448, 190],
        );
        send(list, 0x01a0, 0, 35);
        label("Double-click a bell to edit it.", [33, 433, 448, 21]);
        heading("Music playlist", [33, 460, 220, 23]);
        let playlist = control(
            "LISTBOX",
            "",
            INPUT | BORDER | 0x00200101,
            0,
            [33, 486, 306, 76],
        );
        button("Add audio…", ADD_TRACKS, [349, 486, 132, 30]);
        button("Remove track", REMOVE_TRACK, [349, 526, 132, 30]);
        let schedule_controls = controls.borrow()[schedule_start..]
            .iter()
            .map(|control| control.window)
            .collect();

        let help_heading = heading("User guide", [33, 200, 180, 25]);
        let help_topic = combo(HELP_TOPIC, [216, 198, 265, 240]);
        for (title, _) in help::TOPICS {
            send(help_topic, 0x0143, 0, wide(title).as_ptr() as isize);
        }
        send(help_topic, 0x014e, 0, 0);
        // WS_VSCROLL | ES_READONLY | ES_AUTOVSCROLL | ES_MULTILINE
        let help_text = control("EDIT", "", INPUT | BORDER | 0x00200844, 0, [33, 236, 448, 286]);
        let install_service = button("Install Windows service…", INSTALL_SERVICE, [33, 532, 216, 30]);
        let help_controls = [help_heading, help_topic, help_text, install_service];
        for control in help_controls {
            unsafe { ShowWindow(control, 0) };
        }
        help::show_topic(help_text, 0);

        let editor_start = controls.borrow().len();
        let title = heading("New bell", [528, 200, 320, 25]);
        label("Name", [528, 236, 230, 20]);
        let name = edit([528, 259, 326, 27]);
        label("Time (24-hour)", [528, 298, 230, 20]);
        let time = control("EDIT", "", INPUT | BORDER | 0x80, BELL_TIME, [528, 322, 116, 27]);
        let enabled = checkbox("Bell enabled", 0, [670, 322, 160, 27]);
        label("Days", [528, 361, 230, 20]);
        let days = std::array::from_fn(|index| {
            checkbox(
                DAYS[index],
                0,
                [
                    528 + (index % 4) as i32 * 82,
                    383 + (index / 4) as i32 * 26,
                    if index % 4 == 3 { 94 } else { 81 },
                    25,
                ],
            )
        });
        label("Bell sound", [528, 440, 200, 20]);
        let sound = combo(BELL_SOUND, [528, 465, 218, 235]);
        button("Preview", PREVIEW, [756, 462, 98, 30]);
        let playlist_enabled = checkbox("Play playlist before bell", 0, [528, 496, 200, 26]);
        let playlist_minutes = edit([729, 496, 47, 25]);
        label("minutes", [782, 498, 72, 23]);
        button("Save bell", SAVE, [528, 528, 110, 32]);
        let delete_button = button("Delete bell", DELETE, [648, 528, 110, 32]);
        button("Cancel", CANCEL_BELL, [768, 528, 86, 32]);
        let editor_controls = controls.borrow()[editor_start..]
            .iter()
            .map(|control| control.window)
            .collect();

        let emergency_heading = heading("Emergency", [528, 200, 185, 25]);
        let emergency_settings_button = button("Settings…", EMERGENCY_SETTINGS, [726, 198, 128, 30]);
        let alarm_button = button("Emergency alarm", EMERGENCY, [528, 236, 326, 48]);
        let emergency_buttons = std::array::from_fn(|index| {
            button(
                &settings.announcements[index].label,
                EMERGENCY + 1 + index as u16,
                [528, 301 + index as i32 * 65, 326, 48],
            )
        });
        let emergency_controls = [emergency_heading, emergency_settings_button, alarm_button]
            .into_iter()
            .chain(emergency_buttons)
            .collect();

        let settings_start = controls.borrow().len();
        heading("Emergency settings", [528, 200, 320, 25]);
        let alarm_name = label("", [528, 242, 151, 24]);
        button("Choose audio…", CHOOSE_ALARM, [682, 234, 110, 29]);
        button("Reset", RESET_ALARM, [798, 234, 56, 29]);
        label("Button name and spoken message", [528, 268, 224, 20]);
        label("Voice", [756, 268, 97, 20]);
        let announcement_fields = std::array::from_fn(|index| {
            let y = 287 + index as i32 * 59;
            let name = edit([528, y, 220, 25]);
            let voice = combo(0, [756, y, 98, 90]);
            for name in ["Female", "Male"] {
                send(voice, 0x0143, 0, wide(name).as_ptr() as isize);
            }
            let text = control("EDIT", "", INPUT | BORDER | 0x44, 0, [528, y + 27, 326, 30]);
            send(name, 0x00c5, 40, 0); // EM_SETLIMITTEXT
            send(text, 0x00c5, 2000, 0);
            AnnouncementFields { label: name, text, voice }
        });
        button("Save settings", SAVE_EMERGENCIES, [528, 529, 128, 31]);
        button("Cancel", CANCEL_EMERGENCIES, [666, 529, 86, 31]);
        let emergency_settings_controls = controls.borrow()[settings_start..]
            .iter()
            .map(|control| control.window)
            .collect();

        heading("Browser settings", [33, 599, 200, 25]);
        label("Password", [33, 633, 76, 24]);
        label("Repeat password", [312, 633, 130, 24]);
        let password = control("EDIT", "", INPUT | BORDER | 0xa0, 0, [112, 629, 180, 27]);
        let repeat = control("EDIT", "", INPUT | BORDER | 0xa0, 0, [442, 629, 180, 27]);
        label("Port", [642, 633, 36, 24]);
        let port_input = edit([681, 629, 62, 27]);
        button("Save port", BROWSER_PORT_SAVE, [753, 628, 102, 29]);
        button("Open browser", BROWSER_OPEN, [33, 664, 124, 31]);
        button("Save password and open", BROWSER_SAVE, [168, 664, 188, 31]);
        button("Turn off browser access", BROWSER_STOP, [368, 664, 181, 31]);
        button(
            "Allow through firewall",
            BROWSER_FIREWALL,
            [561, 664, 180, 31],
        );
        button("Start service", START_SERVICE, [753, 664, 102, 31]);
        let browser_address = label(
            "Open the browser on this PC, or save a password for local network access.",
            [33, 701, 821, 22],
        );
        let status_handle = banner(&status, theme::STATUS, [33, 730, 821, 24]);

        let (audio_tx, audio_rx) = mpsc::channel();
        let (browser_port, port_error) = if screenshot {
            (crate::web::DEFAULT_PORT, None)
        } else {
            match load_browser_port(&path) {
                Ok(port) => (port, None),
                Err(error) => (crate::web::DEFAULT_PORT, Some(error)),
            }
        };
        set_text(port_input, &browser_port.to_string());
        let mut desk = Self {
            window,
            service,
            music: audio::Playback::new(&path),
            play_music_button,
            data: path,
            bells,
            settings,
            armed,
            ringer: Ringer::default(),
            audio_tx,
            audio_rx,
            playlist,
            schedule_controls,
            help_controls,
            showing_help: false,
            start_service: false,
            playlist_enabled,
            playlist_minutes,
            picker: None,
            bell_picker: None,
            bell_file: None,
            bell_sound_selection: 0,
            visible: Vec::new(),
            selected: None,
            list,
            filter,
            title,
            editor_controls,
            emergency_controls,
            emergency_buttons,
            emergency_settings_controls,
            emergency_settings_button,
            announcement_fields,
            alarm_name,
            alarm_file: None,
            emergency_playback: None,
            add_button,
            delete_button,
            panel: Panel::Emergency,
            time,
            time_invalid: false,
            status: status_handle,
            clock,
            ip_label,
            ip,
            last_ip_check: Instant::now(),
            next,
            name,
            enabled,
            arm,
            short,
            days,
            sound,
            browser: Browser::default(),
            browser_address,
            browser_port,
            port_input,
            password,
            repeat,
        };
        desk.fill_list();
        desk.fill_playlist();
        desk.close_editor();
        if service {
            if !status.is_empty() {
                windows_service::record_error(&desk.data, &status);
            }
        } else {
            desk.update_clock(!screenshot);
        }
        if !screenshot {
            if let Some(error) = port_error {
                if service {
                    windows_service::record_error(&desk.data, &format!("Could not load the browser port. {error}"));
                }
                set_text(
                    desk.browser_address,
                    &format!("Could not load the browser port. {error} Save a port to continue."),
                );
            } else {
                desk.restore_browser_access();
            }
        }
        desk
    }

    fn clock(&self) -> Clock {
        let mut now = schedule::local_clock();
        now.short_day = self.settings.short_day_date == Some(now.date);
        now
    }

    fn tick(&mut self) {
        self.poll_browser();
        if self.service {
            self.update_clock(true);
            return;
        }
        if let Some(playback) = &self.emergency_playback {
            let result = match playback.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err("Emergency playback stopped unexpectedly.".into()))
                }
                Err(mpsc::TryRecvError::Empty) => None,
            };
            if let Some(result) = result {
                self.emergency_playback = None;
                set_text(self.status, &result.err().unwrap_or_else(|| "Emergency playback finished.".into()));
            }
        }
        self.update_clock(true);
        self.finish_import();
        self.finish_bell_pick();
        if self.last_ip_check.elapsed() >= Duration::from_secs(5) {
            self.last_ip_check = Instant::now();
            let ip = local_ip();
            if self.ip != ip {
                self.ip = ip;
                set_text(self.ip_label, &ip_text(ip));
                if self.browser.network_access() {
                    self.show_browser_address();
                }
            }
        }
    }

    fn update_clock(&mut self, ring_due: bool) {
        let now = self.clock();
        let clock = format!(
            "{}   {}:{:02}",
            now.date_text(0),
            schedule::time_text(now.minute),
            now.second
        );
        set_text(self.clock, &clock);
        set_checked(self.arm, self.armed);
        set_checked(self.short, now.short_day);
        let next_bell = schedule::next_bell(&self.bells, now, |offset, minute| {
            self.music.bell_cancelled(now, offset, minute)
        });
        let next = match (self.armed, next_bell) {
            (false, _) => "Schedule paused".into(),
            (true, Some((bell, offset))) => format!(
                "Next bell   {}   {}   {}",
                bell.name,
                now.date_text(offset),
                schedule::time_text(bell.minute)
            ),
            (true, None) => "No upcoming bells".into(),
        };
        set_text(self.next, &next);
        let can_ring = self.armed && ring_due && !self.music.bell_cancelled(now, 0, now.minute);
        let due = self.ringer.due(&self.bells, now, can_ring);
        if ring_due {
            let position = self.settings.position.clone();
            self.music.update(
                &self.bells,
                &mut self.settings,
                now,
                self.armed && due.is_empty() && self.emergency_playback.is_none(),
                &self.audio_tx,
            );
            let manual_on = self.music.manual_on();
            let pressed = isize::from(manual_on);
            unsafe {
                if GetWindowLongPtrW(self.play_music_button, USER_DATA) != pressed {
                    SetWindowLongPtrW(self.play_music_button, USER_DATA, pressed);
                    set_text(
                        self.play_music_button,
                        if manual_on {
                            "Stop music"
                        } else {
                            "Play music now"
                        },
                    );
                    InvalidateRect(self.play_music_button, std::ptr::null(), 0);
                }
            }
            if self.settings.position != position {
                if let Err(error) = schedule::save(&self.data, self.armed, &self.bells, &self.settings) {
                    let _ = self.audio_tx.send(format!("Could not save playlist position. {error}"));
                }
            }
        }
        schedule::play(
            due.into_iter()
                .map(|index| self.bells[index].sound.clone())
                .collect(),
            self.audio_tx.clone(),
        );
        while let Ok(error) = self.audio_rx.try_recv() {
            if self.service {
                windows_service::record_error(&self.data, &error);
            }
            set_text(self.status, &error);
        }
    }

    fn fill_list(&mut self) {
        let day = send(self.filter, 0x0147, 0, 0) - 1;
        send(self.list, 0x0184, 0, 0);
        self.visible.clear();
        for (index, bell) in self.bells.iter().enumerate() {
            if day >= 0 && bell.days & (1 << day) == 0 {
                continue;
            }
            let text = format!(
                "{}   {}   ·   {}{}",
                schedule::time_text(bell.minute),
                bell.name,
                schedule::days_text(bell.days),
                if bell.enabled { "" } else { "   (disabled)" }
            );
            send(self.list, 0x0180, 0, wide(&text).as_ptr() as isize);
            self.visible.push(index);
        }
        if let Some(row) = self
            .visible
            .iter()
            .position(|&index| Some(index) == self.selected)
        {
            send(self.list, 0x0186, row, 0);
        }
    }

    fn edit(&mut self, index: Option<usize>) {
        self.set_time_invalid(false);
        self.selected = index;
        if index.is_none() {
            send(self.list, 0x0186, usize::MAX, 0);
        }
        let bell = index.map(|i| &self.bells[i]);
        set_text(
            self.title,
            if bell.is_some() {
                "Edit bell"
            } else {
                "New bell"
            },
        );
        set_text(self.name, bell.map_or("", |b| &b.name));
        set_text(
            self.time,
            &schedule::time_text(bell.map_or(540, |b| b.minute)),
        );
        set_checked(self.enabled, bell.is_none_or(|b| b.enabled));
        for (index, day) in self.days.iter().enumerate() {
            set_checked(*day, bell.map_or(31, |b| b.days) & (1 << index) != 0);
        }
        let sound = bell.map_or(Sound::BuiltIn(0), |bell| bell.sound.clone());
        let before = bell.map(|bell| &bell.before);
        set_checked(
            self.playlist_enabled,
            before.is_some_and(|slot| slot.source == Source::Playlist),
        );
        set_text(
            self.playlist_minutes,
            &before.map_or(3, |slot| slot.minutes).to_string(),
        );
        self.set_sound(sound);
    }

    fn open_editor(&mut self, index: Option<usize>) {
        self.edit(index);
        self.show_panel(Panel::BellEditor);
    }

    fn close_editor(&mut self) {
        self.edit(None);
        self.show_panel(Panel::Emergency);
    }

    fn show_panel(&mut self, panel: Panel) {
        self.panel = panel;
        unsafe {
            for (controls, visible) in [
                (&self.editor_controls, panel == Panel::BellEditor),
                (&self.emergency_controls, panel == Panel::Emergency),
                (&self.emergency_settings_controls, panel == Panel::EmergencySettings),
            ] {
                for &control in controls {
                    let available = control != self.delete_button || self.selected.is_some();
                    ShowWindow(control, if visible && available { 8 } else { 0 });
                }
            }
        }
    }

    fn open_emergency_settings(&mut self) {
        for (fields, announcement) in self.announcement_fields.iter().zip(&self.settings.announcements) {
            set_text(fields.label, &announcement.label);
            let text = announcement.text.replace("\r\n", "\n").replace('\n', "\r\n");
            set_text(fields.text, &text);
            send(fields.voice, 0x014e, usize::from(announcement.male_voice), 0);
        }
        self.set_alarm_file(self.settings.alarm_file.clone());
        self.show_panel(Panel::EmergencySettings);
        unsafe { SetFocus(self.announcement_fields[0].label) };
    }

    fn set_alarm_file(&mut self, file: Option<PathBuf>) {
        let caption = file.as_deref().map_or_else(
            || "Built-in alarm".into(),
            |path| path.file_name().unwrap_or(path.as_os_str()).to_string_lossy(),
        );
        set_text(self.alarm_name, &caption);
        self.alarm_file = file;
    }

    fn save_emergencies(&mut self) {
        let mut settings = self.settings.clone();
        settings.alarm_file = self.alarm_file.clone();
        for (announcement, fields) in settings.announcements.iter_mut().zip(&self.announcement_fields) {
            let label = read_text(fields.label).trim().to_owned();
            let text = read_text(fields.text).trim().to_owned();
            if label.is_empty() || text.is_empty() {
                set_text(self.status, "Enter a button name and spoken message for each emergency.");
                return;
            }
            *announcement = Announcement {
                label,
                text,
                male_voice: send(fields.voice, 0x0147, 0, 0) == 1,
            };
        }
        if self.persist(self.armed, self.bells.clone(), settings) {
            for (&button, announcement) in self.emergency_buttons.iter().zip(&self.settings.announcements) {
                set_text(button, &announcement.label);
            }
            self.show_panel(Panel::Emergency);
            set_text(self.status, "Emergency settings saved.");
            unsafe { SetFocus(self.emergency_settings_button) };
        }
    }

    fn play_emergency(&mut self, index: usize) {
        if self.emergency_playback.is_some() {
            set_text(self.status, "Emergency audio is already playing.");
            return;
        }
        let announcement = index.checked_sub(1).map(|i| self.settings.announcements[i].clone());
        let file = self.settings.alarm_file.clone();
        let (sender, receiver) = mpsc::channel();
        let now = self.clock();
        self.music.cancel_current_window(&self.bells, now, self.armed);
        self.emergency_playback = Some(receiver);
        self.update_clock(true);
        let label = announcement.as_ref().map_or("Emergency alarm", |item| &item.label);
        set_text(self.status, &format!("Playing {label}…"));
        std::thread::spawn(move || {
            let result = match announcement {
                Some(announcement) => audio::speak(announcement),
                None => audio::play_alarm(file.as_deref()),
            };
            let _ = sender.send(result);
        });
    }

    fn set_sound(&mut self, sound: Sound) {
        self.bell_file = None;
        send(self.sound, 0x014B, 0, 0);
        for text in ["No sound"].into_iter().chain(SOUNDS) {
            send(self.sound, 0x0143, 0, wide(text).as_ptr() as isize);
        }
        let choice = match sound {
            Sound::Silent => 0,
            Sound::BuiltIn(index) => index + 1,
            Sound::File(path) => {
                let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
                send(self.sound, 0x0143, 0, wide(&name).as_ptr() as isize);
                self.bell_file = Some(path);
                CUSTOM_BELL_SOUND
            }
        };
        send(self.sound, 0x0143, 0, wide("Choose audio…").as_ptr() as isize);
        self.bell_sound_selection = choice;
        send(self.sound, 0x014E, choice, 0);
    }

    fn select_bell_sound(&mut self) {
        let Ok(choice) = usize::try_from(send(self.sound, 0x0147, 0, 0)) else {
            return;
        };
        if choice == CUSTOM_BELL_SOUND + usize::from(self.bell_file.is_some()) {
            // Keep the previous sound selected while the file picker is open.
            send(self.sound, 0x014E, self.bell_sound_selection, 0);
            if self.picker.is_none() && self.bell_picker.is_none() {
                self.bell_picker = Some(audio::pick_bell(
                    "Choose a bell sound",
                    crate::storage::bells_folder(&self.data),
                ));
            }
        } else {
            self.bell_sound_selection = choice;
        }
    }

    fn finish_bell_pick(&mut self) {
        let Some(picker) = &self.bell_picker else {
            return;
        };
        let result = match picker.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err("The audio picker closed unexpectedly.".into())
            }
        };
        self.bell_picker = None;
        match result {
            Ok(Some(path)) if self.panel == Panel::EmergencySettings => self.set_alarm_file(Some(path)),
            Ok(Some(path)) => self.set_sound(Sound::File(path)),
            Ok(None) => {}
            Err(error) => set_text(self.status, &error),
        }
    }

    fn fill_playlist(&self) {
        send(self.playlist, 0x0184, 0, 0);
        for path in &self.settings.playlist {
            let name = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy();
            send(self.playlist, 0x0180, 0, wide(&name).as_ptr() as isize);
        }
    }

    fn finish_import(&mut self) {
        let Some(picker) = &self.picker else { return };
        let (tracks, errors) = match picker.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => (
                Vec::new(),
                vec!["The audio picker closed unexpectedly.".into()],
            ),
        };
        self.picker = None;
        let mut settings = self.settings.clone();
        for track in tracks {
            if !settings.playlist.contains(&track) {
                settings.playlist.push(track);
            }
        }
        if settings.playlist != self.settings.playlist
            && self.persist(self.armed, self.bells.clone(), settings)
        {
            self.fill_playlist();
        }
        if let Some(first) = errors
            .iter()
            .find(|error| error.contains("Encrypted MP3"))
            .or_else(|| errors.first())
        {
            let details = if errors.len() == 1 {
                first.clone()
            } else {
                format!(
                    "{first}\n\n{} other files could not be added.",
                    errors.len() - 1
                )
            };
            std::thread::spawn(move || unsafe {
                MessageBoxW(
                    0,
                    wide(&details).as_ptr(),
                    wide("Audio files rejected").as_ptr(),
                    0x10030,
                );
            });
        }
    }

    fn remove_track(&mut self) {
        let index = send(self.playlist, 0x0188, 0, 0) as usize;
        let mut settings = self.settings.clone();
        if index < settings.playlist.len() {
            settings.playlist.remove(index);
            if self.persist(self.armed, self.bells.clone(), settings) {
                self.fill_playlist();
                if !self.settings.playlist.is_empty() {
                    send(
                        self.playlist,
                        0x0186,
                        index.min(self.settings.playlist.len() - 1),
                        0,
                    );
                }
            }
        }
    }

    fn sound(&self) -> Sound {
        match send(self.sound, 0x0147, 0, 0) {
            n if (1..=SOUNDS.len() as isize).contains(&n) => Sound::BuiltIn(n as usize - 1),
            n if n == CUSTOM_BELL_SOUND as isize => self
                .bell_file
                .clone()
                .map_or(Sound::Silent, Sound::File),
            _ => Sound::Silent,
        }
    }

    fn persist(&mut self, armed: bool, bells: Vec<Bell>, settings: Settings) -> bool {
        match schedule::save(&self.data, armed, &bells, &settings) {
            Ok(()) => {
                self.armed = armed;
                self.bells = bells;
                self.settings = settings;
                self.browser.changed();
                set_text(self.status, "Schedule saved.");
                true
            }
            Err(error) => {
                set_text(
                    self.status,
                    &format!("Could not save the schedule. {error}"),
                );
                false
            }
        }
    }

    fn set_time_invalid(&mut self, invalid: bool) {
        if self.time_invalid != invalid {
            self.time_invalid = invalid;
            unsafe { InvalidateRect(self.time, ptr::null(), 1) };
            if !invalid && read_text(self.status) == schedule::TIME_ERROR {
                set_text(self.status, "");
            }
        }
    }

    fn save_bell(&mut self) {
        let Some(minute) = schedule::parse_time(&read_text(self.time)) else {
            unsafe { SetFocus(self.time) };
            self.set_time_invalid(true);
            set_text(self.status, schedule::TIME_ERROR);
            return;
        };
        self.set_time_invalid(false);
        let name = read_text(self.name).trim().to_owned();
        let days = self.days.iter().enumerate().fold(0, |mask, (index, &day)| {
            mask | (u8::from(checked(day)) << index)
        });
        if name.is_empty() || days == 0 {
            set_text(
                self.status,
                "Enter a bell name and select at least one day.",
            );
            return;
        }
        let mut bells = self.bells.clone();
        let mut before = self
            .selected
            .map_or_else(Slot::default, |index| bells[index].before.clone());
        if checked(self.playlist_enabled) {
            let Some(minutes) = music::parse_duration(&read_text(self.playlist_minutes)) else {
                set_text(self.status, "Enter 1 to 120 minutes for the playlist.");
                return;
            };
            if self.settings.playlist.is_empty() {
                set_text(self.status, "Add audio to the music playlist first.");
                return;
            }
            before = Slot {
                minutes,
                source: Source::Playlist,
            };
        } else if before.source == Source::Playlist {
            before.source = Source::Off;
        }
        let bell = Bell {
            name,
            minute,
            days,
            sound: self.sound(),
            enabled: checked(self.enabled),
            before,
        };
        match self.selected {
            Some(index) => bells[index] = bell,
            None => bells.push(bell),
        }
        bells.sort_by_key(|bell| bell.minute);
        if self.persist(self.armed, bells, self.settings.clone()) {
            self.close_editor();
            self.fill_list();
            unsafe { SetFocus(self.list) };
        }
    }

    pub(crate) fn is_editing(&self) -> bool {
        if self.panel != Panel::BellEditor {
            return false;
        }
        let bell = self.selected.map(|index| &self.bells[index]);
        let days = self.days.iter().enumerate().fold(0, |mask, (index, &day)| {
            mask | (u8::from(checked(day)) << index)
        });
        self.bell_picker.is_some()
            || read_text(self.name) != bell.map_or("", |bell| &bell.name)
            || read_text(self.time) != schedule::time_text(bell.map_or(540, |bell| bell.minute))
            || checked(self.enabled) != bell.is_none_or(|bell| bell.enabled)
            || days != bell.map_or(31, |bell| bell.days)
            || self.sound() != bell.map_or(Sound::BuiltIn(0), |bell| bell.sound.clone())
            || checked(self.playlist_enabled)
                != bell.is_some_and(|bell| bell.before.source == Source::Playlist)
            || (checked(self.playlist_enabled)
                && music::parse_duration(&read_text(self.playlist_minutes))
                    != bell.map(|bell| bell.before.minutes))
    }

    pub(crate) fn refresh_from_browser(&mut self) {
        if self.panel == Panel::BellEditor {
            self.close_editor();
        }
        self.fill_list();
        set_text(self.status, "Schedule saved from the browser.");
    }

    pub(crate) fn refresh_playlist_from_browser(&self) {
        self.fill_playlist();
        set_text(self.status, "Music playlist saved from the browser.");
    }

    fn restore_browser_access(&mut self) {
        let result = (|| {
            if self.data.with_file_name("browser.disabled").try_exists()? {
                set_text(
                    self.browser_address,
                    "Browser access is off. Select Open browser to turn it back on.",
                );
            } else {
                match Verifier::load(&self.data.with_file_name("browser.password")) {
                    Ok(verifier) => self.start_browser(verifier)?,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
            Ok::<(), io::Error>(())
        })();
        if let Err(error) = result {
            if self.service {
                windows_service::record_error(&self.data, &format!("Could not start browser access. {error}"));
            }
            set_text(
                self.browser_address,
                &format!("Could not start browser access. {error}"),
            );
        }
    }

    fn start_browser(&mut self, verifier: Verifier) -> io::Result<()> {
        if let Err(error) = self.browser.start(verifier, self.browser_port) {
            set_text(self.browser_address, "Browser access could not start.");
            return Err(io::Error::other(format!(
                "Could not start browser access on port {}. {error}",
                self.browser_port
            )));
        }
        match std::fs::remove_file(self.data.with_file_name("browser.disabled")) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                self.browser.stop();
                return Err(error);
            }
        }
        self.show_browser_address();
        Ok(())
    }

    fn stop_browser(&mut self) -> io::Result<()> {
        if self.browser.address().is_some() {
            // Save this choice so restarting the app does not reopen the listener.
            std::fs::write(self.data.with_file_name("browser.disabled"), b"")?;
            self.browser.stop();
            set_text(
                self.browser_address,
                "Browser access is off. Select Open browser to turn it back on.",
            );
        }
        Ok(())
    }

    fn open_browser(&mut self, save_password: bool) -> io::Result<()> {
        let password_path = self.data.with_file_name("browser.password");
        if save_password {
            let password = read_text(self.password);
            let repeat = read_text(self.repeat);
            set_text(self.password, "");
            set_text(self.repeat, "");
            if password != repeat {
                return Err(io::Error::other("The passwords do not match."));
            }
            let verifier = Verifier::set(&password_path, &password)?;
            self.start_browser(verifier)?;
        } else if self.browser.address().is_none() {
            match Verifier::load(&password_path) {
                Ok(verifier) => self.start_browser(verifier)?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    self.browser.start_local(self.browser_port).map_err(|error| {
                        io::Error::other(format!(
                            "Could not open browser access on port {}. {error}",
                            self.browser_port
                        ))
                    })?;
                }
                Err(error) => return Err(error),
            }
        }
        let address = self.browser.address().unwrap();
        self.show_browser_address();
        open_default_browser(self.window, address)?;
        set_text(self.status, "");
        Ok(())
    }

    fn show_browser_address(&self) {
        if !self.browser.network_access() {
            if let Some(address) = self.browser.address() {
                set_text(self.browser_address, &format!("On this PC, open {address}"));
            }
            return;
        }
        let port = self.browser_port;
        match self.ip {
            Some(ip) => {
                set_text(
                    self.browser_address,
                    &format!("On your local network, open http://{ip}:{port}"),
                );
            }
            _ => set_text(
                self.browser_address,
                &format!(
                    "Browser access is on. Use this computer's network IPv4 address with port {port}."
                ),
            ),
        }
    }

    fn save_browser_port(&mut self) -> io::Result<()> {
        let port = parse_browser_port(&read_text(self.port_input))?;
        let path = self.data.with_file_name("browser.port");
        self.browser
            .change_port(port, &self.data.with_file_name("browser.password"), || {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent)?;
                }
                let temporary = path.with_extension("port-new");
                fs::write(&temporary, port.to_string())?;
                fs::rename(temporary, &path)
            })
            .map_err(|error| io::Error::other(format!("Could not save port {port}. {error}")))?;
        self.browser_port = port;
        set_text(self.port_input, &port.to_string());
        self.show_browser_address();
        set_text(self.status, &format!("Browser port {port} saved."));
        Ok(())
    }

    fn toggle_help(&mut self) {
        self.showing_help = !self.showing_help;
        for (controls, visible) in [
            (self.schedule_controls.as_slice(), !self.showing_help),
            (self.help_controls.as_slice(), self.showing_help),
        ] {
            for &control in controls {
                unsafe { ShowWindow(control, if visible { 8 } else { 0 }) };
            }
        }
        let link = unsafe { GetDlgItem(self.window, i32::from(HELP)) };
        set_text(link, if self.showing_help { "Close help" } else { "Help" });
        unsafe { SetFocus(if self.showing_help { self.help_controls[1] } else { link }) };
    }

    fn command(&mut self, id: u16, notification: usize) {
        match (id, notification) {
            (HELP, 0) => self.toggle_help(),
            (HELP_TOPIC, 1) => {
                let index = send(self.help_controls[1], 0x0147, 0, 0);
                help::show_topic(self.help_controls[2], index as usize);
            }
            (INSTALL_SERVICE, 0) => {
                if crate::windows_install::request(self.window) {
                    // Leave the shared schedule available to the service on startup.
                    unsafe { PostMessageW(self.window, 0x0010, 0, 0) }; // WM_CLOSE
                }
            }
            (START_SERVICE, 0) => match windows_service::active() {
                Ok(Some(_)) => {
                    self.start_service = true;
                    unsafe { PostMessageW(self.window, 0x0010, 0, 0) }; // WM_CLOSE
                }
                Ok(None) => {
                    message(self.window, "In Help, select Install Windows service first.", 0x40);
                }
                Err(error) => {
                    message(self.window, &format!("Could not check the Windows service. {error}"), 0x10);
                }
            },
            (LIST, LBN_DBLCLK)
            | (ADD | SAVE | DELETE | CANCEL_BELL | SAVE_EMERGENCIES | CANCEL_EMERGENCIES | RESET_ALARM, 0)
                if self.bell_picker.is_some() =>
            {
                set_text(self.status, "Finish choosing an audio file first.");
            }
            (LIST, LBN_DBLCLK) | (ADD, 0) if self.panel == Panel::EmergencySettings => {
                set_text(self.status, "Save or cancel Emergency settings first.");
            }
            (LIST, LBN_DBLCLK) => {
                let row = send(self.list, 0x0188, 0, 0);
                if let Some(&index) = self.visible.get(row as usize) {
                    if self.panel != Panel::BellEditor || self.selected != Some(index) {
                        self.open_editor(Some(index));
                    }
                    unsafe { SetFocus(self.name) };
                }
            }
            (FILTER, 1) => self.fill_list(),
            (ADD, 0) => {
                self.open_editor(None);
                unsafe { SetFocus(self.name) };
            }
            (CANCEL_BELL, 0) => {
                self.close_editor();
                unsafe { SetFocus(self.add_button) };
            }
            (SAVE, 0) => self.save_bell(),
            (BELL_TIME, EN_CHANGE)
                if self.time_invalid && schedule::parse_time(&read_text(self.time)).is_some() =>
            {
                self.set_time_invalid(false);
            }
            (ADD_TRACKS, 0) if self.picker.is_none() && self.bell_picker.is_none() => {
                self.picker = Some(audio::import(crate::storage::music_folder(&self.data)));
            }
            (BELL_SOUND, CBN_SELENDOK) => self.select_bell_sound(),
            (CHOOSE_ALARM, 0) if self.picker.is_none() && self.bell_picker.is_none() => {
                self.bell_picker = Some(audio::pick_bell("Choose an emergency alarm sound", crate::storage::bells_folder(&self.data)));
            }
            (EMERGENCY_SETTINGS, 0) => self.open_emergency_settings(),
            (RESET_ALARM, 0) => self.set_alarm_file(None),
            (SAVE_EMERGENCIES, 0) => self.save_emergencies(),
            (CANCEL_EMERGENCIES, 0) => {
                self.show_panel(Panel::Emergency);
                unsafe { SetFocus(self.emergency_settings_button) };
            }
            (id, 0) if (EMERGENCY..EMERGENCY_SETTINGS).contains(&id) => {
                self.play_emergency(usize::from(id - EMERGENCY));
            }
            (REMOVE_TRACK, 0) => self.remove_track(),
            (BROWSER_PORT_SAVE, 0) => {
                if let Err(error) = self.save_browser_port() {
                    set_text(self.status, &error.to_string());
                }
            }
            (BROWSER_OPEN | BROWSER_SAVE, 0) => {
                if let Err(error) = self.open_browser(id == BROWSER_SAVE) {
                    set_text(self.status, &error.to_string());
                }
            }
            (BROWSER_STOP, 0) => {
                if let Err(error) = self.stop_browser() {
                    set_text(
                        self.status,
                        &format!("Could not turn off browser access. {error}"),
                    );
                }
            }
            (BROWSER_FIREWALL, 0) => {
                let result = std::env::current_exe()
                    .and_then(|program| allow_browser_firewall(self.window, &program, self.browser_port));
                let status = match result {
                    Ok(()) => FIREWALL_REQUESTED.to_owned(),
                    Err(error) => error.to_string(),
                };
                set_text(self.status, &status);
            }
            (RING, 0) => {
                schedule::play(vec![Sound::BuiltIn(0)], self.audio_tx.clone());
            }
            (PLAY_MUSIC, 0) => {
                let now = self.clock();
                let result = if self.emergency_playback.is_some() {
                    Err("Emergency audio is already playing.")
                } else {
                    self.music.toggle_manual(&self.bells, &self.settings, now)
                };
                match result {
                    Ok(()) => {
                        set_text(self.status, "");
                        self.update_clock(true);
                    }
                    Err(error) => set_text(self.status, error),
                }
            }
            (PREVIEW, 0) => {
                let sound = self.sound();
                set_text(self.status, &format!("Previewing {}", sound.name()));
                schedule::play(vec![sound], self.audio_tx.clone());
            }
            (DELETE, 0) => {
                if let Some(index) = self.selected {
                    let question = format!("Delete {}?", self.bells[index].name);
                    if message(self.window, &question, 0x24 | 0x100) == 6 {
                        let mut bells = self.bells.clone();
                        bells.remove(index);
                        if self.persist(self.armed, bells, self.settings.clone()) {
                            self.close_editor();
                            self.fill_list();
                            unsafe { SetFocus(self.list) };
                        }
                    }
                }
            }
            (MINIMISE_TO_TRAY, 0) => {
                let checkbox = unsafe { GetDlgItem(self.window, i32::from(MINIMISE_TO_TRAY)) };
                let mut settings = self.settings.clone();
                settings.minimise_to_tray = checked(checkbox);
                if !self.persist(self.armed, self.bells.clone(), settings) {
                    set_checked(checkbox, self.settings.minimise_to_tray);
                }
            }
            (ARM | SHORT, 0) => {
                let mut settings = self.settings.clone();
                settings.short_day_date = checked(self.short).then(|| schedule::local_clock().date);
                self.persist(checked(self.arm), self.bells.clone(), settings);
                self.tick();
            }
            _ => {}
        }
    }
}

fn parse_browser_port(text: &str) -> io::Result<u16> {
    text.trim()
        .parse()
        .ok()
        .filter(|&port| port != 0)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Enter a port from 1 to 65535."))
}

fn load_browser_port(data: &Path) -> io::Result<u16> {
    match fs::read_to_string(data.with_file_name("browser.port")) {
        Ok(text) => parse_browser_port(&text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(crate::web::DEFAULT_PORT),
        Err(error) => Err(error),
    }
}

unsafe extern "system" fn window_proc(
    window: Handle,
    msg: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    match msg {
        WM_GETMINMAXINFO => {
            let result = DefWindowProcW(window, msg, wparam, lparam);
            let minimum = window_rect(DESIGN_WIDTH * 3 / 4, DESIGN_HEIGHT * 3 / 4);
            let info = &mut *(lparam as *mut MinMaxInfo);
            info.min_track_size[0] = info.min_track_size[0].max(minimum.right - minimum.left);
            info.min_track_size[1] = info.min_track_size[1].max(minimum.bottom - minimum.top);
            return result;
        }
        WM_SIZE if wparam == SIZE_MINIMIZED => {
            if checked(GetDlgItem(window, i32::from(MINIMISE_TO_TRAY))) {
                tray::minimize(window);
            }
            return 0;
        }
        WM_SIZE => {
            let layout = GetWindowLongPtrW(window, LAYOUT_DATA) as *mut Layout;
            if let Some(layout) = layout.as_mut() {
                layout.resize(window);
            }
            return 0;
        }
        tray::MESSAGE => {
            tray::callback(window, wparam, lparam);
            return 0;
        }
        _ if tray::is_taskbar_created(msg) => {
            tray::taskbar_created(window);
            return 0;
        }
        0x0014 => {
            theme::paint(window, wparam as Handle, false);
            return 1;
        }
        0x0133..=0x0135 | 0x0138 => {
            if msg == WM_CTLCOLOREDIT {
                let desk = GetWindowLongPtrW(window, USER_DATA) as *const Desk;
                if desk.as_ref().is_some_and(|desk| desk.time_invalid && desk.time == lparam) {
                    return theme::invalid_edit_color(wparam as Handle);
                }
            }
            return theme::control_color(window, wparam as Handle, lparam, false);
        }
        0x002b if theme::draw_item(lparam) => return 1,
        _ => {}
    }
    if msg == WM_DESTROY {
        tray::remove(window);
        PostQuitMessage(0);
        return 0;
    }
    let desk = GetWindowLongPtrW(window, USER_DATA) as *mut Desk;
    if !desk.is_null() && matches!(msg, WM_COMMAND | WM_TIMER) {
        // Clear the pointer while handling an event. Windows can dispatch messages
        // synchronously, including during modal dialogs.
        SetWindowLongPtrW(window, USER_DATA, 0);
        if (*desk).service && windows_service::stopping() {
            PostQuitMessage(0);
        } else if msg == WM_COMMAND && !(*desk).service {
            (*desk).command(wparam as u16, (wparam >> 16) & 0xffff);
        } else if msg == WM_TIMER {
            (*desk).tick();
        }
        SetWindowLongPtrW(window, USER_DATA, desk as isize);
        return 0;
    }
    DefWindowProcW(window, msg, wparam, lparam)
}

fn window_rect(width: i32, height: i32) -> Rect {
    let mut rect = Rect {
        right: width,
        bottom: height,
        ..Rect::default()
    };
    unsafe { AdjustWindowRectEx(&mut rect, WINDOW_STYLE, 0, 0) };
    rect
}

fn local_ip() -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    // Select the default IPv4 route without sending any packets.
    socket.connect("192.0.2.1:9").ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
}

fn ip_text(ip: Option<IpAddr>) -> String {
    ip.map_or_else(
        || "Local IP unavailable".into(),
        |ip| format!("Local IP  {ip}"),
    )
}

fn open_default_browser(window: Handle, address: &str) -> io::Result<()> {
    let url = wide(address);
    let result = unsafe {
        let com_ready = OleInitialize(ptr::null_mut()) >= 0;
        let result = ShellExecuteW(
            window,
            ptr::null(),
            url.as_ptr(),
            ptr::null(),
            ptr::null(),
            1,
        );
        if com_ready {
            OleUninitialize();
        }
        result
    };
    if result > 32 {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "Could not open your browser (Windows error {result}). Enter {address} in its address bar."
        )))
    }
}

fn app_icon(size: i32) -> Handle {
    // IMAGE_ICON and LR_SHARED. Windows owns the returned handle.
    unsafe {
        LoadImageW(
            GetModuleHandleW(ptr::null()),
            APP_ICON as *const u16,
            1,
            size,
            size,
            0x8000,
        )
    }
}

pub fn run(screenshot: Option<&Path>) -> io::Result<()> {
    while run_scheduler(screenshot, false)? {
        if let Err(error) = windows_service::start() {
            message(0, &format!("Could not start the Bell Scheduler service. {error}"), 0x10);
        }
    }
    Ok(())
}

pub fn run_service() -> io::Result<()> {
    run_scheduler(None, true).map(|_| ())
}

pub(crate) fn schedule_lock(data: &Path) -> io::Result<fs::File> {
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(data.with_file_name("scheduler.lock"))
}

#[cfg(test)]
#[test]
fn only_one_scheduler_can_open_the_shared_data() {
    let suffix = crate::web_password::hex(&crate::web_password::random::<8>().unwrap());
    let folder = std::env::temp_dir().join(format!("bell-scheduler-lock-{suffix}"));
    fs::create_dir(&folder).unwrap();
    let data = folder.join("schedule.txt");
    let lock = schedule_lock(&data).unwrap();
    assert_eq!(schedule_lock(&data).unwrap_err().raw_os_error(), Some(32));
    drop(lock);
    assert!(schedule_lock(&data).is_ok());
    fs::remove_dir_all(folder).unwrap();
}

fn open_running_scheduler(data: &Path) -> io::Result<()> {
    if !data.with_file_name("browser.disabled").try_exists()?
        && Verifier::load(&data.with_file_name("browser.password")).is_ok()
    {
        let port = load_browser_port(data)?;
        if message(0, "Bell Scheduler is already running. Open its browser settings?", 0x24) == 6 {
            open_default_browser(0, &format!("http://127.0.0.1:{port}"))?;
        }
    } else {
        message(0, "Bell Scheduler is already running. Close the other instance to open a new desktop window.", 0x40);
    }
    Ok(())
}

const SERVICE_DIALOG: usize = 101;
const STOP_SERVICE: isize = 1001;
const SERVICE_BROWSER: isize = 1002;
const SERVICE_FIREWALL: isize = 1003;
const FIREWALL_REQUESTED: &str = "Firewall setup requested for private and domain networks.";

fn allow_browser_firewall(window: Handle, program: &Path, port: u16) -> io::Result<()> {
    let netsh = system_directory()?.join("netsh.exe");
    let netsh: Vec<_> = netsh.as_os_str().encode_wide().chain([0]).collect();
    let mut arguments = format!(
        "advfirewall firewall add rule name=\"Bell Scheduler web access\" dir=in action=allow profile=private,domain remoteip=LocalSubnet protocol=TCP localport={port} program=\"",
    ).encode_utf16().collect::<Vec<_>>();
    arguments.extend(program.as_os_str().encode_wide());
    arguments.extend(wide("\""));
    let result = unsafe {
        ShellExecuteW(window, wide("runas").as_ptr(), netsh.as_ptr(), arguments.as_ptr(), ptr::null(), 0)
    };
    if result <= 32 {
        return Err(io::Error::other(
            "Windows did not start the firewall setup. Administrator approval is required.",
        ));
    }
    Ok(())
}

unsafe extern "system" fn service_dialog(window: Handle, event: u32, wparam: usize, browser: isize) -> isize {
    match event {
        0x0110 => { // WM_INITDIALOG
            EnableWindow(GetDlgItem(window, SERVICE_BROWSER as i32), i32::from(browser != 0));
            1
        }
        WM_COMMAND if matches!(wparam as u16 as isize, STOP_SERVICE | SERVICE_BROWSER | SERVICE_FIREWALL | 2) => {
            EndDialog(window, wparam as u16 as isize);
            1
        }
        _ => 0,
    }
}

// Continue to the desktop once the service has stopped.
fn manage_running_service(data: &Path) -> io::Result<bool> {
    while windows_service::active()? == Some(true) {
        let browser = !data.with_file_name("browser.disabled").try_exists()?
            && Verifier::load(&data.with_file_name("browser.password")).is_ok();
        let choice = unsafe {
            DialogBoxParamW(
                GetModuleHandleW(ptr::null()),
                SERVICE_DIALOG as *const u16,
                0,
                service_dialog,
                isize::from(browser),
            )
        };
        match choice {
            STOP_SERVICE => match windows_service::stop() {
                Ok(()) => return Ok(true),
                Err(error) => {
                    message(0, &format!("Could not stop the Bell Scheduler service. {error}"), 0x10);
                }
            },
            SERVICE_BROWSER => {
                let port = load_browser_port(data)?;
                open_default_browser(0, &format!("http://127.0.0.1:{port}"))?;
                return Ok(false);
            }
            SERVICE_FIREWALL => {
                let result = (|| {
                    let program = crate::windows_install::installed_executable()?;
                    allow_browser_firewall(0, &program, load_browser_port(data)?)
                })();
                match result {
                    Ok(()) => message(0, FIREWALL_REQUESTED, 0x40),
                    Err(error) => message(0, &error.to_string(), 0x10),
                };
            }
            -1 => return Err(io::Error::last_os_error()),
            _ => return Ok(false),
        }
    }
    Ok(true)
}

fn run_scheduler(screenshot: Option<&Path>, service: bool) -> io::Result<bool> {
    let desktop = screenshot.is_none() && !service;
    let data = crate::storage::schedule_path(desktop).map_err(|error| {
        if desktop {
            message(0, &format!("Could not prepare Bell Scheduler's files in ProgramData. {error}"), 0x10);
        }
        error
    })?;
    if service {
        crate::storage::prepare_folders(data.parent().unwrap().parent().unwrap())?;
    }
    if desktop && !manage_running_service(&data)? {
        return Ok(false);
    }
    let _lock = if screenshot.is_none() {
        match schedule_lock(&data) {
            Ok(lock) => Some(lock),
            Err(error) if desktop && error.raw_os_error() == Some(32) => {
                return open_running_scheduler(&data).map(|()| false);
            }
            Err(error) => {
                if desktop {
                    message(0, &format!("Could not open Bell Scheduler's data. {error}"), 0x10);
                }
                return Err(error);
            }
        }
    } else {
        None
    };
    if desktop {
        tray::init();
    }
    let _keep_awake = if screenshot.is_none() {
        let request = KeepAwake::acquire();
        if request.is_none() {
            let warning = "Windows could not keep this computer awake while Bell Scheduler is running.";
            if service {
                windows_service::record_error(&data, warning);
            } else {
                message(0, warning, 0x30);
            }
        }
        request
    } else {
        None
    };
    let class_name = wide("BellSchedulerDesktop");
    unsafe {
        let instance = GetModuleHandleW(ptr::null());
        let class = WindowClass {
            style: 0,
            procedure: window_proc,
            class_extra: 0,
            window_extra: std::mem::size_of::<isize>() as i32,
            instance,
            icon: app_icon(32),
            cursor: LoadCursorW(0, 32512 as *const u16),
            background: 0,
            menu: ptr::null(),
            name: class_name.as_ptr(),
        };
        RegisterClassW(&class);
        let initial = window_rect(DESIGN_WIDTH, DESIGN_HEIGHT);
        let window = CreateWindowExW(
            0,
            class_name.as_ptr(),
            wide("Bell Scheduler").as_ptr(),
            WINDOW_STYLE,
            i32::MIN,
            i32::MIN,
            initial.right - initial.left,
            initial.bottom - initial.top,
            0,
            0,
            instance,
            ptr::null(),
        );
        if window == 0 {
            let error = io::Error::last_os_error();
            if desktop {
                message(0, "Could not open Bell Scheduler.", 0x10);
            }
            return Err(error);
        }
        send(window, WM_SETICON, 0, app_icon(16));
        let mut layout = Box::<Layout>::default();
        let desk = Box::into_raw(Box::new(Desk::new(
            window,
            screenshot.is_some(),
            service,
            &mut layout,
            data,
        )));
        layout.resize(window);
        SetWindowLongPtrW(window, LAYOUT_DATA, (&mut *layout as *mut Layout) as isize);
        if let Some(path) = screenshot {
            // HWND_BOTTOM with SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE.
            SetWindowPos(window, 1, 0, 0, 0, 0, 0x0053);
            UpdateWindow(window);
            let result = crate::windows_capture::save(window, path);
            DestroyWindow(window);
            drop(Box::from_raw(desk));
            return result.map(|()| false);
        }
        SetWindowLongPtrW(window, USER_DATA, desk as isize);
        if SetTimer(window, 1, 500, 0) == 0 {
            let error = io::Error::last_os_error();
            if desktop {
                message(window, "Could not start the bell timer.", 0x10);
            }
            DestroyWindow(window);
            drop(Box::from_raw(desk));
            return Err(error);
        } else {
            if service {
                if let Err(error) = windows_service::running() {
                    DestroyWindow(window);
                    drop(Box::from_raw(desk));
                    return Err(error);
                }
            } else {
                ShowWindow(window, 5);
            }
            let list = (*desk).list;
            let help_link = GetDlgItem(window, i32::from(HELP));
            let mut event = Message::default();
            loop {
                let received = GetMessageW(&mut event, 0, 0, 0);
                if received <= 0 {
                    if received < 0 {
                        let error = io::Error::last_os_error();
                        DestroyWindow(window);
                        drop(Box::from_raw(desk));
                        return Err(error);
                    }
                    break;
                }
                if service {
                    TranslateMessage(&event);
                    DispatchMessageW(&event);
                    continue;
                }
                if event.window == help_link && event.message == 0x0100 && matches!(event.wparam, 13 | 32) {
                    send(window, WM_COMMAND, usize::from(HELP), help_link);
                    continue;
                }
                if event.window == list && event.message == 0x0100 && event.wparam == 13 {
                    send(window, WM_COMMAND, (LBN_DBLCLK << 16) | usize::from(LIST), list);
                    continue;
                }
                if IsDialogMessageW(window, &mut event) == 0 {
                    TranslateMessage(&event);
                    DispatchMessageW(&event);
                }
            }
        }
        if service {
            DestroyWindow(window);
        }
        let mut desk = Box::from_raw(desk);
        let position = desk.settings.position.clone();
        desk.music.stop(&mut desk.settings);
        if desk.settings.position != position {
            schedule::save(&desk.data, desk.armed, &desk.bells, &desk.settings)?;
        }
        Ok(desk.start_service)
    }
}
