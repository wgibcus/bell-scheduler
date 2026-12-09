use crate::{music, schedule};
#[cfg(any(windows, target_os = "macos"))]
use std::io::{BufReader, Read, Seek};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

const APP_FOLDER: &str = "Bell Scheduler";
const CONFIG: &str = "Config";
const MUSIC: &str = "Music";
const BELLS: &str = "Bells";

#[cfg(any(target_os = "macos", all(windows, not(feature = "egui-desktop"))))]
pub fn music_folder(schedule: &Path) -> PathBuf {
    schedule.parent().unwrap().with_file_name(MUSIC)
}

#[cfg(any(target_os = "macos", all(windows, not(feature = "egui-desktop"))))]
pub fn bells_folder(schedule: &Path) -> PathBuf {
    schedule.parent().unwrap().with_file_name(BELLS)
}

pub fn schedule_path(prepare: bool) -> io::Result<PathBuf> {
    #[cfg(windows)]
    let root = program_data_folder()?.join(APP_FOLDER);
    #[cfg(not(windows))]
    let root = user_music_folder()?.join(APP_FOLDER);
    if prepare {
        if !root.try_exists()? {
            #[cfg(windows)]
            let music = user_music_folder()?.join(APP_FOLDER);
            #[cfg(windows)]
            if music.try_exists()? {
                migrate(&music, &root, true)?;
            }
            if let Some(previous) = previous_folder() {
                if !root.try_exists()? && previous.is_dir() {
                    migrate(&previous, &root, false)?;
                }
            }
        }
        prepare_folders(&root)?;
    }
    Ok(root.join(CONFIG).join("schedule.txt"))
}

pub fn prepare_folders(root: &Path) -> io::Result<()> {
    for folder in [CONFIG, MUSIC, BELLS] {
        fs::create_dir_all(root.join(folder))?;
    }
    Ok(())
}

#[cfg(windows)]
fn program_data_folder() -> io::Result<PathBuf> {
    known_folder(
        Guid(0x62ab5d82, 0xfdc1, 0x4dc3, [0xa9, 0xdd, 0x07, 0x0d, 0x1d, 0x49, 0x5d, 0x97]),
        "ProgramData",
    )
}

#[cfg(windows)]
fn user_music_folder() -> io::Result<PathBuf> {
    known_folder(
        Guid(0x4bd8d571, 0x6d19, 0x48d3, [0xbe, 0x97, 0x42, 0x22, 0x20, 0x08, 0x0e, 0x43]),
        "Music",
    )
}

#[cfg(windows)]
#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);

#[cfg(windows)]
fn known_folder(id: Guid, name: &str) -> io::Result<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, ptr, slice};

    #[link(name = "shell32")]
    extern "system" {
        fn SHGetKnownFolderPath(id: &Guid, flags: u32, token: isize, path: *mut *mut u16) -> i32;
    }
    #[link(name = "ole32")]
    extern "system" {
        fn CoTaskMemFree(path: *mut std::ffi::c_void);
    }

    const DONT_VERIFY: u32 = 0x4000;
    let mut path = ptr::null_mut();
    // Windows allocates the returned, null-terminated path with the COM allocator.
    unsafe {
        let status = SHGetKnownFolderPath(&id, DONT_VERIFY, 0, &mut path);
        let result = if status < 0 || path.is_null() {
            Err(io::Error::other(format!(
                "Could not find the {name} folder (Windows error {status:#x})."
            )))
        } else {
            let len = (0..).find(|&i| *path.add(i) == 0).unwrap();
            Ok(PathBuf::from(OsString::from_wide(slice::from_raw_parts(
                path, len,
            ))))
        };
        CoTaskMemFree(path.cast());
        result
    }
}

#[cfg(windows)]
pub fn program_files_folder() -> io::Result<PathBuf> {
    known_folder(
        Guid(0x905e63b6, 0xc1bf, 0x494e, [0xb2, 0x9c, 0x65, 0xb7, 0x32, 0xd3, 0xd2, 0x1a]),
        "Program Files",
    )
}

#[cfg(not(windows))]
fn user_music_folder() -> io::Result<PathBuf> {
    std::env::home_dir()
        .map(|home| home.join("Music"))
        .ok_or_else(|| io::Error::other("Could not find your Music folder."))
}

fn previous_folder() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::home_dir().map(|home| {
                    home.join(if cfg!(target_os = "macos") {
                        "Library/Application Support"
                    } else {
                        ".local/share"
                    })
                })
            })
    };
    base.map(|base| base.join(APP_FOLDER))
}

