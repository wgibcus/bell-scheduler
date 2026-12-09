use crate::{
    music::{encrypted_id3, Announcement, Settings, Source},
    playlist,
    schedule::{self, Bell, Clock},
};
use std::{
    ffi::OsString,
    mem,
    os::windows::ffi::{OsStrExt, OsStringExt},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

#[repr(C)]
struct OpenFileName {
    size: u32,
    owner: isize,
    instance: isize,
    filter: *const u16,
    custom_filter: *mut u16,
    custom_capacity: u32,
    filter_index: u32,
    file: *mut u16,
    file_capacity: u32,
    file_title: *mut u16,
    title_capacity: u32,
    initial_directory: *const u16,
    title: *const u16,
    flags: u32,
    file_offset: u16,
    extension_offset: u16,
    default_extension: *const u16,
    data: isize,
    hook: usize,
    template: *const u16,
    reserved: *mut std::ffi::c_void,
    reserved_flags: u32,
    extended_flags: u32,
}

#[link(name = "comdlg32")]
extern "system" {
    fn GetOpenFileNameW(options: &mut OpenFileName) -> i32;
    fn CommDlgExtendedError() -> u32;
}

#[link(name = "winmm")]
extern "system" {
    fn mciSendStringW(command: *const u16, result: *mut u16, capacity: u32, callback: isize)
        -> u32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetShortPathNameW(path: *const u16, result: *mut u16, capacity: u32) -> u32;
}

fn short_path(path: &[u16]) -> Option<Vec<u16>> {
    let capacity = unsafe { GetShortPathNameW(path.as_ptr(), std::ptr::null_mut(), 0) };
    if capacity == 0 {
        return None;
    }
    let mut short = vec![0; capacity as usize];
    let length = unsafe { GetShortPathNameW(path.as_ptr(), short.as_mut_ptr(), capacity) };
    if length == 0 || length >= capacity {
        return None;
    }
    short.truncate(length as usize + 1);
    (short.len() < path.len()).then_some(short)
}

fn pick(title: &str, multiple: bool) -> Result<Vec<PathBuf>, String> {
    let mut buffer = vec![0_u16; 65536];
    let filter = super::wide(
        "Audio files (*.mp3, *.wav, *.wma, *.mid, *.midi)\0*.mp3;*.wav;*.wma;*.mid;*.midi\0",
    );
    let title = super::wide(title);
    // Unused OPENFILENAME fields must be zero.
    let mut options: OpenFileName = unsafe { mem::zeroed() };
    options.size = mem::size_of::<OpenFileName>() as u32;
    options.filter = filter.as_ptr();
    options.filter_index = 1;
    options.file = buffer.as_mut_ptr();
    options.file_capacity = buffer.len() as u32;
    options.title = title.as_ptr();
    // Explorer-style multi-select, existing paths and files, preserve working directory.
    options.flags = 0x0008_1808 | if multiple { 0x200 } else { 0 };
    if unsafe { GetOpenFileNameW(&mut options) } == 0 {
        return match unsafe { CommDlgExtendedError() } {
            0 => Ok(Vec::new()),
            _ => Err("Could not open the audio file picker.".into()),
        };
    }
    let mut entries = buffer
        .split(|unit| *unit == 0)
        .take_while(|entry| !entry.is_empty());
    let first = PathBuf::from(OsString::from_wide(entries.next().unwrap_or_default()));
    let mut entries = entries.peekable();
    if entries.peek().is_none() {
        return Ok(vec![first]);
    }
    Ok(entries
        .map(|name| first.join(OsString::from_wide(name)))
        .collect())
}

pub(super) type Import = (Vec<PathBuf>, Vec<String>);
pub(super) type BellChoice = Result<Option<PathBuf>, String>;

pub(super) fn pick_bell(title: &'static str, folder: PathBuf) -> mpsc::Receiver<BellChoice> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let result = pick(title, false).and_then(|paths| {
            paths
                .into_iter()
                .next()
                .map(|path| import_track(&path, &folder))
                .transpose()
        });
        let _ = sender.send(result);
    });
    receiver
}

