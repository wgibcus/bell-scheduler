#[cfg(unix)]
use std::time::{SystemTime, UNIX_EPOCH};
use crate::music::{self, Announcement, Settings, Slot};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};
#[cfg(all(not(target_os = "macos"), not(windows)))]
use std::process::Command;
#[cfg(not(target_os = "macos"))]
use std::sync::mpsc;

pub const SHORT_DAY: usize = 7;
pub const DAYS: [&str; 8] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun", "Short Day"];
pub const SOUNDS: [&str; 6] = [
    "Warm chime",
    "Bright bell",
    "Double tone",
    "School bell",
    "Doorbell",
    "Church bell",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sound {
    Silent,
    BuiltIn(usize),
    File(PathBuf),
}

impl Sound {
    pub fn name(&self) -> std::borrow::Cow<'_, str> {
        match self {
            Self::Silent => "No sound".into(),
            Self::BuiltIn(index) => SOUNDS[*index].into(),
            Self::File(path) => path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy(),
        }
    }

    fn parse(value: &str) -> Option<Self> {
        if value == "none" {
            return Some(Self::Silent);
        }
        if let Some(file) = value.strip_prefix("file:") {
            let path = music::decode(file).filter(|path| !path.is_empty())?;
            return Some(Self::File(path.into()));
        }
        let index = value.parse().ok().filter(|&index| index < SOUNDS.len())?;
        Some(Self::BuiltIn(index))
    }

    fn serialize(&self) -> String {
        match self {
            Self::Silent => "none".into(),
            Self::BuiltIn(index) => index.to_string(),
            Self::File(path) => format!("file:{}", music::encode(&path.to_string_lossy())),
        }
    }
}

#[derive(Clone)]
pub struct Bell {
    pub name: String,
    pub minute: u16,
    pub days: u8,
    pub sound: Sound,
    pub enabled: bool,
    pub before: Slot,
}

const ADDITIONAL_BELLS: [(&str, u16, usize); 2] = [
    ("Mid-morning return", 660, 0),
    ("Lunch return", 810, 0),
];

pub fn examples() -> Vec<Bell> {
    [
        ("Morning start", 540, 0),
        ("Mid-morning break", 630, 1),
        ("Lunch break", 750, 0),
        ("End of day", 930, 2),
    ]
    .into_iter()
    .chain(ADDITIONAL_BELLS)
    .map(|(name, minute, sound)| weekday_bell(name, minute, sound))
    .collect()
}

fn weekday_bell(name: &str, minute: u16, sound: usize) -> Bell {
    Bell {
        name: name.into(),
        minute,
        days: 31,
        sound: Sound::BuiltIn(sound),
        enabled: true,
        before: Slot::default(),
    }
}

pub fn time_text(minute: u16) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

pub const TIME_ERROR: &str = "Enter a 24-hour time from 00:00 to 23:59, such as 09:05.";

pub fn parse_time(value: &str) -> Option<u16> {
    let (hour, minute) = value.trim().split_once(':')?;
    if !(1..=2).contains(&hour.len())
        || minute.len() != 2
        || !hour
            .bytes()
            .chain(minute.bytes())
            .all(|digit| digit.is_ascii_digit())
    {
        return None;
    }
    let (hour, minute) = (hour.parse::<u16>().ok()?, minute.parse::<u16>().ok()?);
    (hour < 24 && minute < 60).then(|| hour * 60 + minute)
}

pub fn days_text(mask: u8) -> String {
    match mask {
        31 => "Weekdays".into(),
        96 => "Weekends".into(),
        127 => "Every day".into(),
        255 => "Every day · Short Day".into(),
        _ => DAYS
            .iter()
            .enumerate()
            .filter_map(|(i, d)| (mask & (1 << i) != 0).then_some(*d))
            .collect::<Vec<_>>()
            .join(" · "),
    }
}