fn migrate(previous: &Path, root: &Path, from_music: bool) -> io::Result<()> {
    use std::time::{SystemTime, UNIX_EPOCH};

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let staging = root.with_extension(format!("migration-{}-{stamp}", std::process::id()));
    fs::create_dir_all(root.parent().unwrap())?;
    fs::create_dir(&staging)?;
    let result = stage_migration(previous, root, &staging, from_music).and_then(|sources| {
        // Publish a complete copy before removing any of the old files.
        fs::rename(&staging, root)?;
        Ok(sources)
    });
    let sources = match result {
        Ok(sources) => sources,
        Err(error) => {
            let _ = fs::remove_dir_all(&staging);
            if root.is_dir() {
                return Ok(());
            }
            return Err(error);
        }
    };
    // Keep a backup of the current Windows data after publishing the shared copy.
    if cfg!(windows) && from_music {
        return Ok(());
    }
    for source in sources {
        fs::remove_file(source)?;
    }
    for folder in [
        previous.join("Playlist uploads"),
        previous.join("Bell sounds"),
        previous.to_owned(),
    ] {
        // Leave any unrelated files in place.
        let _ = fs::remove_dir(folder);
    }
    Ok(())
}

fn stage_migration(
    previous: &Path,
    root: &Path,
    staging: &Path,
    from_music: bool,
) -> io::Result<Vec<PathBuf>> {
    let mut sources = Vec::new();
    let media = if from_music {
        [(MUSIC, MUSIC), (BELLS, BELLS)]
    } else {
        [("Playlist uploads", MUSIC), ("Bell sounds", BELLS)]
    };
    let old_config = if from_music { previous.join(CONFIG) } else { previous.to_owned() };
    let canonical = fs::canonicalize(previous)?;
    let relocate = |path: &mut PathBuf| {
        for (old, new) in media {
            if let Ok(relative) = path
                .strip_prefix(previous.join(old))
                .or_else(|_| path.strip_prefix(canonical.join(old)))
            {
                *path = root.join(new).join(relative);
                break;
            }
        }
    };
    for (old, new) in media {
        let folder = previous.join(old);
        let destination = staging.join(new);
        fs::create_dir(&destination)?;
        if folder.try_exists()? {
            for entry in fs::read_dir(&folder)? {
                let entry = entry?;
                if entry.file_type()?.is_file() {
                    fs::copy(entry.path(), destination.join(entry.file_name()))?;
                    sources.push(entry.path());
                }
            }
        }
    }

    let config = staging.join(CONFIG);
    fs::create_dir(&config)?;
    for file in [
        "browser.password",
        "browser.port",
        "browser.disabled",
        "playlist-history.txt",
        "shuffle-history.txt",
        "schedule.txt",
    ] {
        let source = old_config.join(file);
        if !source.try_exists()? {
            continue;
        }
        let target = config.join(file);
        fs::copy(&source, &target)?;
        match file {
            "playlist-history.txt" | "shuffle-history.txt" => {
                relocate_history(&target, relocate)?;
            }
            "schedule.txt" => {
                let (armed, mut bells, mut settings) = schedule::load(&target)?;
                for path in &mut settings.playlist {
                    relocate(path);
                }
                if let Some((path, _, _)) = &mut settings.position {
                    relocate(path);
                }
                if let Some(path) = &mut settings.alarm_file {
                    relocate(path);
                }
                for bell in &mut bells {
                    if let schedule::Sound::File(path) = &mut bell.sound {
                        relocate(path);
                    }
                    match &mut bell.before.source {
                        music::Source::File(path)
                        | music::Source::Folder(path)
                        | music::Source::OrderedFolder(path) => relocate(path),
                        _ => {}
                    }
                }
                schedule::save(&target, armed, &bells, &settings)?;
            }
            _ => {}
        }
        sources.push(source);
    }
    Ok(sources)
}

fn relocate_history(file: &Path, relocate: impl Fn(&mut PathBuf)) -> io::Result<()> {
    let saved = fs::read_to_string(file)?;
    let mut updated = String::new();
    let mut changed = false;
    for (index, line) in saved.lines().enumerate() {
        let path = (index > 0 && !line.is_empty())
            .then(|| music::decode(line))
            .flatten();
        if let Some(original) = path {
            let mut path = PathBuf::from(&original);
            relocate(&mut path);
            if path != Path::new(&original) {
                changed = true;
                updated.push_str(&music::encode(&path.to_string_lossy()));
            } else {
                updated.push_str(line);
            }
        } else {
            updated.push_str(line);
        }
        updated.push('\n');
    }
    if changed {
        let temporary = file.with_extension("new");
        fs::write(&temporary, updated)?;
        fs::rename(temporary, file)?;
    }
    Ok(())
}

