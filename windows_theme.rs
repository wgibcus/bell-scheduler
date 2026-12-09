use super::{app_icon, control, read_text, send, wide, Handle, LayoutScale, Rect, HELP, INPUT};
use std::sync::OnceLock;

#[repr(C)]
struct DrawItem {
    control_type: u32,
    control_id: u32,
    item_id: u32,
    action: u32,
    state: u32,
    window: Handle,
    dc: Handle,
    rect: Rect,
    data: usize,
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateSolidBrush(color: u32) -> Handle;
    fn CreatePen(style: i32, width: i32, color: u32) -> Handle;
    fn CreateFontW(
        height: i32,
        width: i32,
        escapement: i32,
        orientation: i32,
        weight: i32,
        italic: u32,
        underline: u32,
        strikeout: u32,
        charset: u32,
        output: u32,
        clip: u32,
        quality: u32,
        pitch: u32,
        face: *const u16,
    ) -> Handle;
    fn SelectObject(dc: Handle, object: Handle) -> Handle;
    fn DeleteObject(object: Handle) -> i32;
    fn RoundRect(dc: Handle, left: i32, top: i32, right: i32, bottom: i32, x: i32, y: i32) -> i32;
    fn SetBkMode(dc: Handle, mode: i32) -> i32;
    fn SetBkColor(dc: Handle, color: u32) -> u32;
    fn SetTextColor(dc: Handle, color: u32) -> u32;
}

#[link(name = "user32")]
extern "system" {
    fn GetClientRect(window: Handle, rect: &mut Rect) -> i32;
    fn FillRect(dc: Handle, rect: &Rect, brush: Handle) -> i32;
    fn DrawIconEx(
        dc: Handle,
        x: i32,
        y: i32,
        icon: Handle,
        width: i32,
        height: i32,
        frame: u32,
        brush: Handle,
        flags: u32,
    ) -> i32;
    fn DrawTextW(dc: Handle, text: *const u16, len: i32, rect: &mut Rect, flags: u32) -> i32;
    fn DrawFocusRect(dc: Handle, rect: &Rect) -> i32;
    fn GetDlgItem(window: Handle, id: i32) -> Handle;
    fn GetFocus() -> Handle;
    fn SetFocus(window: Handle) -> Handle;
    fn DialogBoxIndirectParamW(
        instance: Handle,
        template: *const DialogTemplate,
        parent: Handle,
        procedure: unsafe extern "system" fn(Handle, u32, usize, isize) -> isize,
        param: isize,
    ) -> isize;
    fn EndDialog(window: Handle, result: isize) -> i32;
}

const fn rgb(hex: u32) -> u32 {
    ((hex & 0xff) << 16) | (hex & 0xff00) | (hex >> 16)
}

const INK: u32 = rgb(0x142b35);
const MUTED: u32 = rgb(0x475e67);
const WHITE: u32 = rgb(0xffffff);
const LINE: u32 = rgb(0xcddee0);
const TEAL: u32 = rgb(0x087568);
const HERO: u32 = rgb(0x123944);
const DANGER_BACKGROUND: u32 = rgb(0xffefef);

pub(super) const HERO_TITLE: u16 = 201;
pub(super) const HERO_CLOCK: u16 = 202;
pub(super) const HERO_NEXT: u16 = 203;
pub(super) const HEADING: u16 = 204;
pub(super) const STATUS: u16 = 205;
pub(super) const DIALOG_ICON: u16 = 206;
pub(super) const HERO_IP: u16 = 207;
pub(super) const BUTTON: u32 = INPUT | 0x0b;

struct Theme {
    canvas: Handle,
    paper: Handle,
    hero: Handle,
    tint: Handle,
    accent: Handle,
    pressed: Handle,
    stripe: Handle,
    danger: Handle,
    line: Handle,
    accent_line: Handle,
}

pub(super) struct Fonts {
    body: Handle,
    bold: Handle,
    title: Handle,
    clock: Handle,
    link: Handle,
}

impl Fonts {
    pub(super) fn new(percent: i32) -> Self {
        let font = |height: i32, weight, underline| unsafe {
            CreateFontW(
                -((height * percent + 50) / 100).max(1),
                0,
                0,
                0,
                weight,
                0,
                underline,
                0,
                1,
                0,
                0,
                5,
                0,
                wide("Segoe UI").as_ptr(),
            )
        };
        Self {
            body: font(15, 400, 0),
            bold: font(17, 650, 0),
            title: font(25, 650, 0),
            clock: font(24, 650, 0),
            link: font(15, 400, 1),
        }
    }