pub(super) fn import(folder: PathBuf) -> mpsc::Receiver<Import> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut tracks = Vec::new();
        let mut errors = Vec::new();
        match pick("Add audio to the music playlist", true) {
            Ok(paths) => {
                for path in paths {
                    match import_track(&path, &folder) {
                        Ok(track) => tracks.push(track),
                        Err(error) => errors.push(error),
                    }
                }
            }
            Err(error) => errors.push(error),
        }
        let _ = sender.send((tracks, errors));
    });
    receiver
}

fn import_track(path: &Path, folder: &Path) -> Result<PathBuf, String> {
    use crate::storage::{copy_audio_file, AudioImportError};

    copy_audio_file(path, folder, validate_track).map_err(|error| match error {
        AudioImportError::Storage(error) => {
            format!("Could not copy {} to {}. {error}", path.display(), folder.display())
        }
        AudioImportError::Invalid(message) => message,
    })
}

pub(crate) fn validate_track(path: &Path) -> Result<(), String> {
    Track::open(path).map(drop)
}

pub(crate) fn play_bell(path: &Path) -> std::io::Result<()> {
    let track = Track::open(path).map_err(std::io::Error::other)?;
    track
        .run("play", "wait")
        .map(|_| ())
        .map_err(|()| std::io::Error::other(format!("Windows could not play {}.", path.display())))
}

pub(super) fn play_alarm(file: Option<&Path>) -> Result<(), String> {
    if let Some(path) = file {
        if let Err(error) = play_bell(path) {
            return match crate::schedule::play_wave(&crate::schedule::alarm_wave()) {
                Ok(()) => Err(format!("Custom alarm unavailable. Played the built-in alarm. {error}")),
                Err(alarm_error) => Err(format!("Could not play the emergency alarm. {alarm_error}")),
            };
        }
        return Ok(());
    }
    crate::schedule::play_wave(&crate::schedule::alarm_wave())
        .map_err(|error| format!("Could not play the emergency alarm. {error}"))
}

pub(super) fn speak(announcement: Announcement) -> Result<(), String> {
    const SCRIPT: &str = r#"
        $ErrorActionPreference = 'Stop'
        $speaker = New-Object -ComObject SAPI.SpVoice
        $voices = $speaker.GetVoices(('Gender=' + $env:BELL_SPEECH_GENDER))
        if ($voices.Count -eq 0) { exit 2 }
        $speaker.Voice = $voices.Item(0)
        $null = $speaker.Speak($env:BELL_SPEECH_TEXT, 16)
    "#;
    let gender = if announcement.male_voice { "Male" } else { "Female" };
    let executable = super::system_directory()
        .map_err(|error| format!("Could not start Windows speech. {error}"))?
        .join("WindowsPowerShell/v1.0/powershell.exe");
    let output = Command::new(executable)
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .env("BELL_SPEECH_GENDER", gender)
        .env("BELL_SPEECH_TEXT", announcement.text)
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .output()
        .map_err(|error| format!("Could not start Windows speech. {error}"))?;
    match output.status.code() {
        Some(0) => Ok(()),
        Some(2) => Err(format!("Windows has no installed {gender} speech voice.")),
        _ => Err(format!("Windows could not speak the {} announcement.", announcement.label)),
    }
}