#[cfg(all(windows, not(feature = "egui-desktop")))]
pub fn adopt_saved_audio(
    data: &Path,
    armed: bool,
    bells: &mut [schedule::Bell],
    settings: &mut music::Settings,
) -> io::Result<Option<String>> {
    let mut warning = None;
    let mut changed = false;
    let mut move_reference = |path: &mut PathBuf, folder: &Path| {
        let resolved = fs::canonicalize(&*path).unwrap_or_else(|_| path.clone());
        if resolved.parent() == Some(folder)
            || fs::canonicalize(folder).is_ok_and(|folder| resolved.parent() == Some(&folder))
        {
            return None;
        }
        match copy_audio_file(path, folder, |_| Ok(())) {
            Ok(copy) => {
                changed = true;
                *path = copy;
                Some(resolved)
            }
            Err(_) => {
                warning.get_or_insert_with(|| format!(
                    "Could not copy {} into Bell Scheduler. Check that the original is available.",
                    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy()
                ));
                None
            }
        }
    };
    let mut tracks = std::collections::HashMap::new();
    let music = music_folder(data);
    for path in &mut settings.playlist {
        if let Some(original) = move_reference(path, &music) {
            tracks.insert(original, path.clone());
        }
    }
    let relocate_track = |path: &mut PathBuf| {
        if let Some(copy) = tracks.get(&crate::playlist::identity(path)) {
            *path = copy.clone();
        }
    };
    if let Some((path, _, _)) = &mut settings.position {
        relocate_track(path);
    }
    let sounds = bells_folder(data);
    if let Some(path) = &mut settings.alarm_file {
        move_reference(path, &sounds);
    }
    for bell in bells.iter_mut() {
        if let schedule::Sound::File(path) = &mut bell.sound {
            move_reference(path, &sounds);
        }
    }
    if changed {
        let history = data.with_file_name("playlist-history.txt");
        if !tracks.is_empty() && history.try_exists()? {
            relocate_history(&history, relocate_track)?;
        }
        schedule::save(data, armed, bells, settings)?;
    }
    Ok(warning)
}

#[cfg(any(target_os = "macos", all(windows, not(feature = "egui-desktop"))))]
#[derive(Debug)]
pub enum AudioImportError {
    Storage(io::Error),
    Invalid(String),
}

#[cfg(any(target_os = "macos", all(windows, not(feature = "egui-desktop"))))]
impl From<io::Error> for AudioImportError {
    fn from(error: io::Error) -> Self {
        Self::Storage(error)
    }
}

#[cfg(any(target_os = "macos", all(windows, not(feature = "egui-desktop"))))]
pub fn store_audio(
    folder: &Path,
    name: &std::ffi::OsStr,
    mut audio: impl Read + Seek,
    validate: impl Fn(&Path) -> Result<(), String>,
) -> Result<PathBuf, AudioImportError> {
    // Keep the desktop picker and browser from sharing a copy before validation finishes.
    static IMPORT: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _import = IMPORT.lock().map_err(|_| io::Error::other("Audio storage is unavailable."))?;
    fs::create_dir_all(folder)?;
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_file()
            && path.extension().unwrap_or_default().eq_ignore_ascii_case(
                Path::new(name).extension().unwrap_or_default(),
            )
            && same_audio(&path, &mut audio)
        {
            validate(&path).map_err(AudioImportError::Invalid)?;
            return Ok(path);
        }
    }
    audio.rewind()?;
    for index in 1.. {
        let mut candidate = std::ffi::OsString::new();
        if index > 1 {
            candidate.push(format!("{index} - "));
        }
        candidate.push(name);
        let path = folder.join(candidate);
        match fs::File::create_new(&path) {
            Ok(mut file) => {
                let copied = io::copy(&mut audio, &mut file);
                drop(file);
                let result = copied
                    .map_err(AudioImportError::Storage)
                    .and_then(|_| validate(&path).map_err(AudioImportError::Invalid));
                if let Err(error) = result {
                    let _ = fs::remove_file(&path);
                    return Err(error);
                }
                return Ok(path);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    }
    unreachable!()
}

#[cfg(all(windows, not(feature = "egui-desktop")))]
pub fn copy_audio_file(
    source: &Path,
    folder: &Path,
    validate: impl Fn(&Path) -> Result<(), String>,
) -> Result<PathBuf, AudioImportError> {
    let name = source.file_name().ok_or_else(|| io::Error::other("Missing file name."))?;
    let audio = BufReader::new(fs::File::open(source)?);
    store_audio(folder, name, audio, validate)
}

#[cfg(any(target_os = "macos", all(windows, not(feature = "egui-desktop"))))]
pub fn same_audio(path: &Path, audio: &mut (impl Read + Seek)) -> bool {
    let Ok(mut existing) = fs::File::open(path).map(BufReader::new) else {
        return false;
    };
    let Ok(len) = audio.seek(io::SeekFrom::End(0)) else {
        return false;
    };
    if !existing
        .get_ref()
        .metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.len() == len)
        || audio.rewind().is_err()
    {
        return false;
    }
    let mut left = [0; 8192];
    let mut right = [0; 8192];
    let mut remaining = len;
    while remaining > 0 {
        let count = remaining.min(left.len() as u64) as usize;
        if audio.read_exact(&mut left[..count]).is_err()
            || existing.read_exact(&mut right[..count]).is_err()
            || left[..count] != right[..count]
        {
            return false;
        }
        remaining -= count as u64;
    }
    true
}

