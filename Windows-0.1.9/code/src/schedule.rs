use chrono::{Datelike, Days, Duration, NaiveDate, NaiveDateTime};
use std::{
    collections::HashSet,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

pub const DAYS: [&str; 8] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun", "Short Day"];
pub const SHORT: usize = 7;
pub const WEEKDAYS: u8 = 31;
const DEFAULT_BELLS: [(&str, u16, u8); 7] = [
    ("Start", 540, DEFAULT_SOUND),
    ("Recess", 660, DEFAULT_SOUND),
    ("Recess return", 690, DEFAULT_SOUND),
    ("Lunch", 810, DEFAULT_SOUND),
    ("Lunch return", 870, DEFAULT_SOUND),
    ("End of day", 930, DEFAULT_SOUND),
    ("Clear yard", 945, DEFAULT_SOUND),
];
const LEGACY_RETURN_BELLS: [(&str, u16, u8); 2] =
    [("Mid-morning return", 660, DEFAULT_SOUND), ("Lunch return", 810, DEFAULT_SOUND)];
/// Saved schedules store a sound's position here: only ever add to the end.
pub const SOUNDS: [&str; 7] = [
    "Warm chime",
    "Bright bell",
    "Double tone",
    "School bell",
    "Doorbell",
    "Church bell",
    "Australian school bell",
];
pub const DEFAULT_SOUND: u8 = 6;

#[derive(Clone, PartialEq)]
pub enum Sound {
    BuiltIn(u8),
    Silent,
    File(PathBuf),
}

impl Sound {
    pub fn title(&self) -> &str {
        match self {
            Self::BuiltIn(n) => SOUNDS[*n as usize],
            Self::Silent => "No sound",
            Self::File(path) => path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Custom audio file"),
        }
    }

    pub(crate) fn decode(raw: &str) -> Option<Self> {
        if raw == "none" {
            return Some(Self::Silent);
        }
        if let Some(hex) = raw.strip_prefix("file:") {
            if hex.is_empty() || !hex.is_ascii() || hex.len() % 2 != 0 {
                return None;
            }
            let bytes = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
                .collect::<Option<Vec<_>>>()?;
            return Some(Self::File(String::from_utf8(bytes).ok()?.into()));
        }
        raw.parse::<u8>()
            .ok()
            .filter(|&n| usize::from(n) < SOUNDS.len())
            .map(Self::BuiltIn)
    }

    pub(crate) fn encode(&self) -> String {
        match self {
            Self::Silent => "none".into(),
            Self::BuiltIn(n) => n.to_string(),
            Self::File(path) => format!(
                "file:{}",
                path.to_string_lossy()
                    .bytes()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            ),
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
    pub music_fields: String,
}

#[derive(Clone, PartialEq, Eq)]
pub enum MusicSource {
    Off,
    Playlist,
    File(PathBuf),
}

impl MusicSource {
    pub fn label(&self) -> &str {
        match self {
            Self::Off => "Off",
            Self::Playlist => "Playlist",
            Self::File(_) => "Specific file",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct BeforeMusic {
    pub minutes: u16,
    pub source: MusicSource,
}

pub fn music_minutes(raw: &str) -> Option<u16> {
    raw.trim().parse().ok().filter(|m| (1..=120).contains(m))
}

impl Bell {
    pub fn before_music(&self) -> BeforeMusic {
        let (minutes, source) = self.music_fields.split('\t').next()
            .and_then(|slot| slot.split_once(':')).unwrap_or(("1", "off"));
        BeforeMusic {
            minutes: music_minutes(minutes).unwrap_or(1),
            source: match source {
                "playlist" => MusicSource::Playlist,
                _ => match Sound::decode(source) {
                    Some(Sound::File(path)) => MusicSource::File(path),
                    _ => MusicSource::Off,
                },
            },
        }
    }

    pub fn set_before_music(&mut self, settings: &BeforeMusic) {
        let source = match &settings.source {
            MusicSource::Off => "off".into(),
            MusicSource::Playlist => "playlist".into(),
            MusicSource::File(path) => Sound::File(path.clone()).encode(),
        };
        let after = self.music_fields.split_once('\t').map_or("1:off", |(_, after)| after);
        self.music_fields = format!("{}:{source}\t{after}", settings.minutes);
    }

    pub fn example((name, minute, sound): (&str, u16, u8)) -> Self {
        Self {
            name: name.into(),
            minute,
            days: WEEKDAYS,
            sound: Sound::BuiltIn(sound),
            enabled: true,
            music_fields: "1:off\t1:off".into(),
        }
    }

    fn parse(line: &str, version: u8) -> Option<Self> {
        let mut parts = line.splitn(if version == 1 { 5 } else { 7 }, '\t');
        let minute = parts.next()?.parse().ok().filter(|m| *m < 1440)?;
        let days = parts.next()?.parse().ok().filter(|d| *d > 0)?;
        let sound = Sound::decode(parts.next()?)?;
        let enabled = match parts.next()? {
            "1" => true,
            "0" => false,
            _ => return None,
        };
        let music_fields = if version == 1 {
            "1:off\t1:off".into()
        } else {
            format!("{}\t{}", parts.next()?, parts.next()?)
        };
        Some(Self {
            name: parts.next()?.into(),
            minute,
            days,
            sound,
            enabled,
            music_fields,
        })
    }
}

pub fn time_text(minute: u16) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

pub fn parse_time(input: &str) -> Option<u16> {
    let (h, m) = input.trim().split_once(':')?;
    if h.is_empty()
        || h.len() > 2
        || m.len() != 2
        || !h.bytes().chain(m.bytes()).all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let (h, m) = (h.parse::<u16>().ok()?, m.parse::<u16>().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

pub fn repeat_text(mask: u8) -> String {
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

#[derive(Clone)]
pub struct Schedule {
    pub active: bool,
    pub bells: Vec<Bell>,
    pub short_date: Option<NaiveDate>,
    headers: Vec<String>,
    terms: Vec<(NaiveDate, NaiveDate)>,
    free_days: HashSet<NaiveDate>,
}

impl Schedule {
    pub fn music_window(&self, now: NaiveDateTime) -> Option<(NaiveDateTime, MusicSource)> {
        if !self.active {
            return None;
        }
        let today = now.date();
        for day in std::iter::once(today).chain(today.succ_opt()) {
            let Some(index) = self.day(day, today) else { continue };
            for bell in self.bells.iter().filter(|bell| bell.enabled && bell.days & (1 << index) != 0) {
                let until = day.and_hms_opt(u32::from(bell.minute / 60), u32::from(bell.minute % 60), 0)?;
                let music = bell.before_music();
                if music.source != MusicSource::Off
                    && now < until
                    && now >= until - Duration::minutes(i64::from(music.minutes))
                {
                    return Some((until, music.source));
                }
            }
        }
        None
    }

    pub(crate) fn set_all_sounds(&mut self, sound: &Sound) {
        for bell in &mut self.bells {
            bell.sound = sound.clone();
        }
    }

    pub fn initial() -> Self {
        let headers = [
            "", "", "", "", "", "", "0", "0\t\t", "0\t\t", "0\t\t", "0\t\t", "1", "\t", "\t", "\t",
            "\t", "", "",
        ]
        .map(String::from)
        .to_vec();
        Self {
            active: true,
            bells: DEFAULT_BELLS.map(Bell::example).into(),
            short_date: None,
            headers,
            terms: vec![],
            free_days: HashSet::new(),
        }
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        let source = fs::read_to_string(path)?;
        Self::parse(&source)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Invalid bell schedule"))
    }

    pub fn parse(source: &str) -> Option<Self> {
        let mut lines = source.lines().peekable();
        let (state, version) = lines
            .next()?
            .split_once("-v")
            .unwrap_or_else(|| (source.lines().next().unwrap_or(""), "1"));
        let version: u8 = version.parse().ok().filter(|v| (1..=11).contains(v))?;
        let mut schedule = Self::initial();
        schedule.active = match state {
            "active" => true,
            "paused" => false,
            _ => return None,
        };
        let mut headers = vec![];
        for (index, required) in [(0, 2), (1, 2), (2, 2), (3, 3), (4, 4)] {
            if version >= required {
                headers.push((index, lines.next()?));
            }
        }
        if version >= 6 || (version == 5 && lines.peek().is_some_and(|l| !l.contains('\t'))) {
            headers.push((5, lines.next()?));
        }
        for (index, required) in (6..18).zip([7, 8, 8, 8, 8, 9, 10, 10, 10, 10, 10, 11]) {
            if version >= required {
                headers.push((index, lines.next()?));
            }
        }
        for (index, line) in headers {
            schedule.headers[index] = line.to_owned();
        }
        if version >= 4 && !schedule.headers[4].is_empty() {
            let key: i32 = schedule.headers[4].parse().ok()?;
            schedule.short_date =
                NaiveDate::from_yo_opt(key.div_euclid(400) + 1900, key.rem_euclid(400) as u32 + 1);
        }
        for line in &schedule.headers[12..16] {
            let (start, end) = line.split_once('\t')?;
            if start.is_empty() && end.is_empty() {
                continue;
            }
            let (start, end) = (date(start)?, date(end)?);
            if end < start {
                return None;
            }
            schedule.terms.push((start, end));
        }
        schedule.terms.sort_unstable();
        if schedule.terms.windows(2).any(|pair| pair[0].1 >= pair[1].0) {
            return None;
        }
        schedule.free_days = schedule.headers[16]
            .split_whitespace()
            .map(date)
            .collect::<Option<_>>()?;
        schedule.bells = lines
            .map(|line| Bell::parse(line, version))
            .collect::<Option<_>>()?;
        if version < 6 {
            for example in LEGACY_RETURN_BELLS {
                if !schedule
                    .bells
                    .iter()
                    .any(|b| b.minute == example.1 && b.days & WEEKDAYS != 0)
                {
                    schedule.bells.push(Bell::example(example));
                }
            }
        }
        schedule.sort();
        Some(schedule)
    }

    pub fn text(&mut self) -> String {
        use std::fmt::Write as _;
        self.headers[4] = self
            .short_date
            .map(|d| ((d.year() - 1900) * 400 + d.ordinal0() as i32).to_string())
            .unwrap_or_default();
        let mut text = format!(
            "{}-v11\n{}\n",
            if self.active { "active" } else { "paused" },
            self.headers.join("\n")
        );
        for bell in &self.bells {
            let _ = writeln!(
                text,
                "{}\t{}\t{}\t{}\t{}\t{}",
                bell.minute,
                bell.days,
                bell.sound.encode(),
                u8::from(bell.enabled),
                bell.music_fields,
                bell.name.replace(['\r', '\n'], " ")
            );
        }
        text
    }

    pub fn save(&mut self, path: &Path) -> io::Result<()> {
        let text = self.text();
        let folder = path.parent().expect("schedule file has a parent");
        fs::create_dir_all(folder)?;
        let mut temp = tempfile::NamedTempFile::new_in(folder)?;
        temp.write_all(text.as_bytes())?;
        temp.as_file().sync_all()?;
        temp.persist(path)?;
        Ok(())
    }

    pub fn calendar_text(&self) -> ([(String, String); 4], String) {
        (
            std::array::from_fn(|i| {
                let (a, b) = self.headers[12 + i].split_once('\t').unwrap_or_default();
                (a.into(), b.into())
            }),
            self.headers[16].clone(),
        )
    }

    pub fn set_calendar(
        &mut self,
        rows: &[(String, String); 4],
        free: &str,
    ) -> Result<(), &'static str> {
        let mut terms = Vec::new();
        for (a, b) in rows {
            if a.trim().is_empty() && b.trim().is_empty() {
                continue;
            }
            let start = date(a.trim()).ok_or("Enter a start date as YYYY-MM-DD.")?;
            let end = date(b.trim()).ok_or("Enter an end date as YYYY-MM-DD.")?;
            if start > end {
                return Err("A term must end on or after its start date.");
            }
            terms.push((start, end));
        }
        terms.sort_unstable();
        if terms.windows(2).any(|rows| rows[0].1 >= rows[1].0) {
            return Err("Term dates overlap.");
        }
        let free_days = free
            .split_whitespace()
            .map(date)
            .collect::<Option<HashSet<_>>>()
            .ok_or("Enter student-free dates as YYYY-MM-DD, separated by spaces.")?;
        for (i, (a, b)) in rows.iter().enumerate() {
            self.headers[12 + i] = format!("{}\t{}", a.trim(), b.trim());
        }
        self.headers[16] = free.split_whitespace().collect::<Vec<_>>().join(" ");
        self.terms = terms;
        self.free_days = free_days;
        Ok(())
    }

    pub fn sort(&mut self) {
        self.bells.sort_by_key(|b| b.minute);
    }

    fn day(&self, day: NaiveDate, today: NaiveDate) -> Option<usize> {
        if self.free_days.contains(&day) {
            return None;
        }
        let is_term_end = if self.terms.is_empty() {
            false
        } else {
            self.terms
                .iter()
                .find(|(start, end)| *start <= day && day <= *end)?
                .1
                == day
        };
        if (day == today && self.short_date == Some(today)) || is_term_end {
            Some(SHORT)
        } else {
            Some(day.weekday().num_days_from_monday() as usize)
        }
    }

    pub fn next(&self, today: NaiveDate, minute: u16) -> Option<(&Bell, NaiveDate)> {
        if !self.bells.iter().any(|bell| bell.enabled) {
            return None;
        }
        let ranges = if self.terms.is_empty() {
            vec![(
                today,
                today.checked_add_days(Days::new(7 * (1 + self.free_days.len() as u64)))?,
            )]
        } else {
            self.terms.clone()
        };
        for (start, end) in ranges {
            let mut day = start.max(today);
            while day <= end {
                if let Some(index) = self.day(day, today) {
                    if let Some(bell) = self.bells.iter().find(|b| {
                        b.enabled
                            && b.days & (1 << index) != 0
                            && (day != today || b.minute > minute)
                    }) {
                        return Some((bell, day));
                    }
                }
                day = day.succ_opt()?;
            }
        }
        None
    }
}

fn date(raw: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(raw, "%Y-%m-%d").ok()
}

#[derive(Default)]
pub struct Ringer {
    date: Option<NaiveDate>,
    visited: HashSet<u16>,
}

impl Ringer {
    pub fn due(&mut self, schedule: &Schedule, date: NaiveDate, minute: u16) -> Vec<(String,Sound)> {
        if self.date != Some(date) {
            self.date = Some(date);
            self.visited.clear();
        }
        if !self.visited.insert(minute) || !schedule.active {
            return vec![];
        }
        let Some(day) = schedule.day(date, date) else {
            return vec![];
        };
        schedule
            .bells
            .iter()
            .filter(|b| b.enabled && b.minute == minute && b.days & (1 << day) != 0)
            .map(|b| (crate::qsys::bell(&b.name,b.minute),b.sound.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn music_window_crosses_midnight_and_ends_at_the_bell() {
        let monday = date("2026-12-21").unwrap();
        let tuesday = monday.succ_opt().unwrap();
        let mut schedule = Schedule::initial();
        let bell = &mut schedule.bells[0];
        bell.minute = 5;
        bell.days = 1 << 1;
        bell.set_before_music(&BeforeMusic { minutes: 10, source: MusicSource::Playlist });
        let schedule_text = schedule.text();
        let mut restored = Schedule::parse(&schedule_text).unwrap();
        let deadline = tuesday.and_hms_opt(0, 5, 0).unwrap();
        assert!(restored.music_window(monday.and_hms_opt(23, 54, 59).unwrap()).is_none());
        assert!(matches!(
            restored.music_window(monday.and_hms_opt(23, 55, 0).unwrap()),
            Some((end, MusicSource::Playlist)) if end == deadline
        ));
        assert!(restored.music_window(deadline).is_none());
        restored.active = false;
        assert!(restored.music_window(deadline - Duration::minutes(1)).is_none());
    }

    #[test]
    fn new_schedule_has_seven_enabled_weekday_bells() {
        let schedule = Schedule::initial();
        let times_and_names: Vec<_> = schedule
            .bells
            .iter()
            .map(|bell| (bell.minute, bell.name.as_str()))
            .collect();
        assert_eq!(
            times_and_names,
            [
                (9 * 60, "Start"),
                (11 * 60, "Recess"),
                (11 * 60 + 30, "Recess return"),
                (13 * 60 + 30, "Lunch"),
                (14 * 60 + 30, "Lunch return"),
                (15 * 60 + 30, "End of day"),
                (15 * 60 + 45, "Clear yard"),
            ]
        );
        assert!(schedule.bells.iter().all(|bell| bell.enabled && bell.days == WEEKDAYS));
    }

    #[test]
    fn short_day_replaces_weekday_and_visited_minutes_never_replay() {
        let monday = date("2026-12-21").unwrap();
        let tuesday = monday.succ_opt().unwrap();
        let mut schedule = Schedule::initial();
        let mut special = Bell::example(("Short day", 540, 2));
        special.days = 1 << SHORT;
        schedule.bells.push(special);
        schedule.short_date = Some(monday);
        let mut ringer = Ringer::default();
        assert!(matches!(
            ringer.due(&schedule, monday, 540).as_slice(),
            [(_,Sound::BuiltIn(2))]
        ));
        assert!(ringer.due(&schedule, monday, 540).is_empty());
        assert_eq!(schedule.next(monday, 540).unwrap().1, tuesday);
        assert!(matches!(
            ringer.due(&schedule, tuesday, 540).as_slice(),
            [(_,Sound::BuiltIn(DEFAULT_SOUND))]
        ));
    }

    #[test]
    fn term_dates_keep_final_day_short_and_reject_overlaps() {
        let mut schedule = Schedule::initial();
        let mut rows = std::array::from_fn(|_| (String::new(), String::new()));
        rows[0] = ("2026-12-14".into(), "2026-12-18".into());
        schedule.set_calendar(&rows, "2026-12-15").unwrap();
        let day = |input: &str| date(input).unwrap();
        assert_eq!(schedule.day(day("2026-12-14"), day("2026-12-14")), Some(0));
        assert_eq!(schedule.day(day("2026-12-15"), day("2026-12-14")), None);
        assert_eq!(
            schedule.day(day("2026-12-18"), day("2026-12-14")),
            Some(SHORT)
        );
        assert_eq!(schedule.day(day("2026-12-19"), day("2026-12-14")), None);
        rows[1] = ("2026-12-18".into(), "2026-12-19".into());
        assert!(schedule.set_calendar(&rows, "").is_err());
        assert_eq!(schedule.day(day("2026-12-15"), day("2026-12-14")), None);
    }

    #[test]
    fn upcoming_search_applies_manual_short_day_only_to_today() {
        let monday = date("2026-12-21").unwrap();
        let tuesday = monday.succ_opt().unwrap();
        let mut schedule = Schedule::initial();
        let mut short_bell = Bell::example(("Early finish", 480, 0));
        short_bell.days = 1 << SHORT;
        schedule.bells.push(short_bell);
        schedule.sort();
        schedule.short_date = Some(tuesday);

        let (bell, day) = schedule.next(monday, 945).unwrap();
        assert_eq!((bell.minute, day), (540, tuesday));
        let (bell, day) = schedule.next(tuesday, 0).unwrap();
        assert_eq!((bell.minute, day), (480, tuesday));
    }

    #[test]
    fn pausing_through_a_minute_does_not_ring_that_minute_on_resume() {
        let monday = date("2026-12-21").unwrap();
        let mut schedule = Schedule::initial();
        let mut ringer = Ringer::default();
        schedule.active = false;
        assert!(ringer.due(&schedule, monday, 540).is_empty());
        schedule.active = true;
        assert!(ringer.due(&schedule, monday, 540).is_empty());
        assert_eq!(ringer.due(&schedule, monday, 660).len(), 1);
    }

    #[test]
    fn saved_schedule_round_trips_and_preserves_inactive_bells() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("schedule.txt");
        let mut schedule =
            Schedule::parse("paused\n540\t31\tfile:746573742e776176\t0\tMorning\n").unwrap();
        assert_eq!(schedule.bells.len(), 3);
        schedule.short_date = date("2026-12-21");
        schedule.save(&path).unwrap();
        let restored = Schedule::load(&path).unwrap();
        assert!(!restored.active);
        assert!(!restored.bells[0].enabled);
        assert_eq!(restored.bells[0].sound.title(), "test.wav");
        assert_eq!(restored.short_date, schedule.short_date);
        assert_eq!(restored.bells.len(), 3);
    }
}
