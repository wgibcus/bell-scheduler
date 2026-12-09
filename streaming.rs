use crate::music::StreamingService;
use std::{
    process::Command,
    sync::mpsc::{self, Receiver, Sender},
    thread::{self, JoinHandle},
    time::Duration,
};

const CHROME: &str = "/Applications/Google Chrome.app";

pub fn sign_in(service: StreamingService) -> Result<(), String> {
    let status = Command::new("/usr/bin/open")
        .args(["-a", CHROME, service.sign_in_url()])
        .status()
        .map_err(|error| error.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err("Install Google Chrome to play streaming playlists.".into())
    }
}

pub struct Session {
    stop: Option<Sender<()>>,
    worker: Option<JoinHandle<()>>,
    errors: Receiver<String>,
    started: Receiver<()>,
}

impl Session {
    pub fn start(service: StreamingService, link: &str, testing: bool) -> Result<Self, String> {
        let url = service
            .playback_link(link)
            .ok_or(StreamingService::LINK_ERROR)?;
        let (stop, stopped) = mpsc::channel();
        let (report, errors) = mpsc::channel();
        let (confirm, started) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("streaming-playback".into())
            .spawn(move || {
                if !matches!(stopped.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                    return;
                }
                let tab = match Tab::open(url.as_str()) {
                    Ok(tab) => tab,
                    Err(error) => {
                        let _ = report.send(format!("{}: {error}", service.name()));
                        return;
                    }
                };
                if let Err(error) = play(service, &tab, &stopped, &confirm) {
                    let _ = report.send(format!("{}: {error}", service.name()));
                    // Leave the test page available for sign-in or manual playback.
                    if testing {
                        let _ = stopped.recv();
                    }
                }
            })
            .map_err(|error| format!("Could not start streaming playback. {error}"))?;
        Ok(Self {
            stop: Some(stop),
            worker: Some(worker),
            errors,
            started,
        })
    }

    pub fn take_started(&self) -> bool {
        self.started.try_recv().is_ok()
    }