    pub(super) fn for_control(&self, id: u16) -> Handle {
        match id {
            HERO_TITLE => self.title,
            HERO_CLOCK => self.clock,
            HELP => self.link,
            HEADING | DIALOG_ICON => self.bold,
            _ => self.body,
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        for font in [self.body, self.bold, self.title, self.clock, self.link] {
            unsafe { DeleteObject(font) };
        }
    }
}

fn theme() -> &'static Theme {
    static THEME: OnceLock<Theme> = OnceLock::new();
    THEME.get_or_init(|| unsafe {
        Theme {
            canvas: CreateSolidBrush(rgb(0xeaf2f1)),
            paper: CreateSolidBrush(WHITE),
            hero: CreateSolidBrush(HERO),
            tint: CreateSolidBrush(rgb(0xdff3ee)),
            accent: CreateSolidBrush(TEAL),
            pressed: CreateSolidBrush(rgb(0x07584e)),
            stripe: CreateSolidBrush(rgb(0xf4f8f8)),
            danger: CreateSolidBrush(DANGER_BACKGROUND),
            line: CreatePen(0, 1, LINE),
            accent_line: CreatePen(0, 1, TEAL),
        }
    })
}

pub(super) fn font(id: u16) -> Handle {
    static FONTS: OnceLock<Fonts> = OnceLock::new();
    FONTS.get_or_init(|| Fonts::new(100)).for_control(id)
}

