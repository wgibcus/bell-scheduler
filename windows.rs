#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
const SETUP_PAYLOAD: Option<&[u8]> = None;

include!("windows_app.rs");
