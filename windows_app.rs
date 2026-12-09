#[cfg(windows)]
mod music;
#[cfg(windows)]
mod playlist;
#[cfg(windows)]
mod schedule;
#[cfg(windows)]
mod storage;
#[cfg(windows)]
mod web;
#[cfg(windows)]
mod web_password;
#[cfg(windows)]
mod windows_capture;
#[cfg(windows)]
mod windows_install;
#[cfg(windows)]
mod windows_service;
#[cfg(windows)]
mod windows_ui;

#[cfg(windows)]
use music::Slot;
#[cfg(windows)]
use schedule::{Bell, Sound, DAYS, SOUNDS};
#[cfg(windows)]
use windows_ui::Desk;

#[cfg(windows)]
fn main() {
    let mut args = std::env::args_os().skip(1);
    let screenshot = match (args.next(), args.next(), args.next()) {
        (None, None, None) if SETUP_PAYLOAD.is_some() => {
            windows_install::request_setup();
            return;
        }
        (None, None, None) => {
            if !windows_install::is_elevated() {
                // If possible, find and migrate older data under the original user's account.
                let _ = storage::schedule_path(true);
                if let Err(error) = windows_install::launch_elevated(0, "--desktop-elevated") {
                    windows_ui::message(0, &error.to_string(), 0x10);
                    std::process::exit(1);
                }
                return;
            }
            None
        }
        (Some(flag), None, None)
            if flag == "--desktop-elevated" && windows_install::is_elevated() =>
        {
            None
        }
        (Some(flag), None, None) if flag == "--install" => {
            windows_install::request(0);
            return;
        }
        (Some(flag), Some(owner), None)
            if flag == "--install-elevated" || flag == "--desktop-install-elevated" =>
        {
            if !windows_install::finish(&owner, flag == "--install-elevated") {
                std::process::exit(1);
            }
            return;
        }
        (Some(flag), None, None) if flag == "--service" => {
            if let Err(error) = windows_service::dispatch() {
                eprintln!("{error}");
                std::process::exit(1);
            }
            return;
        }
        (Some(flag), Some(path), None) if flag == "--screenshot" => {
            Some(std::path::PathBuf::from(path))
        }
        _ => {
            eprintln!("Usage: bell-scheduler [--screenshot <file.png> | --install | --service]");
            std::process::exit(2);
        }
    };
    if let Err(error) = windows_ui::run(screenshot.as_deref()) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Use desktop/Cargo.toml to build the desktop app on this platform.");
    std::process::exit(1);
}