fn command(command: &[u16]) -> Result<String, ()> {
    let mut buffer = [0_u16; 64];
    let code = unsafe {
        mciSendStringW(
            command.as_ptr(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            0,
        )
    };
    if code != 0 {
        return Err(());
    }
    let end = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    Ok(String::from_utf16_lossy(&buffer[..end]))
}

struct Track(String);

impl Track {
    fn open(path: &Path) -> Result<Self, String> {
        static NEXT_ALIAS: AtomicUsize = AtomicUsize::new(0);
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy();
        let extension = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        let device = match extension.as_str() {
            "mp3" | "wma" => "MPEGVideo",
            "wav" => "waveaudio",
            "mid" | "midi" => "sequencer",
            _ => return Err(format!("{name}: Choose an MP3, WAV, WMA, or MIDI file.")),
        };
        if extension == "mp3" {
            match encrypted_id3(path) {
                Ok(true) => return Err(format!("{name}: Encrypted MP3 files cannot be added.")),
                Ok(false) => {}
                Err(error) => return Err(format!("Could not read {name}. {error}")),
            }
        }
        let track = Self(format!(
            "belltrack{}",
            NEXT_ALIAS.fetch_add(1, Ordering::Relaxed)
        ));
        let open = |path: &[u16]| {
            let open: Vec<_> = "open \""
                .encode_utf16()
                .chain(path[..path.len() - 1].iter().copied())
                .chain(format!("\" type {device} alias {} wait", track.0).encode_utf16())
                .chain([0])
                .collect();
            command(&open)
        };
        let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        let unreadable =
            || format!("{name}: Windows could not read the audio. It may be damaged or encrypted.");
        // Some MCI drivers only accept a long filename through its DOS alias.
        if open(&wide).is_err() && !short_path(&wide).is_some_and(|short| open(&short).is_ok()) {
            return Err(unreadable());
        }
        track
            .run("set", "time format milliseconds")
            .map_err(|_| unreadable())?;
        if !track
            .run("status", "length")
            .ok()
            .and_then(|n| n.parse::<u64>().ok())
            .is_some_and(|n| n > 0)
        {
            return Err(unreadable());
        }
        Ok(track)
    }

    fn run(&self, verb: &str, arguments: &str) -> Result<String, ()> {
        command(&super::wide(&format!("{verb} {} {arguments}", self.0)))
    }

    fn playing(&self) -> bool {
        self.run("status", "mode")
            .is_ok_and(|mode| mode == "playing")
    }

    fn number(&self, status: &str) -> Option<u64> {
        self.run("status", status).ok()?.parse().ok()
    }

    fn play(path: &Path, from: u64) -> Result<Self, String> {
        let track = Self::open(path)?;
        if track.number("length").is_some_and(|length| from < length)
            && track.run("play", &format!("from {from}")).is_ok()
        {
            Ok(track)
        } else {
            Err(format!("Could not play {}.", path.display()))
        }
    }
}

impl Drop for Track {
    fn drop(&mut self) {
        let _ = self.run("close", "wait");
    }
}

type BellTime = ((i32, usize, usize), u16);

#[derive(Clone, Copy, PartialEq, Eq)]
enum MusicWindow {
    Scheduled(BellTime),
    Manual(Instant),
}

pub(super) struct Playback {
    track: Option<(Track, usize, PathBuf)>,
    window: Option<MusicWindow>,
    manual_until: Option<Instant>,
    silenced_window: Option<BellTime>,
    cancelled_bell: Option<BellTime>,
    exhausted: bool,
    playlist: Vec<PathBuf>,
    shuffle: bool,
    history: playlist::History,
}

impl Playback {
    pub(super) fn new(schedule: &Path) -> Self {
        Self {
            track: None,
            window: None,
            manual_until: None,
            silenced_window: None,
            cancelled_bell: None,
            exhausted: false,
            playlist: Vec::new(),
            shuffle: false,
            history: playlist::History::load(schedule),
        }
    }

    pub(super) fn stop(&mut self, settings: &mut Settings) {
        if let Some((track, index, identity)) = self.track.take() {
            settings.position = (!self.shuffle && track.playing())
                .then(|| track.number("position"))
                .flatten()
                .map(|ms| (identity, index, ms as f64 / 1000.0));
        }
    }

    pub(super) fn manual_on(&self) -> bool {
        self.manual_until.is_some()
    }

    pub(super) fn toggle_manual(
        &mut self,
        bells: &[Bell],
        settings: &Settings,
        now: Clock,
    ) -> Result<(), &'static str> {
        if self.manual_on() {
            self.end_manual(upcoming(bells, now));
            return Ok(());
        }
        if settings.playlist.is_empty() {
            return Err("Add audio to the music playlist first.");
        }
        let (bell, _) = schedule::next_bell(bells, now, |offset, minute| {
            self.bell_cancelled(now, offset, minute)
        })
        .ok_or("Schedule a bell with playlist music first.")?;
        if bell.before.source != Source::Playlist || bell.before.minutes == 0 {
            return Err("Set a playlist duration on the next scheduled bell first.");
        }
        let duration = Duration::from_secs(u64::from(bell.before.minutes) * 60);
        self.manual_until = Some(Instant::now() + duration);
        Ok(())
    }

    fn end_manual(&mut self, scheduled: Option<BellTime>) {
        self.manual_until = None;
        self.silenced_window = scheduled;
    }

    pub(super) fn cancel_current_window(&mut self, bells: &[Bell], now: Clock, armed: bool) {
        if let Some(MusicWindow::Scheduled(window)) = self.window {
            self.cancelled_bell = Some(window);
        }
        if self.manual_on() {
            let scheduled = armed.then(|| upcoming(bells, now)).flatten();
            if let Some(window) = scheduled {
                self.cancelled_bell = Some(window);
            }
            self.end_manual(scheduled);
        }
    }

    pub(super) fn bell_cancelled(&self, now: Clock, offset: usize, minute: u16) -> bool {
        self.cancelled_bell == Some((now.date_at(offset), minute))
    }

    pub(super) fn update(
        &mut self,
        bells: &[Bell],
        settings: &mut Settings,
        now: Clock,
        armed: bool,
        errors: &mpsc::Sender<String>,
    ) {
        let scheduled = upcoming(bells, now);
        if self.manual_until.is_some_and(|until| Instant::now() >= until)
            || (self.manual_on() && settings.playlist.is_empty())
        {
            self.end_manual(scheduled);
        }
        let window = self.manual_until.map(MusicWindow::Manual).or_else(|| {
            scheduled
                .filter(|&window| {
                    armed && !settings.playlist.is_empty()
                        && Some(window) != self.cancelled_bell
                        && Some(window) != self.silenced_window
                })
                .map(MusicWindow::Scheduled)
        });
        let playlist_changed =
            self.playlist != settings.playlist || self.shuffle != settings.playlist_shuffle;
        if self.window != window || playlist_changed {
            let taking_over = matches!(self.window, Some(MusicWindow::Scheduled(_)))
                && matches!(window, Some(MusicWindow::Manual(_)));
            if !taking_over || playlist_changed {
                self.stop(settings);
            }
            self.exhausted = false;
            self.window = window;
            self.playlist.clone_from(&settings.playlist);
            self.shuffle = settings.playlist_shuffle;
            if self.shuffle {
                settings.position = None;
            }
        }
        if self.history.begin_day(now.date) {
            self.exhausted = false;
            if let Some((track, _, identity)) = &self.track {
                if track.playing() {
                    self.record(identity.clone(), false, errors);
                }
            }
        }
        if window.is_none() || self.exhausted {
            return;
        }
        if self
            .track
            .as_ref()
            .is_some_and(|(track, _, _)| track.playing())
        {
            return;
        }
        self.track = None;
        if let Some((index, identity, seconds)) = settings
            .position
            .take()
            .and_then(|position| self.history.resume(&self.playlist, self.shuffle, position))
        {
            if let Ok(track) = Track::play(&self.playlist[index], (seconds * 1000.0).round() as u64)
            {
                self.record(identity.clone(), false, errors);
                self.track = Some((track, index, identity));
                return;
            }
        }
        for (index, identity, starts_new_pass) in
            self.history.candidates(&self.playlist, self.shuffle)
        {
            match Track::play(&self.playlist[index], 0) {
                Ok(track) => {
                    self.record(identity.clone(), starts_new_pass, errors);
                    self.track = Some((track, index, identity));
                    return;
                }
                Err(error) => {
                    let _ = errors.send(error);
                }
            }
        }
        self.exhausted = true;
        if self.manual_on() {
            self.end_manual(scheduled);
            let _ = errors.send("No more tracks are available in the music playlist.".into());
        }
    }

    fn record(&mut self, identity: PathBuf, starts_new_pass: bool, errors: &mpsc::Sender<String>) {
        if let Err(error) = self.history.record_candidate(identity, starts_new_pass) {
            let _ = errors.send(format!("Could not save playlist history. {error}"));
        }
    }
}

