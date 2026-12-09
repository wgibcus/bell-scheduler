use crate::music::ApplePlaylist;
use std::{process::Command, sync::mpsc};

pub type Library = mpsc::Receiver<Result<Vec<ApplePlaylist>, String>>;

pub fn open_sign_in() -> Result<(), String> {
    Command::new("/usr/bin/open")
        .args(["-a", "Music"])
        .status()
        .ok()
        .filter(|status| status.success())
        .map(|_| ())
        .ok_or_else(|| "Could not open Music. Open it from Applications to sign in.".into())
}

pub fn load_library(ctx: eframe::egui::Context) -> Library {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let result = run(
            r#"set records to {}
tell application "/System/Applications/Music.app"
    with timeout of 15 seconds
        set playlistIDs to persistent ID of every user playlist
        set playlistNames to name of every user playlist
    end timeout
end tell
repeat with i from 1 to count of playlistIDs
    set end of records to (item i of playlistIDs) & tab & (item i of playlistNames)
end repeat
set AppleScript's text item delimiters to ASCII character 30
return records as text"#,
            None,
        )
        .map(|output| {
            let mut playlists: Vec<_> = output
                .trim_end_matches('\n')
                .split('\u{1e}')
                .filter_map(|record| {
                    let (id, name) = record.split_once('\t')?;
                    ApplePlaylist::new(id, name.to_owned())
                })
                .collect();
            playlists.sort_by_cached_key(|playlist| playlist.name.to_lowercase());
            playlists
        });
        let _ = send.send(result);
        ctx.request_repaint();
    });
    receive
}

pub fn play(playlist: &ApplePlaylist) -> Result<(), String> {
    run(
        r#"on run argv
    set playlistID to item 1 of argv
    tell application "/System/Applications/Music.app"
        with timeout of 3 seconds
            set chosenPlaylist to first user playlist whose persistent ID is playlistID
            play chosenPlaylist
        end timeout
    end tell
end run"#,
        Some(&playlist.id),
    )
    .map(|_| ())
}

pub fn pause(playlist: &ApplePlaylist) -> Result<(), String> {
    run(
        r#"on run argv
    set playlistID to item 1 of argv
    if application "/System/Applications/Music.app" is running then
        tell application "/System/Applications/Music.app"
            with timeout of 3 seconds
                if player state is playing then
                    if persistent ID of current playlist is playlistID then pause
                end if
            end timeout
        end tell
    end if
end run"#,
        Some(&playlist.id),
    )
    .map(|_| ())
}

fn run(script: &str, id: Option<&str>) -> Result<String, String> {
    let output = Command::new("/usr/bin/osascript")
        .args(["-e", script])
        .args(id)
        .output()
        .map_err(|err| format!("Could not connect to Music. {err}"))?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let error = String::from_utf8_lossy(&output.stderr);
    if error.contains("(-1743)") {
        Err("Allow Bell Scheduler to control Music in System Settings under Privacy & Security → Automation, then try again.".into())
    } else if id.is_some() && error.contains("(-1728)") {
        Err("Music could not find the selected playlist. Choose it again in Audio settings.".into())
    } else {
        Err(format!("Music could not complete the request. {}", error.trim()))
    }
}