fn rect([x, y, w, h]: [i32; 4]) -> Rect {
    Rect {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

unsafe fn rounded(dc: Handle, r: Rect, brush: Handle, pen: Handle, radius: i32) {
    let old_brush = SelectObject(dc, brush);
    let old_pen = SelectObject(dc, pen);
    RoundRect(dc, r.left, r.top, r.right, r.bottom, radius, radius);
    SelectObject(dc, old_pen);
    SelectObject(dc, old_brush);
}

pub(super) unsafe fn paint(window: Handle, dc: Handle, dialog: bool) {
    let t = theme();
    let mut client = rect([0; 4]);
    GetClientRect(window, &mut client);
    FillRect(dc, &client, if dialog { t.paper } else { t.canvas });
    if dialog {
        FillRect(dc, &rect([0, 0, client.right, 5]), t.accent);
        FillRect(
            dc,
            &rect([0, client.bottom - 59, client.right, 59]),
            t.stripe,
        );
        return;
    }
    let scale = LayoutScale::for_window(window);
    let panel = |bounds, brush, radius| {
        rounded(
            dc,
            rect(scale.bounds(bounds)),
            brush,
            t.line,
            (radius * scale.percent() + 50) / 100,
        );
    };
    panel([16, 14, 856, 103], t.hero, 23);
    static HEADER_ICON: OnceLock<Handle> = OnceLock::new();
    let icon = *HEADER_ICON.get_or_init(|| app_icon(128));
    let [x, y, width, height] = scale.bounds([34, 23, 46, 46]);
    let size = width.min(height);
    if icon != 0 && size > 0 {
        DrawIconEx(dc, x, y, icon, size, size, 0, 0, 3); // DI_NORMAL
    }
    panel([16, 125, 856, 49], t.paper, 16);
    panel([16, 185, 482, 390], t.paper, 20);
    panel([510, 185, 362, 390], t.paper, 20);
    panel([16, 586, 856, 140], t.paper, 20);
}

pub(super) unsafe fn invalid_edit_color(dc: Handle) -> isize {
    SetBkColor(dc, DANGER_BACKGROUND);
    SetTextColor(dc, rgb(0x8d343b));
    theme().danger
}

pub(super) unsafe fn control_color(
    window: Handle,
    dc: Handle,
    child: Handle,
    dialog: bool,
) -> isize {
    let t = theme();
    SetBkMode(dc, 1);
    let matches_id = |id| GetDlgItem(window, id as i32) == child;
    let (text, brush) = if matches_id(HERO_TITLE) || matches_id(HERO_CLOCK) {
        (WHITE, t.hero)
    } else if matches_id(HELP) {
        let text = if GetFocus() == child { WHITE } else { rgb(0xbbe7dd) };
        (text, t.hero)
    } else if matches_id(HERO_NEXT) || matches_id(HERO_IP) {
        (rgb(0xbbe7dd), t.hero)
    } else if matches_id(STATUS) && !dialog {
        (MUTED, t.canvas)
    } else if matches_id(DIALOG_ICON) {
        (TEAL, t.paper)
    } else {
        (INK, t.paper)
    };
    SetTextColor(dc, text);
    brush
}

pub(super) unsafe fn draw_item(param: isize) -> bool {
    let item = &*(param as *const DrawItem);
    let t = theme();
    let mut bounds = item.rect;
    let color;
    let flags;
    let text;
    if item.control_type == 2 {
        if item.item_id == u32::MAX {
            return true;
        }
        let selected = item.state & 1 != 0;
        let brush = if selected {
            t.tint
        } else if item.item_id % 2 == 0 {
            t.paper
        } else {
            t.stripe
        };
        FillRect(item.dc, &bounds, brush);
        if selected {
            FillRect(
                item.dc,
                &rect([bounds.left, bounds.top, 4, bounds.bottom - bounds.top]),
                t.accent,
            );
        }
        let row = item.item_id as usize;
        let length = send(item.window, 0x018a, row, 0);
        if length < 0 {
            return true;
        }
        let mut buffer = vec![0; length as usize + 1];
        send(item.window, 0x0189, row, buffer.as_mut_ptr() as isize);
        text = buffer;
        bounds.left += 13;
        bounds.right -= 10;
        color = INK;
        flags = 0x8824;
    } else if item.control_type == 4 {
        let music_toggle = item.control_id as u16 == super::PLAY_MUSIC;
        let latched = music_toggle && super::GetWindowLongPtrW(item.window, super::USER_DATA) != 0;
        let primary = matches!(
            item.control_id as u16,
            super::ADD | super::SAVE | super::BROWSER_SAVE | super::RING | super::SAVE_EMERGENCIES
        );
        let destructive = matches!(item.control_id as u16, super::DELETE | super::EMERGENCY | 1);
        let (brush, pen, text_color) = if item.state & 4 != 0 {
            (t.stripe, t.line, MUTED)
        } else if primary || latched {
            (
                if item.state & 1 != 0 || latched {
                    t.pressed
                } else {
                    t.accent
                },
                t.accent_line,
                WHITE,
            )
        } else if destructive {
            (t.danger, t.line, rgb(0x8d343b))
        } else {
            (
                if item.state & 1 != 0 {
                    t.tint
                } else {
                    t.stripe
                },
                t.line,
                INK,
            )
        };
        FillRect(item.dc, &bounds, t.paper);
        rounded(item.dc, bounds, brush, pen, 10);
        if latched {
            bounds.top += 2;
        }
        color = text_color;
        flags = 0x825;
        text = wide(&read_text(item.window));
    } else {
        return false;
    }
    let control_font = send(item.window, 0x0031, 0, 0); // WM_GETFONT
    let previous = SelectObject(
        item.dc,
        if control_font == 0 {
            font(0)
        } else {
            control_font
        },
    );
    SetBkMode(item.dc, 1);
    SetTextColor(item.dc, color);
    DrawTextW(item.dc, text.as_ptr(), -1, &mut bounds, flags);
    SelectObject(item.dc, previous);
    if item.state & 0x210 == 0x10 {
        let mut focus = item.rect;
        focus.left += 4;
        focus.top += 3;
        focus.right -= 4;
        focus.bottom -= 3;
        DrawFocusRect(item.dc, &focus);
    }
    true
}

#[repr(C, align(4))]
struct DialogTemplate {
    style: u32,
    extra: u32,
    count: u16,
    x: i16,
    y: i16,
    width: i16,
    height: i16,
    menu: u16,
    class: u16,
    title: u16,
}

struct Prompt<'a> {
    title: &'a str,
    body: &'a str,
    confirm: bool,
}

unsafe extern "system" fn dialog_proc(window: Handle, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        0x0110 => {
            let prompt = &*(lp as *const Prompt<'_>);
            let mut client = rect([0; 4]);
            GetClientRect(window, &mut client);
            let width = client.right;
            let bottom = client.bottom;
            super::set_text(window, "Bell Scheduler");
            control(
                window,
                "STATIC",
                prompt.title,
                0,
                DIALOG_ICON,
                [22, 18, width - 44, 24],
            );
            control(
                window,
                "STATIC",
                prompt.body,
                0,
                0,
                [22, 49, width - 44, bottom - 110],
            );
            if prompt.confirm {
                control(
                    window,
                    "BUTTON",
                    "Delete bell",
                    BUTTON,
                    1,
                    [width - 224, bottom - 44, 96, 32],
                );
            }
            let close = control(
                window,
                "BUTTON",
                if prompt.confirm { "Cancel" } else { "OK" },
                BUTTON,
                2,
                [width - 116, bottom - 44, 94, 32],
            );
            send(window, 0x0401, 2, 0); // DM_SETDEFID
            SetFocus(close);
            0
        }
        0x0111 if matches!(wp as u16, 1 | 2) => {
            EndDialog(window, wp as u16 as isize);
            1
        }
        0x0010 => {
            EndDialog(window, 2);
            1
        }
        0x0014 => {
            paint(window, wp as Handle, true);
            1
        }
        0x0138 => control_color(window, wp as Handle, lp, true),
        0x002b => isize::from(draw_item(lp)),
        _ => 0,
    }
}

pub(super) unsafe fn prompt(window: Handle, title: &str, body: &str, confirm: bool) -> isize {
    let template = DialogTemplate {
        style: 0x80c80880, // Popup, caption, system menu, modal frame and centered.
        extra: 0,
        count: 0,
        x: 0,
        y: 0,
        width: 250,
        height: 106,
        menu: 0,
        class: 0,
        title: 0,
    };
    let prompt = Prompt {
        title,
        body,
        confirm,
    };
    DialogBoxIndirectParamW(
        super::GetModuleHandleW(std::ptr::null()),
        &template,
        window,
        dialog_proc,
        &prompt as *const Prompt<'_> as isize,
    )
}