fn upcoming(bells: &[Bell], now: Clock) -> Option<BellTime> {
    let second = i32::from(now.minute) * 60 + i32::from(now.second);
    [0, 1].into_iter().find_map(|offset| {
        let day = now.scheduled_day(offset);
        bells
            .iter()
            .filter(|bell| {
                bell.enabled
                    && bell.days & (1 << day) != 0
                    && bell.before.source == Source::Playlist
            })
            .filter(|bell| {
                let until = i32::from(bell.minute) * 60 + offset as i32 * 86_400 - second;
                (1..=i32::from(bell.before.minutes) * 60).contains(&until)
            })
            .map(|bell| bell.minute)
            .min()
            .map(|minute| (now.date_at(offset), minute))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_music_uses_next_bell_duration_and_stops_without_cancelling_bell() {
        use crate::{music::Slot, schedule::Sound};

        let bells = [2, 5].map(|minutes| Bell {
            name: "Test bell".into(),
            minute: 540 + (minutes - 2) * 20,
            days: 127,
            sound: Sound::Silent,
            enabled: true,
            before: Slot {
                source: Source::Playlist,
                minutes,
            },
        });
        let now = Clock {
            day: 0,
            date: 1,
            calendar_date: (2026, 1, 1),
            short_day: false,
            minute: 539,
            second: 0,
        };
        let mut settings = Settings {
            playlist: vec!["unused.wav".into()],
            ..Settings::default()
        };
        let mut playback = Playback::new(Path::new("schedule.txt"));
        let start = Instant::now();
        playback.toggle_manual(&bells, &settings, now).unwrap();
        let deadline = playback.manual_until.unwrap();
        assert!(deadline >= start + Duration::from_secs(120));
        assert!(deadline <= Instant::now() + Duration::from_secs(120));

        playback.toggle_manual(&bells, &settings, now).unwrap();
        let (errors, received) = mpsc::channel();
        playback.update(&bells, &mut settings, now, true, &errors);
        assert!(!playback.manual_on());
        assert!(playback.window.is_none());
        assert!(received.try_recv().is_err());
        assert!(!playback.bell_cancelled(now, 0, 540));

        playback.toggle_manual(&bells, &settings, now).unwrap();
        playback.manual_until = Some(Instant::now());
        playback.update(&bells, &mut settings, now, true, &errors);
        assert!(!playback.manual_on());
        assert!(playback.window.is_none());
        assert!(received.try_recv().is_err());
        assert!(!playback.bell_cancelled(now, 0, 540));
    }

    #[test]
    fn validates_wav_and_rejects_encrypted_mp3() {
        let directory = std::env::temp_dir().join(format!("bell-playlist-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let wave = directory.join("track.wav");
        let encrypted = directory.join("protected.mp3");
        std::fs::write(&wave, crate::schedule::wave(0)).unwrap();
        std::fs::write(&encrypted, b"ID3\x04\0\0\0\0\0\x0bTIT2\0\0\0\x01\0\x04\0").unwrap();
        let valid = Track::open(&wave).map(drop);
        let rejected = Track::open(&encrypted).err();
        std::fs::remove_file(wave).unwrap();
        std::fs::remove_file(encrypted).unwrap();
        std::fs::remove_dir(directory).unwrap();
        assert!(valid.is_ok(), "{valid:?}");
        assert!(rejected.unwrap().contains("Encrypted MP3"));
    }

    #[test]
    fn advances_resumes_and_loops_the_playlist() {
        use crate::{music::Slot, schedule::Sound, web_password};
        use std::{
            fs, thread,
            time::{Duration, Instant},
        };

        let nonce = web_password::hex(&web_password::random::<8>().unwrap());
        let folder = std::env::temp_dir().join(format!("bell-playback-{nonce}"));
        fs::create_dir_all(&folder).unwrap();
        let mut settings = Settings::default();
        for (name, size) in [("short", 8820_u32), ("long", 220_500), ("last", 8820)] {
            let mut wave = crate::schedule::wave(0);
            wave.resize(size as usize + 44, 0);
            wave[4..8].copy_from_slice(&(size + 36).to_le_bytes());
            wave[40..44].copy_from_slice(&size.to_le_bytes());
            wave[44..].fill(0);
            let path = folder.join(format!("{name}.wav"));
            fs::write(&path, wave).unwrap();
            settings.playlist.push(path);
        }
        let bells = [540, 600].map(|minute| Bell {
            name: "Test bell".into(),
            minute,
            days: 127,
            sound: Sound::Silent,
            enabled: true,
            before: Slot {
                source: Source::Playlist,
                minutes: 1,
            },
        });
        let mut now = Clock {
            day: 0,
            date: 1,
            calendar_date: (2026, 1, 1),
            short_day: false,
            minute: 539,
            second: 0,
        };
        let (errors, received) = mpsc::channel();
        let mut playback = Playback::new(&folder.join("schedule.txt"));
        playback.update(&bells, &mut settings, now, true, &errors);
        assert_eq!(
            playback.track.as_ref().map(|(_, i, _)| *i),
            Some(0),
            "{:?}",
            received.try_recv()
        );
        let until = Instant::now() + Duration::from_secs(3);
        while playback.track.as_ref().is_some_and(|(_, i, _)| *i == 0) && Instant::now() < until {
            thread::sleep(Duration::from_millis(40));
            playback.update(&bells, &mut settings, now, true, &errors);
        }
        assert_eq!(playback.track.as_ref().map(|(_, i, _)| *i), Some(1));
        thread::sleep(Duration::from_millis(150));

        now.minute = 540;
        playback.update(&bells, &mut settings, now, true, &errors);
        assert!(playback.track.is_none());
        let saved = settings.position.as_ref().unwrap().2;
        assert!(saved > 0.0);
        now.minute = 599;
        playback.update(&bells, &mut settings, now, true, &errors);
        let (track, index, _) = playback.track.as_ref().unwrap();
        assert_eq!(*index, 1);
        assert!(track.number("position").unwrap() >= (saved * 1000.0).round() as u64);

        for (previous, next) in [(1, 2), (2, 0)] {
            let until = Instant::now() + Duration::from_secs(8);
            while playback
                .track
                .as_ref()
                .is_some_and(|(_, i, _)| *i == previous)
                && Instant::now() < until
            {
                thread::sleep(Duration::from_millis(40));
                playback.update(&bells, &mut settings, now, true, &errors);
            }
            assert_eq!(playback.track.as_ref().map(|(_, i, _)| *i), Some(next));
        }
        assert!(received.try_recv().is_err());

        playback.cancel_current_window(&bells, now, true);
        playback.update(&bells, &mut settings, now, false, &errors);
        assert!(playback.track.is_none());
        playback.update(&bells, &mut settings, now, true, &errors);
        assert!(playback.track.is_none());
        assert!(!playback.bell_cancelled(now, 0, 540));
        assert!(playback.bell_cancelled(now, 0, 600));
        assert!(!playback.bell_cancelled(now, 1, 600));

        drop(playback);
        fs::remove_dir_all(folder).unwrap();
    }
}