pub fn load(path: &Path) -> std::io::Result<(bool, Vec<Bell>, Settings)> {
    let source = fs::read_to_string(path)?;
    let mut lines = source.lines().peekable();
    let invalid = || std::io::Error::new(std::io::ErrorKind::InvalidData, "Invalid schedule");
    let (armed, version) = match lines.next() {
        Some("paused") => (false, 1),
        Some("active") => (true, 1),
        Some("paused-v2") => (false, 2),
        Some("active-v2") => (true, 2),
        Some("paused-v3") => (false, 3),
        Some("active-v3") => (true, 3),
        Some("paused-v4") => (false, 4),
        Some("active-v4") => (true, 4),
        Some("paused-v5") => (false, 5),
        Some("active-v5") => (true, 5),
        Some("paused-v6") => (false, 6),
        Some("active-v6") => (true, 6),
        Some("paused-v7") => (false, 7),
        Some("active-v7") => (true, 7),
        Some("paused-v8") => (false, 8),
        Some("active-v8") => (true, 8),
        Some("paused-v9") => (false, 9),
        Some("active-v9") => (true, 9),
        _ => return Err(invalid()),
    };
    let versioned = version >= 2;
    let settings = if versioned {
        let message = music::decode(lines.next().ok_or_else(invalid)?).ok_or_else(invalid)?;
        let playlist = lines
            .next()
            .ok_or_else(invalid)?
            .split_whitespace()
            .map(|path| music::decode(path).map(PathBuf::from))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(invalid)?;
        let position = lines.next().ok_or_else(invalid)?;
        let position = if position.is_empty() {
            None
        } else {
            let mut fields = position.split_whitespace();
            let path = fields.next().and_then(music::decode).ok_or_else(invalid)?;
            let index = fields
                .next()
                .and_then(|text| text.parse().ok())
                .ok_or_else(invalid)?;
            let seconds = fields
                .next()
                .and_then(|text| text.parse::<f64>().ok())
                .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
                .ok_or_else(invalid)?;
            Some((PathBuf::from(path), index, seconds))
        };
        let alarm_file = if version >= 3 {
            let path = lines.next().ok_or_else(invalid)?;
            if path.is_empty() {
                None
            } else {
                Some(PathBuf::from(music::decode(path).ok_or_else(invalid)?))
            }
        } else {
            None
        };
        let short_day_date = if version >= 4 {
            let date = lines.next().ok_or_else(invalid)?;
            if date.is_empty() {
                None
            } else {
                Some(date.parse().map_err(|_| invalid())?)
            }
        } else {
            None
        };
        // Some v5 files were written before the Apple Music header was added.
        let has_apple_header = version >= 6
            || (version == 5 && lines.peek().is_some_and(|line| !line.contains('\t')));
        let apple_playlist = if has_apple_header {
            let value = lines.next().ok_or_else(invalid)?;
            if value.is_empty() {
                None
            } else {
                let (id, name) = value.split_once(' ').ok_or_else(invalid)?;
                let name = music::decode(name).ok_or_else(invalid)?;
                Some(music::ApplePlaylist::new(id, name).ok_or_else(invalid)?)
            }
        } else {
            None
        };
        let playlist_shuffle = version >= 7
            && match lines.next() {
                Some("0") => false,
                Some("1") => true,
                _ => return Err(invalid()),
            };
        let mut announcements = Announcement::defaults();
        if version >= 8 {
            for announcement in &mut announcements {
                let mut fields = lines.next().ok_or_else(invalid)?.split('\t');
                announcement.male_voice = match fields.next() {
                    Some("0") => false,
                    Some("1") => true,
                    _ => return Err(invalid()),
                };
                announcement.label = fields.next().and_then(music::decode).ok_or_else(invalid)?;
                announcement.text = fields.next().and_then(music::decode).ok_or_else(invalid)?;
            }
        }
        let minimise_to_tray = version < 9
            || match lines.next() {
                Some("0") => false,
                Some("1") => true,
                _ => return Err(invalid()),
            };
        Settings {
            apple_playlist,
            short_day_date,
            minimise_to_tray,
            alarm_file,
            message,
            playlist,
            playlist_shuffle,
            announcements,
            position,
        }
    } else {
        Settings {
            minimise_to_tray: true,
            ..Settings::default()
        }
    };
    let mut bells = lines
        .map(|line| {
            let mut parts = line.splitn(if versioned { 7 } else { 5 }, '\t');
            let minute = parts.next()?.parse().ok().filter(|&m: &u16| m < 1440)?;
            let days = parts
                .next()?
                .parse()
                .ok()
                .filter(|&d: &u8| d > 0)?;
            let sound = Sound::parse(parts.next()?)?;
            let enabled = match parts.next()? {
                "1" => true,
                "0" => false,
                _ => return None,
            };
            let before = if versioned {
                let slot = Slot::parse(parts.next()?)?;
                parts.next()?; // Older schedules stored a second music slot here.
                slot
            } else {
                Slot::default()
            };
            let name = parts.next()?.to_owned();
            Some(Bell {
                name,
                minute,
                days,
                sound,
                enabled,
                before,
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "Invalid bell entry")
        })?;
    if version < 6 {
        for (name, minute, sound) in ADDITIONAL_BELLS {
            if !bells.iter().any(|bell| bell.minute == minute && bell.days & 31 != 0) {
                bells.push(weekday_bell(name, minute, sound));
            }
        }
        if let Err(error) = save(path, armed, &bells, &settings) {
            eprintln!("Could not save the new bells: {error}");
        }
    }
    Ok((armed, bells, settings))
}

pub fn save(path: &Path, armed: bool, bells: &[Bell], settings: &Settings) -> std::io::Result<()> {
    use std::fmt::Write as _;
    let mut text = String::from(if armed { "active-v9\n" } else { "paused-v9\n" });
    let _ = writeln!(text, "{}", music::encode(&settings.message));
    let playlist = settings
        .playlist
        .iter()
        .map(|path| music::encode(&path.to_string_lossy()))
        .collect::<Vec<_>>()
        .join(" ");
    let _ = writeln!(text, "{playlist}");
    if let Some((path, index, seconds)) = &settings.position {
        let _ = writeln!(
            text,
            "{} {index} {seconds}",
            music::encode(&path.to_string_lossy())
        );
    } else {
        text.push('\n');
    }
    if let Some(path) = &settings.alarm_file {
        let _ = write!(text, "{}", music::encode(&path.to_string_lossy()));
    }
    text.push('\n');
    if let Some(date) = settings.short_day_date {
        let _ = write!(text, "{date}");
    }
    text.push('\n');
    if let Some(playlist) = &settings.apple_playlist {
        let _ = write!(text, "{} {}", playlist.id, music::encode(&playlist.name));
    }
    text.push('\n');
    let _ = writeln!(text, "{}", u8::from(settings.playlist_shuffle));
    for announcement in &settings.announcements {
        let _ = writeln!(
            text,
            "{}\t{}\t{}",
            u8::from(announcement.male_voice),
            music::encode(&announcement.label),
            music::encode(&announcement.text),
        );
    }
    let _ = writeln!(text, "{}", u8::from(settings.minimise_to_tray));
    for bell in bells {
        let name = bell.name.replace(['\r', '\n'], " ");
        let _ = writeln!(
            text,
            "{}\t{}\t{}\t{}\t{}\t{}\t{}",
            bell.minute,
            bell.days,
            bell.sound.serialize(),
            u8::from(bell.enabled),
            bell.before.serialize(),
            "1:off", // Keep compatibility with the existing schedule format.
            name
        );
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("new");
    fs::write(&temporary, text)?;
    fs::rename(temporary, path)
}

#[derive(Clone, Copy)]
pub struct Clock {
    pub day: usize,
    pub date: i32,
    pub calendar_date: (i32, usize, usize),
    pub short_day: bool,
    pub minute: u16,
    pub second: u16,
}

impl Clock {
    pub fn date_text(self, offset: usize) -> String {
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        let (year, month, day) = self.date_at(offset);
        format!("{day} {} {year}", MONTHS[month - 1])
    }

    pub fn date_at(self, offset: usize) -> (i32, usize, usize) {
        let (mut year, mut month, mut day) = self.calendar_date;
        let month_length = match month {
            2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        };
        // The scheduler only looks up to seven days ahead.
        day += offset;
        if day > month_length {
            day -= month_length;
            month += 1;
            if month == 13 {
                month = 1;
                year += 1;
            }
        }
        (year, month, day)
    }

    pub fn scheduled_day(self, offset: usize) -> usize {
        if offset == 0 && self.short_day {
            SHORT_DAY
        } else {
            (self.day + offset) % 7
        }
    }
}

#[cfg(unix)]
pub fn local_clock() -> Clock {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as libc::time_t;
    let mut local = std::mem::MaybeUninit::<libc::tm>::zeroed();
    let local = unsafe {
        libc::localtime_r(&seconds, local.as_mut_ptr());
        local.assume_init()
    };
    Clock {
        short_day: false,
        day: ((local.tm_wday + 6) % 7) as usize,
        date: local.tm_year * 400 + local.tm_yday,
        calendar_date: (local.tm_year + 1900, local.tm_mon as usize + 1, local.tm_mday as usize),
        minute: (local.tm_hour * 60 + local.tm_min) as u16,
        second: local.tm_sec as u16,
    }
}

#[cfg(windows)]
pub fn local_clock() -> Clock {
    #[repr(C)]
    #[derive(Default)]
    struct SystemTimeFields {
        year: u16,
        month: u16,
        weekday: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        millisecond: u16,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetLocalTime(time: *mut SystemTimeFields);
    }
    let mut local = SystemTimeFields::default();
    unsafe { GetLocalTime(&mut local) };
    Clock {
        short_day: false,
        day: ((local.weekday + 6) % 7) as usize,
        date: i32::from(local.year) * 512 + i32::from(local.month) * 32 + i32::from(local.day),
        calendar_date: (i32::from(local.year), usize::from(local.month), usize::from(local.day)),
        minute: local.hour * 60 + local.minute,
        second: local.second,
    }
}

pub fn next_bell(
    bells: &[Bell],
    now: Clock,
    cancelled: impl Fn(usize, u16) -> bool,
) -> Option<(&Bell, usize)> {
    (0..=7).find_map(|offset| {
        let day = now.scheduled_day(offset);
        bells
            .iter()
            .filter(|b| {
                b.enabled
                    && b.days & (1 << day) != 0
                    && (offset > 0 || b.minute > now.minute)
                    && !cancelled(offset, b.minute)
            })
            .min_by_key(|b| b.minute)
            .map(|b| (b, offset))
    })
}

#[derive(Default)]
pub struct Ringer {
    date: Option<i32>,
    rung: HashSet<u16>,
}

impl Ringer {
    pub fn due(&mut self, bells: &[Bell], now: Clock, armed: bool) -> Vec<usize> {
        if self.date != Some(now.date) {
            self.date = Some(now.date);
            self.rung.clear();
        }
        if !self.rung.insert(now.minute) || !armed {
            return Vec::new();
        }
        bells
            .iter()
            .enumerate()
            .filter(|(_, b)| b.enabled && b.minute == now.minute && b.days & (1 << now.scheduled_day(0)) != 0)
            .map(|(index, _)| index)
            .collect()
    }
}

#[cfg(not(target_os = "macos"))]
pub fn play(sounds: Vec<Sound>, sender: mpsc::Sender<String>) {
    if sounds.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        for sound in sounds {
            if let Err(error) = play_one(sound) {
                let _ = sender.send(format!("Could not play the bell. {error}"));
                break;
            }
        }
    });
}

