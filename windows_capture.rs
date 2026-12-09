use std::{io, os::windows::ffi::OsStrExt, path::Path};

type Handle = isize;

#[repr(C)]
#[derive(Default)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct Startup {
    version: u32,
    callback: usize,
    suppress_background_thread: i32,
    suppress_external_codecs: i32,
}

#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);

const PNG_ENCODER: Guid = Guid(
    0x557cf406,
    0x1a04,
    0x11d3,
    [0x9a, 0x73, 0, 0, 0xf8, 0x1e, 0xf3, 0x2e],
);

#[link(name = "user32")]
extern "system" {
    fn GetWindowRect(window: Handle, rect: &mut Rect) -> i32;
    fn GetDC(window: Handle) -> Handle;
    fn ReleaseDC(window: Handle, dc: Handle) -> i32;
    fn PrintWindow(window: Handle, dc: Handle, flags: u32) -> i32;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateCompatibleDC(dc: Handle) -> Handle;
    fn CreateCompatibleBitmap(dc: Handle, width: i32, height: i32) -> Handle;
    fn SelectObject(dc: Handle, object: Handle) -> Handle;
    fn DeleteDC(dc: Handle) -> i32;
    fn DeleteObject(object: Handle) -> i32;
}

#[link(name = "gdiplus")]
extern "system" {
    fn GdiplusStartup(token: &mut usize, input: &Startup, output: usize) -> i32;
    fn GdiplusShutdown(token: usize);
    fn GdipCreateBitmapFromHBITMAP(bitmap: Handle, palette: Handle, output: &mut Handle) -> i32;
    fn GdipSaveImageToFile(
        image: Handle,
        path: *const u16,
        encoder: &Guid,
        parameters: usize,
    ) -> i32;
    fn GdipDisposeImage(image: Handle) -> i32;
}

pub fn save(window: Handle, path: &Path) -> io::Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)?;
    }
    let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    unsafe {
        let mut rect = Rect::default();
        if GetWindowRect(window, &mut rect) == 0 {
            return Err(io::Error::last_os_error());
        }
        let screen = GetDC(0);
        if screen == 0 {
            return Err(io::Error::last_os_error());
        }
        let dc = CreateCompatibleDC(screen);
        let bitmap = CreateCompatibleBitmap(screen, rect.right - rect.left, rect.bottom - rect.top);
        ReleaseDC(0, screen);
        let result = if dc == 0 || bitmap == 0 {
            Err(io::Error::other("Could not allocate the screenshot bitmap"))
        } else {
            let previous = SelectObject(dc, bitmap);
            if previous == 0 {
                Err(io::Error::other("Could not select the screenshot bitmap"))
            } else {
                let drawn = PrintWindow(window, dc, 0);
                SelectObject(dc, previous);
                if drawn == 0 {
                    Err(io::Error::other("Could not draw the app window"))
                } else {
                    save_png(bitmap, &path)
                }
            }
        };
        if dc != 0 {
            DeleteDC(dc);
        }
        if bitmap != 0 {
            DeleteObject(bitmap);
        }
        result
    }
}

unsafe fn save_png(bitmap: Handle, path: &[u16]) -> io::Result<()> {
    let mut token = 0;
    let startup = Startup {
        version: 1,
        callback: 0,
        suppress_background_thread: 0,
        suppress_external_codecs: 1,
    };
    let status = GdiplusStartup(&mut token, &startup, 0);
    if status != 0 {
        return Err(io::Error::other(format!(
            "Could not start the PNG encoder ({status})"
        )));
    }
    let mut image = 0;
    let mut status = GdipCreateBitmapFromHBITMAP(bitmap, 0, &mut image);
    if status == 0 {
        status = GdipSaveImageToFile(image, path.as_ptr(), &PNG_ENCODER, 0);
        GdipDisposeImage(image);
    }
    GdiplusShutdown(token);
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "Could not write the screenshot ({status})"
        )))
    }
}
