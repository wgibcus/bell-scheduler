use crate::music;
use std::{
    collections::HashSet,
    fs,
    hash::{BuildHasher, RandomState},
    io,
    path::{Path, PathBuf},
};

pub struct History {
    file: PathBuf,
    date: Option<i32>,
    last: Option<PathBuf>,
    played: HashSet<PathBuf>,
}

impl History {
    pub fn load(schedule: &Path) -> Self {
        let file = schedule.with_file_name("playlist-history.txt");
        let saved = fs::read_to_string(&file).unwrap_or_default();
        let mut lines = saved.lines();
        let decode = |line| music::decode(line).map(|path| identity(Path::new(&path)));
        Self {
            file,
            date: lines.next().and_then(|line| line.parse().ok()),
            last: lines.next().and_then(decode),
            played: lines.filter_map(decode).collect(),
        }
    }

    pub fn begin_day(&mut self, date: i32) -> bool {
        if self.date == Some(date) {
            return false;
        }
        self.date = Some(date);
        self.played.clear();
        true
    }

    pub fn is_last(&self, track: &Path) -> bool {
        self.last.as_deref() == Some(track)
    }

    pub fn resume(
        &self,
        tracks: &[PathBuf],
        shuffle: bool,
        (path, _, seconds): music::PlaylistPosition,
    ) -> Option<(usize, PathBuf, f64)> {
        let key = identity(&path);
        if shuffle || (self.last.is_some() && !self.is_last(&key)) {
            return None;
        }
        let index = tracks.iter().position(|path| identity(path) == key)?;
        Some((index, key, seconds))
    }

    pub fn candidates(
        &self,
        tracks: &[PathBuf],
        shuffle: bool,
    ) -> impl Iterator<Item = (usize, PathBuf, bool)> {
        let mut seen = HashSet::new();
        let mut choices: Vec<_> = tracks
            .iter()
            .enumerate()
            .map(|(index, path)| (index, identity(path)))
            .filter(|(_, path)| seen.insert(path.clone()))
            .collect();
        let mut ordered_last = None;
        if shuffle {
            let random = RandomState::new();
            choices.sort_by_cached_key(|(_, path)| (self.is_last(path), random.hash_one(path)));
        } else if let Some(last) = choices.iter().position(|(_, path)| self.is_last(path)) {
            ordered_last = Some(choices[last].0);
            choices.rotate_left(last + 1);
        }
        let mut candidates: Vec<_> = choices
            .into_iter()
            .map(|(index, path)| {
                let starts_new_pass = if shuffle {
                    self.is_last(&path) || self.played.contains(&path)
                } else {
                    ordered_last.is_some_and(|last| index <= last)
                };
                (index, path, starts_new_pass)
            })
            .collect();
        if shuffle {
            candidates.sort_by_key(|(_, _, starts_new_pass)| *starts_new_pass);
        }
        candidates.into_iter()
    }

    pub fn record_candidate(&mut self, track: PathBuf, starts_new_pass: bool) -> io::Result<()> {
        if starts_new_pass {
            self.played.clear();
        }
        self.record(track)
    }

    pub fn record(&mut self, track: PathBuf) -> io::Result<()> {
        self.last = Some(track.clone());
        self.played.insert(track.clone());
        let encode = |path: &Path| music::encode(&path.to_string_lossy());
        let mut saved = format!("{}\n{}\n", self.date.unwrap_or_default(), encode(&track));
        for path in &self.played {
            saved.push_str(&encode(path));
            saved.push('\n');
        }
        if let Some(parent) = self.file.parent() {
            fs::create_dir_all(parent)?;
        }
        let temporary = self.file.with_extension("new");
        fs::write(&temporary, saved)?;
        fs::rename(temporary, &self.file)
    }
}

pub fn identity(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlist_restarts_at_the_top_after_each_pass_even_after_a_restart() {
        let suffix = crate::web_password::hex(&crate::web_password::random::<8>().unwrap());
        let folder = std::env::temp_dir().join(format!("bell-playlist-history-{suffix}"));
        let schedule = folder.join("schedule.txt");
        let tracks = ["first", "second", "third", "second"].map(PathBuf::from);
        let candidates = |history: &History, shuffle| {
            history
                .candidates(&tracks, shuffle)
                .map(|(index, _, starts_new_pass)| (index, starts_new_pass))
                .collect::<Vec<_>>()
        };
        let mut history = History::load(&schedule);
        history.begin_day(1);
        history.record(tracks[0].clone()).unwrap();
        assert_eq!(
            candidates(&history, false),
            [(1, false), (2, false), (0, true)]
        );
        history.record(tracks[1].clone()).unwrap();
        history.record(tracks[2].clone()).unwrap();

        let mut history = History::load(&schedule);
        assert!(!history.begin_day(1));
        assert_eq!(
            candidates(&history, false),
            [(0, true), (1, true), (2, true)]
        );
        assert_eq!(candidates(&history, true).last(), Some(&(2, true)));
        let (index, path, starts_new_pass) = history.candidates(&tracks, false).next().unwrap();
        assert_eq!(index, 0);
        history.record_candidate(path, starts_new_pass).unwrap();
        let mut history = History::load(&schedule);
        assert_eq!(
            candidates(&history, false),
            [(1, false), (2, false), (0, true)]
        );
        let single = &tracks[..1];
        assert_eq!(
            history
                .candidates(single, false)
                .next()
                .map(|(i, _, reset)| (i, reset)),
            Some((0, true))
        );
        assert!(history.candidates(&[], false).next().is_none());
        assert!(history.begin_day(2));
        assert_eq!(
            candidates(&history, false),
            [(1, false), (2, false), (0, true)]
        );
        fs::remove_dir_all(folder).unwrap();
    }
}