#[cfg(all(not(target_os = "macos"), not(windows)))]
fn play_one(sound: Sound) -> std::io::Result<()> {
    let (path, temporary) = match sound {
        Sound::Silent => return Ok(()),
        Sound::BuiltIn(index) => {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = std::env::temp_dir()
                .join(format!("bell-scheduler-{}-{stamp}.wav", std::process::id()));
            fs::write(&path, wave(index))?;
            (path, true)
        }
        Sound::File(path) => (path, false),
    };
    let result = Command::new("paplay")
        .arg(&path)
        .status()
        .or_else(|_| Command::new("aplay").arg(&path).status());
    if temporary {
        let _ = fs::remove_file(path);
    }
    if result?.success() {
        Ok(())
    } else {
        Err(std::io::Error::other("Audio player failed."))
    }
}

#[cfg(windows)]
fn play_one(sound: Sound) -> std::io::Result<()> {
    match sound {
        Sound::Silent => Ok(()),
        Sound::BuiltIn(index) => play_wave(&wave(index)),
        Sound::File(path) => crate::windows_ui::audio::play_bell(&path),
    }
}

#[cfg(windows)]
pub fn play_wave(wav: &[u8]) -> std::io::Result<()> {
    use std::{ffi::c_void, ptr};

    #[link(name = "winmm")]
    extern "system" {
        fn PlaySoundW(sound: *const c_void, module: *mut c_void, flags: u32) -> i32;
    }

    const SND_NODEFAULT: u32 = 0x0002;
    const SND_MEMORY: u32 = 0x0004;

    // Playback is synchronous, so the WAV data stays valid until it finishes.
    let played =
        unsafe { PlaySoundW(wav.as_ptr().cast(), ptr::null_mut(), SND_MEMORY | SND_NODEFAULT) };
    if played == 0 {
        return Err(std::io::Error::other("Windows could not play the WAV sound."));
    }
    Ok(())
}