#[cfg(all(test, windows, not(feature = "egui-desktop")))]
mod tests {
    use super::*;

    #[test]
    fn copies_music_storage_into_program_data_and_relinks_audio() {
        let suffix = crate::web_password::hex(&crate::web_password::random::<8>().unwrap());
        let fixture = std::env::temp_dir().join(format!("bell-program-data-{suffix}"));
        let previous = fixture.join("Music").join(APP_FOLDER);
        let root = fixture.join("ProgramData").join(APP_FOLDER);
        prepare_folders(&previous).unwrap();
        let old_schedule = previous.join(CONFIG).join("schedule.txt");
        let track = previous.join(MUSIC).join("Song.wav");
        let chime = previous.join(BELLS).join("Chime.wav");
        fs::write(&track, b"music").unwrap();
        fs::write(&chime, b"chime").unwrap();
        fs::write(old_schedule.with_file_name("browser.port"), b"8215").unwrap();
        let identity = fs::canonicalize(&track).unwrap();
        crate::playlist::History::load(&old_schedule).record(identity.clone()).unwrap();
        let settings = music::Settings {
            playlist: vec![track.clone()],
            position: Some((identity, 0, 3.0)),
            alarm_file: Some(chime.clone()),
            ..Default::default()
        };
        let mut bells = schedule::examples();
        bells[0].sound = schedule::Sound::File(chime.clone());
        schedule::save(&old_schedule, true, &bells, &settings).unwrap();

        migrate(&previous, &root, true).unwrap();

        let data = root.join(CONFIG).join("schedule.txt");
        let (armed, bells, settings) = schedule::load(&data).unwrap();
        let new_track = music_folder(&data).join("Song.wav");
        let new_chime = bells_folder(&data).join("Chime.wav");
        assert!(armed);
        assert_eq!(settings.playlist, [new_track.clone()]);
        assert_eq!(settings.position, Some((new_track.clone(), 0, 3.0)));
        assert_eq!(settings.alarm_file, Some(new_chime.clone()));
        assert_eq!(bells[0].sound, schedule::Sound::File(new_chime.clone()));
        assert!(crate::playlist::History::load(&data).is_last(&fs::canonicalize(&new_track).unwrap()));
        assert_eq!(fs::read(data.with_file_name("browser.port")).unwrap(), b"8215");
        assert_eq!(fs::read(new_track).unwrap(), b"music");
        assert_eq!(fs::read(new_chime).unwrap(), b"chime");
        assert!(old_schedule.is_file() && track.is_file() && chime.is_file());
        fs::remove_dir_all(fixture).unwrap();
    }