    pub fn take_error(&self) -> Option<String> {
        self.errors.try_recv().ok()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct Tab(String);

impl Tab {
    fn open(url: &str) -> Result<Self, String> {
        run(
            r#"on run argv
    with timeout of 3 seconds
        tell application "/Applications/Google Chrome.app"
            set playerWindow to make new window
            set playerTab to active tab of playerWindow
            set URL of playerTab to item 1 of argv
            return id of playerTab as text
        end tell
    end timeout
end run"#,
            &[url],
        )
        .map(Self)
    }

    fn press_play(&self, javascript: &str) -> Result<bool, String> {
        let result = run(
            r#"on run argv
    with timeout of 3 seconds
        tell application "/Applications/Google Chrome.app"
            if not running then return "waiting"
            if (count of windows) is 0 then return "waiting"
            set playerTab to active tab of front window
            if (id of playerTab as text) is not item 1 of argv then return "waiting"
            activate
            set playerReady to execute playerTab javascript (item 2 of argv)
            if playerReady is not "focused" then return "waiting"
        end tell
        tell application "System Events"
            if not (frontmost of application process "Google Chrome") then return "waiting"
            key code 36
        end tell
    end timeout
    return "sent"
end run"#,
            &[&self.0, javascript],
        );
        result.map(|status| status == "sent").map_err(|error| {
            if error.contains("keystrokes") || error.contains("assistive access") {
                "Allow Bell Scheduler to send keystrokes in System Settings under Privacy & Security → Accessibility, then test again.".into()
            } else {
                error
            }
        })
    }

    fn check(&self, javascript: &str) -> Result<String, String> {
        run(
            r#"on run argv
    with timeout of 3 seconds
        tell application "/Applications/Google Chrome.app"
            if not running then return "closed"
            repeat with browserWindow in windows
                repeat with playerTab in tabs of browserWindow
                    if (id of playerTab as text) is item 1 of argv then
                        return execute playerTab javascript (item 2 of argv)
                    end if
                end repeat
            end repeat
        end tell
    end timeout
    return "closed"
end run"#,
            &[&self.0, javascript],
        )
    }
}

impl Drop for Tab {
    fn drop(&mut self) {
        let _ = run(
            r#"on run argv
    with timeout of 3 seconds
        tell application "/Applications/Google Chrome.app"
            if not running then return
            repeat with browserWindow in windows
                repeat with playerTab in tabs of browserWindow
                    if (id of playerTab as text) is item 1 of argv then
                        close playerTab
                        return
                    end if
                end repeat
            end repeat
        end tell
    end timeout
end run"#,
            &[&self.0],
        );
    }
}

fn play(
    service: StreamingService,
    tab: &Tab,
    stopped: &Receiver<()>,
    confirm: &Sender<()>,
) -> Result<(), String> {
    let (hosts, button, playing) = match service {
        StreamingService::YouTubeMusic => (
            "'music.youtube.com'",
            concat!(
                ":is(ytmusic-responsive-header-renderer, ytmusic-detail-header-renderer) ",
                ":is(ytmusic-play-button-renderer button, .play-button button, ",
                "button[aria-label^='Play'], #play-button button, ",
                "ytmusic-play-button-renderer #play-button[role='button'], ",
                "tp-yt-paper-icon-button#play-button, button#play-button), ",
                "ytmusic-player-bar #play-pause-button[aria-label='Play'], ",
                "ytmusic-player-bar #play-pause-button[title='Play']"
            ),
            "ytmusic-player-bar button[aria-label^='Pause'], ytmusic-player-bar #play-pause-button[title^='Pause']",
        ),
        StreamingService::Spotify => (
            "'open.spotify.com'",
            "main [data-testid='action-bar-row'] [data-testid='play-button'], main button[data-testid='play-button']",
            "button[data-testid='control-button-playpause'][aria-label='Pause']",
        ),
        StreamingService::SoundCloud => (
            "'soundcloud.com', 'www.soundcloud.com'",
            ".soundTitle__playButton button, button.playButton.sc-button-play",
            ".playControls__play.playing, .playControls__play[title='Pause']",
        ),
        StreamingService::Tidal => (
            "'listen.tidal.com', 'tidal.com', 'www.tidal.com'",
            "main button[data-test='play-button'], main button[data-test='play'], main button[data-testid='play-button'], main button[aria-label^='Play']",
            "button[data-test='pause'], button[data-test='pause-button']",
        ),
    };
    let script = |action: &str| {
        format!(
            r#"(() => {{
    if (![{}].includes(location.hostname)) return 'waiting';
    const media = [...document.querySelectorAll('audio, video')];
    if (media.some(element => !element.paused && !element.ended &&
        !element.muted && element.volume > 0 && element.currentTime > 0) ||
        (!media.length && (document.querySelector("{}") ||
            navigator.mediaSession?.playbackState === 'playing')))
        return 'playing';
    if (media.some(element => !element.paused && !element.ended))
        return 'waiting';
    const button = [...document.querySelectorAll("{}")].find(element =>
        element.getClientRects().length && !element.disabled &&
        element.getAttribute('aria-disabled') !== 'true' &&
        !/pause/i.test(element.getAttribute('aria-label') || ''));
    if (!button) return 'waiting';
    {}
}})()"#,
            hosts, playing, button, action
        )
    };
    let click = script("button.click(); return 'clicked';");
    let focus =
        script("button.focus(); return document.activeElement === button ? 'focused' : 'waiting';");
    let observe = script("return 'waiting';");
    let mut clicked = false;
    let mut waiting_after_click = 0;
    let mut keyboard_error = None;
    let mut key_sent = false;
    for _ in 0..30 {
        if !matches!(
            stopped.recv_timeout(Duration::from_millis(500)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ) {
            return Ok(());
        }
        if clicked {
            waiting_after_click += 1;
        }
        match tab.check(if clicked { &observe } else { &click })?.as_str() {
            "playing" => {
                let _ = confirm.send(());
                let _ = stopped.recv();
                return Ok(());
            }
            "closed" => return Err("The playlist tab was closed.".into()),
            "clicked" => clicked = true,
            _ => {}
        }
        if waiting_after_click >= 4 && !key_sent && keyboard_error.is_none() {
            match tab.press_play(&focus) {
                Ok(sent) => key_sent = sent,
                Err(error) => keyboard_error = Some(error),
            }
        }
    }
    if let Some(error) = keyboard_error {
        return Err(error);
    }
    Err("Playback did not start. Sign in to the service in Chrome and test the playlist link again.".into())
}

fn run(script: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new("/usr/bin/osascript")
        .args(["-e", script])
        .args(args)
        .output()
        .map_err(|error| format!("Could not control Chrome. {error}"))?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned());
    }
    let error = String::from_utf8_lossy(&output.stderr);
    if error.contains("(-1743)") {
        Err("Allow Bell Scheduler to control Google Chrome in System Settings under Privacy & Security → Automation.".into())
    } else if error.contains("Apple Events") || error.contains("Apple events") {
        Err("In Chrome, turn on View → Developer → Allow JavaScript from Apple Events, then test the playlist again.".into())
    } else if error.contains("(-10814)") || error.contains("(-1728)") {
        Err("Install Google Chrome and sign in to the streaming service there.".into())
    } else {
        Err(format!("Could not control Chrome. {}", error.trim()))
    }
}