pub fn wave(sound: usize) -> Vec<u8> {
    let sample: Option<&[u8]> = match sound {
        3 => Some(include_bytes!("../assets/school-bell.wav")),
        4 => Some(include_bytes!("../assets/doorbell.wav")),
        5 => Some(include_bytes!("../assets/church-bell.wav")),
        _ => None,
    };
    sample.map_or_else(|| synthesize_wave(sound, false), |bytes| bytes.to_vec())
}

#[cfg(any(target_os = "macos", windows))]
pub fn alarm_wave() -> Vec<u8> {
    synthesize_wave(0, true)
}

fn synthesize_wave(sound: usize, alarm: bool) -> Vec<u8> {
    let rate = 22_050_u32;
    let notes: &[(f32, f32)] = match sound {
        1 => &[(880.0, 0.0), (1318.5, 0.15)],
        2 => &[(659.3, 0.0), (659.3, 0.45)],
        _ => &[(523.25, 0.0), (783.99, 0.26)],
    };
    let count = if alarm { rate * 2 } else { rate * 3 / 2 };
    let bytes = count * 2;
    let mut out = Vec::with_capacity(bytes as usize + 44);
    out.extend(b"RIFF");
    out.extend((bytes + 36).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16_u32.to_le_bytes());
    out.extend([1, 0, 1, 0]);
    out.extend(rate.to_le_bytes());
    out.extend((rate * 2).to_le_bytes());
    out.extend([2, 0, 16, 0]);
    out.extend(b"data");
    out.extend(bytes.to_le_bytes());
    for sample in 0..count {
        let time = sample as f32 / rate as f32;
        if alarm {
            let pitch = if (sample / (rate / 2)) % 2 == 0 {
                940.0
            } else {
                1330.0
            };
            let phase = time * pitch * std::f32::consts::TAU;
            let edge = (sample % (rate / 2)).min(rate / 2 - sample % (rate / 2));
            let envelope = (edge as f32 / 120.0).min(1.0);
            out.extend(((phase.sin() * envelope * 11000.0) as i16).to_le_bytes());
            continue;
        }
        let value = notes
            .iter()
            .map(|&(pitch, start)| {
                let t = (time - start).max(0.0);
                let phase = t * pitch * std::f32::consts::TAU;
                (t * 180.0).min(1.0)
                    * (-5.0 * t).exp()
                    * (phase.sin() + 0.24 * (phase * 2.01).sin())
            })
            .sum::<f32>();
        out.extend(((value * 9000.0) as i16).to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weekday_bell_rings_once_and_wraps_to_next_week() {
        let bells = vec![Bell {
            name: "Monday bell".into(),
            minute: 540,
            days: 1,
            sound: Sound::BuiltIn(2),
            enabled: true,
            before: Slot::default(),
        }];
        let monday = Clock {
            date: 10,
            calendar_date: (2024, 2, 26),
            short_day: false,
            day: 0,
            minute: 539,
            second: 59,
        };
        assert_eq!(next_bell(&bells, monday, |_, _| false).map(|(_, day)| day), Some(0));
        let due = Clock {
            minute: 540,
            second: 0,
            ..monday
        };
        let mut ringer = Ringer::default();
        assert_eq!(ringer.due(&bells, due, true), vec![0]);
        assert!(ringer.due(&bells, due, true).is_empty());
        assert_eq!(next_bell(&bells, due, |_, _| false).map(|(_, day)| day), Some(7));
        let tuesday = Clock {
            date: 11,
            day: 1,
            ..due
        };
        assert!(ringer.due(&bells, tuesday, true).is_empty());
        assert!(Ringer::default().due(&bells, due, false).is_empty());
    }

    #[test]
    fn short_day_replaces_todays_schedule_only() {
        let mut bells = examples();
        bells[0].days = 1 << SHORT_DAY;
        let now = Clock {
            day: 0,
            date: 10,
            calendar_date: (2024, 2, 26),
            short_day: true,
            minute: 539,
            second: 59,
        };
        assert_eq!(next_bell(&bells, now, |_, _| false).map(|(bell, _)| bell.days), Some(1 << SHORT_DAY));
        let due = Clock { minute: 540, second: 0, ..now };
        assert_eq!(Ringer::default().due(&bells, due, true), vec![0]);
        let after = Clock { minute: 540, ..now };
        assert_eq!(next_bell(&bells, after, |_, _| false).map(|(_, offset)| offset), Some(1));
        let regular = Clock { short_day: false, ..due };
        assert!(Ringer::default().due(&bells, regular, true).is_empty());
    }

    #[test]
    fn reads_old_schedules_and_saves_music_settings() {
        let directory =
            std::env::temp_dir().join(format!("bell-schedule-test-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("schedule.txt");
        fs::write(&path, "active\n540\t31\t0\t1\tFirst bell\n").unwrap();
        let (armed, mut bells, _) = load(&path).unwrap();
        assert!(armed);
        assert_eq!(
            bells.iter().skip(1).map(|bell| (bell.minute, bell.days)).collect::<Vec<_>>(),
            vec![(660, 31), (810, 31)]
        );
        assert_eq!(load(&path).unwrap().1.len(), bells.len());
        assert!(bells[0].before.source == music::Source::Off);
        assert_eq!(bells[0].sound, Sound::BuiltIn(0));
        bells[0].days = 1 << SHORT_DAY;
        bells[0].sound = Sound::File("/Music for bells/School bell.mp3".into());
        bells[0].before = Slot {
            minutes: 5,
            source: music::Source::Folder("/Music for bells".into()),
        };
        let mut settings = Settings {
            short_day_date: Some(10),
            minimise_to_tray: false,
            apple_playlist: music::ApplePlaylist::new("1234ABCDEF567890", "Mix 🎵".into()),
            playlist: vec!["/Music for bells/Track 1.mp3".into()],
            playlist_shuffle: true,
            alarm_file: Some("/Music for bells/Alarm.wav".into()),
            message: "Attention.\nPlease wait for instructions.".into(),
            position: Some(("/Music for bells/Track 1.mp3".into(), 0, 31.5)),
            ..Settings::default()
        };
        settings.announcements[2] = Announcement {
            label: "Weather alert".into(),
            text: "Attention.\nPlease wait for instructions.".into(),
            male_voice: true,
        };
        save(&path, armed, &bells, &settings).unwrap();
        let (armed, saved, loaded_settings) = load(&path).unwrap();

        assert!(armed && saved[0].before == bells[0].before);
        assert_eq!(saved[0].days, bells[0].days);
        assert_eq!(loaded_settings.short_day_date, settings.short_day_date);
        assert!(!loaded_settings.minimise_to_tray);
        assert_eq!(saved[0].sound, bells[0].sound);
        assert_eq!(loaded_settings.playlist, settings.playlist);
        assert!(loaded_settings.playlist_shuffle);
        assert_eq!(loaded_settings.apple_playlist, settings.apple_playlist);
        assert_eq!(loaded_settings.alarm_file, settings.alarm_file);
        assert_eq!(loaded_settings.message, settings.message);
        assert_eq!(loaded_settings.announcements, settings.announcements);
        assert_eq!(loaded_settings.position, settings.position);

        fs::write(&path, "active-v5\n\n\n\n\n\n540\t31\t0\t1\t1:off\t1:off\tFirst bell\n").unwrap();
        let (armed, saved, settings) = load(&path).unwrap();
        assert!(armed);
        assert_eq!(saved[0].name, "First bell");
        assert!(settings.apple_playlist.is_none());
        assert!(!settings.playlist_shuffle);
        assert!(settings.minimise_to_tray);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn rejects_invalid_times() {
        assert_eq!(parse_time("00:00"), Some(0));
        assert_eq!(parse_time("9:05"), Some(545));
        assert_eq!(parse_time(""), None);
        assert_eq!(parse_time("+9:05"), None);
        assert_eq!(parse_time("09:5"), None);
        assert_eq!(parse_time("23:59"), Some(1439));
        assert_eq!(parse_time("24:00"), None);
        assert_eq!(parse_time("09:60"), None);
        assert_eq!(parse_time("9"), None);
    }
}
