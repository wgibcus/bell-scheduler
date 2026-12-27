use chrono::{NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Write},
    path::{Path, PathBuf},
};

use crate::{
    preferences::{Announcement, Preferences},
    schedule,
};

pub const TYPES: [&str; 5] = [
    "Fire",
    "Evacuation",
    "Lockdown",
    "Medical emergency",
    "Other",
];
pub const SPOKEN_LIMIT: usize = 1200;

pub fn default_message(settings: &Preferences, kind: usize) -> String {
    let announcement = settings
        .announcements
        .get(..crate::preferences::ANNOUNCEMENTS.len())
        .and_then(|fixed| fixed.get(kind));
    if let Some(announcement) = announcement {
        if crate::preferences::uses_default_emergency_message(kind, announcement) {
            return format!("This is a drill. {}. Follow staff directions.", announcement.label);
        }
    }
    let standard = announcement.map_or("Follow staff directions.", |entry| entry.message.as_str());
    format!("This is a drill. {standard}")
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Drill {
    pub kind: usize,
    pub at: NaiveDateTime,
    pub seconds: u64,
    pub message: String,
    #[serde(default)]
    pub spoken_message: Option<String>,
    pub started: bool,
}

impl Drill {
    pub fn parse(
        kind: usize,
        date: &str,
        time: &str,
        duration: &str,
        message: &str,
        now: NaiveDateTime,
    ) -> io::Result<Self> {
        let date = NaiveDate::parse_from_str(date.trim(), "%Y-%m-%d")
            .map_err(|_| io::Error::other("Enter a date as YYYY-MM-DD."))?;
        let minute = schedule::parse_time(time.trim())
            .ok_or_else(|| io::Error::other("Enter a time as HH:MM."))?;
        let at = date
            .and_hms_opt(u32::from(minute / 60), u32::from(minute % 60), 0)
            .unwrap();
        if at <= now {
            return Err(io::Error::other("Choose a drill time in the future."));
        }
        let seconds = duration
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|n| (1..=3600).contains(n))
            .ok_or_else(|| io::Error::other("Enter an alarm duration from 1 to 3600 seconds."))?;
        let message = message.trim();
        if kind >= TYPES.len() || message.chars().count() > 1000 {
            return Err(io::Error::other(
                "Choose a drill type and keep the extra message within 1000 characters.",
            ));
        }
        Ok(Self {
            kind,
            at,
            seconds,
            message: message.into(),
            spoken_message: None,
            started: false,
        })
    }

    pub fn label(&self) -> &str {
        TYPES.get(self.kind).copied().unwrap_or("Drill")
    }

    pub fn with_spoken_message(mut self, message: &str) -> io::Result<Self> {
        if message.chars().count() > SPOKEN_LIMIT {
            return Err(io::Error::other(
                "Keep the spoken message within 1200 characters.",
            ));
        }
        self.spoken_message = Some(message.trim().to_owned());
        Ok(self)
    }

    pub fn spoken_message(&self, settings: &Preferences) -> String {
        self.spoken_message
            .clone()
            .unwrap_or_else(|| default_message(settings, self.kind))
    }

    pub fn announcement(&self, settings: &Preferences) -> Announcement {
        let main = self.spoken_message(settings);
        Announcement {
            label: self.label().into(),
            message: [main.as_str(), self.message.trim()]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" "),
            voice: settings
                .announcements
                .get(..crate::preferences::ANNOUNCEMENTS.len())
                .and_then(|fixed| fixed.get(self.kind))
                .map_or(0, |announcement| announcement.voice),
        }
    }

    pub fn revision(&self) -> u64 {
        let mut hash = DefaultHasher::new();
        (
            self.kind,
            self.at,
            self.seconds,
            &self.message,
            &self.spoken_message,
            self.started,
        )
            .hash(&mut hash);
        hash.finish()
    }

    pub fn status(&self, now: NaiveDateTime) -> &str {
        if self.started {
            "Run"
        } else if now >= self.at + chrono::TimeDelta::minutes(1) {
            "Missed"
        } else {
            "Scheduled"
        }
    }
}

pub struct Store(PathBuf);

impl Store {
    pub fn new(schedule: &Path) -> Self {
        Self(schedule.with_file_name("drills.json"))
    }

    pub fn save(&self, drill: Drill, original: Option<(NaiveDateTime, u64)>) -> io::Result<()> {
        self.update(|drills| {
            let replace = original
                .map(|(time, revision)| {
                    drills
                        .iter()
                        .position(|item| {
                            item.at == time && !item.started && item.revision() == revision
                        })
                        .ok_or_else(|| {
                            io::Error::other(
                                "This drill changed or already ran. Reopen the drill schedule.",
                            )
                        })
                })
                .transpose()?;
            if drills.iter().enumerate().any(|(index, existing)| {
                if replace == Some(index) {
                    return false;
                }
                let new_end = drill.at + chrono::TimeDelta::seconds(drill.seconds as i64);
                let existing_end =
                    existing.at + chrono::TimeDelta::seconds(existing.seconds as i64);
                existing.at < new_end && drill.at < existing_end
            }) {
                return Err(io::Error::other(
                    "The alarm would overlap another scheduled drill.",
                ));
            }
            if let Some(index) = replace {
                drills[index] = drill;
            } else {
                drills.push(drill);
            }
            drills.sort_by_key(|drill| drill.at);
            Ok(((), true))
        })
    }