    #[test]
    fn saved_tracks_bells_and_alarm_use_copies_after_originals_are_removed() {
        let suffix = crate::web_password::hex(&crate::web_password::random::<8>().unwrap());
        let fixture = std::env::temp_dir().join(format!("bell-adopt-audio-{suffix}"));
        let data = fixture.join(APP_FOLDER).join(CONFIG).join("schedule.txt");
        let track = fixture.join("Track.wav");
        let bell = fixture.join("Bell.wav");
        fs::create_dir_all(&fixture).unwrap();
        fs::write(&track, b"track").unwrap();
        fs::write(&bell, b"bell").unwrap();
        let mut settings = music::Settings {
            playlist: vec![track.clone()],
            position: Some((fs::canonicalize(&track).unwrap(), 0, 3.0)),
            alarm_file: Some(bell.clone()),
            ..Default::default()
        };
        let mut bells = schedule::examples();
        bells[0].sound = schedule::Sound::File(bell.clone());
        schedule::save(&data, true, &bells, &settings).unwrap();
        let mut history = crate::playlist::History::load(&data);
        history.record(fs::canonicalize(&track).unwrap()).unwrap();
        assert_eq!(adopt_saved_audio(&data, true, &mut bells, &mut settings).unwrap(), None);

        fs::remove_file(track).unwrap();
        fs::remove_file(bell).unwrap();
        let (armed, bells, settings) = schedule::load(&data).unwrap();
        let track = music_folder(&data).join("Track.wav");
        let bell = bells_folder(&data).join("Bell.wav");
        assert!(armed);
        assert_eq!(settings.playlist, [track.clone()]);
        assert_eq!(settings.position, Some((track.clone(), 0, 3.0)));
        assert!(crate::playlist::History::load(&data).is_last(&fs::canonicalize(&track).unwrap()));
        assert_eq!(settings.alarm_file.as_ref(), Some(&bell));
        assert_eq!(bells[0].sound, schedule::Sound::File(bell.clone()));
        assert_eq!(fs::read(track).unwrap(), b"track");
        assert_eq!(fs::read(bell).unwrap(), b"bell");
        fs::remove_dir_all(fixture).unwrap();
    }

    #[test]
    fn audio_validation_reads_the_copy_and_rejects_invalid_imports() {
        let suffix = crate::web_password::hex(&crate::web_password::random::<8>().unwrap());
        let folder = std::env::temp_dir().join(format!("bell-store-audio-{suffix}"));
        let name = std::ffi::OsStr::new("Track.wav");
        let store = |audio| {
            store_audio(&folder, name, io::Cursor::new(audio), |path| {
                assert_eq!(path.parent(), Some(folder.as_path()));
                if fs::read(path).unwrap().starts_with(b"track") {
                    Ok(())
                } else {
                    Err("Invalid audio".into())
                }
            })
        };
        assert!(matches!(store(b"invalid"), Err(AudioImportError::Invalid(_))));
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        let first = store(b"track 1").unwrap();
        let second = store(b"track 2").unwrap();
        assert_eq!(store(b"track 1").unwrap(), first);
        assert_ne!(first, second);
        assert_eq!(fs::read(first).unwrap(), b"track 1");
        assert_eq!(fs::read(second).unwrap(), b"track 2");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn moves_legacy_storage_and_relinks_audio() {
        let fixture =
            std::env::temp_dir().join(format!("bell-storage-test-{}", std::process::id()));
        let previous = fixture.join("AppData").join(APP_FOLDER);
        let root = fixture.join("Music").join(APP_FOLDER);
        let track = previous.join("Playlist uploads").join("Song.wav");
        let chime = previous.join("Bell sounds").join("Chime.wav");
        for (path, bytes) in [(&track, b"music"), (&chime, b"chime")] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }
        let external_track = fixture.join("External.wav");
        let settings = music::Settings {
            playlist: vec![track.clone(), external_track.clone()],
            position: Some((fs::canonicalize(&track).unwrap(), 0, 3.0)),
            ..Default::default()
        };
        let mut bells = schedule::examples();
        bells[0].sound = schedule::Sound::File(chime);
        schedule::save(&previous.join("schedule.txt"), true, &bells, &settings).unwrap();
        fs::write(previous.join("browser.disabled"), b"").unwrap();

        migrate(&previous, &root, false).unwrap();

        let data = root.join(CONFIG).join("schedule.txt");
        let (armed, bells, settings) = schedule::load(&data).unwrap();
        let track = music_folder(&data).join("Song.wav");
        let bell = bells_folder(&data).join("Chime.wav");
        assert!(armed);
        assert_eq!(settings.playlist, [track.clone(), external_track]);
        assert_eq!(settings.position, Some((track.clone(), 0, 3.0)));
        assert_eq!(bells[0].sound, schedule::Sound::File(bell.clone()));
        assert_eq!(fs::read(track).unwrap(), b"music");
        assert_eq!(fs::read(bell).unwrap(), b"chime");
        assert!(root.join(CONFIG).join("browser.disabled").is_file());
        assert!(!previous.exists());
        fs::remove_dir_all(fixture).unwrap();
    }
}
