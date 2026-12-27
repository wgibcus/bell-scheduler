use chrono::NaiveDate;
use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io,
    path::{Path, PathBuf},
};

#[derive(Default, Deserialize, Serialize)]
struct Progress {
    date: Option<NaiveDate>,
    last: Option<PathBuf>,
    played: HashSet<PathBuf>,
}

pub fn next(
    settings: &Path,
    tracks: &[PathBuf],
    shuffle: bool,
    date: NaiveDate,
) -> io::Result<Option<PathBuf>> {
    if tracks.is_empty() {
        return Ok(None);
    }
    let file = settings.with_file_name("playlist-progress.json");
    let folder = file.parent().expect("settings path has a parent");
    fs::create_dir_all(folder)?;
    let lock = OpenOptions::new().read(true).write(true).create(true).truncate(false)
        .open(file.with_extension("lock"))?;
    lock.lock()?;
    let mut progress: Progress = match fs::read(&file) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Progress::default(),
        Err(error) => return Err(error),
    };
    if progress.date != Some(date) {
        progress.date = Some(date);
        progress.played.clear();
    }
    let track = if shuffle {
        let mut candidates: Vec<_> = tracks.iter().filter(|path| !progress.played.contains(*path)).collect();
        if candidates.is_empty() {
            progress.played.clear();
            candidates.extend(tracks);
        }
        if candidates.len() > 1 {
            candidates.retain(|path| Some(*path) != progress.last.as_ref());
        }
        (*candidates.choose(&mut rand::thread_rng()).expect("playlist has candidates")).clone()
    } else {
        let index = tracks.iter().position(|track| Some(track) == progress.last.as_ref())
            .map_or(0, |last| (last + 1) % tracks.len());
        tracks[index].clone()
    };
    progress.played.insert(track.clone());
    progress.last = Some(track.clone());
    let mut output = tempfile::NamedTempFile::new_in(folder)?;
    serde_json::to_writer(output.as_file_mut(), &progress).map_err(io::Error::other)?;
    output.persist(file)?;
    Ok(Some(track))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_survives_separate_playback_sessions_and_exhausts_shuffle_before_repeating() {
        let folder = tempfile::tempdir().unwrap();
        let settings = folder.path().join("settings.json");
        let tracks = ["first.wav", "second.wav", "third.wav"].map(PathBuf::from);
        let day = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        let pick = |shuffle, day| next(&settings, &tracks, shuffle, day).unwrap().unwrap();
        let pass = [pick(true, day), pick(true, day), pick(true, day)];
        assert_eq!(pass.iter().collect::<HashSet<_>>().len(), tracks.len());
        let repeated = pick(true, day);
        assert_ne!(repeated, pass[2]);
        let index = tracks.iter().position(|track| *track == repeated).unwrap();
        assert_eq!(pick(false, day.succ_opt().unwrap()), tracks[(index + 1) % tracks.len()]);
    }
}