    pub fn remove(&self, at: NaiveDateTime) -> io::Result<()> {
        self.update(|drills| {
            let count = drills.len();
            drills.retain(|drill| drill.at != at || drill.started);
            Ok(((), drills.len() != count))
        })
    }

    pub(crate) fn replace(&self, replacement: Vec<Drill>) -> io::Result<()> {
        self.update(|drills| {
            *drills = replacement;
            Ok(((), true))
        })
    }

    pub fn list(&self) -> io::Result<Vec<Drill>> {
        match fs::read(&self.0) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(vec![]),
            Err(error) => Err(error),
        }
    }

    pub fn tick(
        &self,
        now: NaiveDateTime,
        allow_start: bool,
    ) -> io::Result<(Vec<Drill>, Option<Drill>)> {
        // Avoid creating any files on a fresh install with no drills.
        let current = self.list()?;
        if current
            .iter()
            .all(|drill| !expired(drill, now) && !(allow_start && due(drill, now)))
        {
            return Ok((current, None));
        }
        self.update(|drills| {
            let count = drills.len();
            drills.retain(|drill| !expired(drill, now));
            let next = if allow_start {
                drills
                    .iter_mut()
                    .find(|drill| due(drill, now))
                    .map(|drill| {
                        drill.started = true;
                        drill.clone()
                    })
            } else {
                None
            };
            let changed = drills.len() != count || next.is_some();
            Ok(((drills.clone(), next), changed))
        })
    }

    fn update<T>(
        &self,
        update: impl FnOnce(&mut Vec<Drill>) -> io::Result<(T, bool)>,
    ) -> io::Result<T> {
        let folder = self
            .0
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(folder)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.0.with_extension("lock"))?;
        lock.lock()?;
        let mut drills = self.list()?;
        let (result, changed) = update(&mut drills)?;
        if changed {
            let mut file = tempfile::NamedTempFile::new_in(folder)?;
            serde_json::to_writer_pretty(file.as_file_mut(), &drills).map_err(io::Error::other)?;
            file.flush()?;
            file.persist(&self.0)?;
        }
        Ok(result)
    }
}

fn due(drill: &Drill, now: NaiveDateTime) -> bool {
    !drill.started && now >= drill.at && now < drill.at + chrono::TimeDelta::minutes(1)
}

fn expired(drill: &Drill, now: NaiveDateTime) -> bool {
    use chrono::Datelike;
    drill.at.date().year()<now.date().year() || (drill.started && drill.at.date() < now.date())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drill_beyond_new_year_runs_once_and_disappears_the_next_day() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("schedule.txt");
        let desktop = Store::new(&path);
        let service = Store::new(&path);
        let now = "2026-12-19T11:00:00".parse().unwrap();
        let drill =
            Drill::parse(1, "2027-02-03", "23:59", "30", "Use the side gate.", now).unwrap();
        let start = drill.at;
        desktop.save(drill.clone(), None).unwrap();
        assert!(desktop.save(drill, None).is_err());
        assert!(service.tick(now, true).unwrap().1.is_none());
        assert!(desktop.tick(start, false).unwrap().1.is_none());
        let (list, run) = service.tick(start, true).unwrap();
        assert_eq!(run.unwrap().message, "Use the side gate.");
        assert_eq!(list[0].status(start), "Run");
        assert!(desktop.tick(start, true).unwrap().1.is_none());
        assert!(desktop
            .tick(start + chrono::TimeDelta::minutes(1), true)
            .unwrap()
            .0
            .is_empty());
    }

    #[test]
    fn edits_replace_pending_drills_and_preserve_both_custom_messages() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::new(&temp.path().join("schedule.txt"));
        let now = "2026-12-19T11:00:00".parse().unwrap();
        let original =
            Drill::parse(0, "2026-12-19", "11:05", "15", "Use the stairs.", now).unwrap();
        let key = (original.at, original.revision());
        store.save(original, None).unwrap();
        let settings = Preferences::default();
        assert!(store.list().unwrap()[0]
            .announcement(&settings)
            .message
            .starts_with("This is a drill. Fire."));
        let edited = Drill::parse(4, "2027-01-05", "10:00", "45", "Meet outside.", now)
            .unwrap()
            .with_spoken_message("Practice exercise.")
            .unwrap();
        store.save(edited.clone(), Some(key)).unwrap();
        assert!(store.save(edited.clone(), Some(key)).is_err());
        let list = store.list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].label(), "Other");
        assert_eq!(list[0].seconds, 45);
        let (_, started) = store.tick(edited.at, true).unwrap();
        assert_eq!(
            started.unwrap().announcement(&settings).message,
            "Practice exercise. Meet outside."
        );
        assert!(store
            .save(edited.clone(), Some((edited.at, edited.revision())))
            .is_err());
    }

    #[test]
    fn missed_drills_do_not_play_late() {
        let temp = tempfile::tempdir().unwrap();
        let now = "2026-12-19T11:00:00".parse().unwrap();
        let drill = Drill::parse(0, "2026-12-19", "11:01", "15", "", now).unwrap();
        let store = Store::new(&temp.path().join("schedule.txt"));
        store.save(drill, None).unwrap();
        let later = now + chrono::TimeDelta::minutes(2);
        let (list, run) = store.tick(later, true).unwrap();
        assert!(run.is_none());
        assert_eq!(list[0].status(later), "Missed");
        assert!(store.tick("2027-01-01T00:00:00".parse().unwrap(),true).unwrap().0.is_empty());
    }
}
