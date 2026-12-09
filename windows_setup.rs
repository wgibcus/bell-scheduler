#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
const SETUP_PAYLOAD: Option<&[u8]> = Some(include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/target/x86_64-pc-windows-msvc/release/bell-scheduler.exe"
)));

include!("windows_app.rs");
