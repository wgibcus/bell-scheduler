use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

pub struct Library {
    pub music: PathBuf,
    pub bells: PathBuf,
}

impl Library {
    pub fn for_schedule(schedule: &Path) -> Self {
        let config = schedule.parent().unwrap_or_else(|| Path::new("."));
        let root = if config.file_name() == Some(OsStr::new("Config")) {
            config.parent().unwrap_or(config)
        } else {
            config
        };
        Self {
            music: root.join("Music"),
            bells: root.join("Bells"),
        }
    }
}

pub fn is_managed(folder: &Path, path: &Path) -> bool {
    if !fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file()) {
        return false;
    }
    matches!(
        (folder.canonicalize(), path.parent().and_then(|dir| dir.canonicalize().ok())),
        (Ok(library), Some(parent)) if library == parent
    )
}

pub fn copy_file(folder: &Path, source: &Path) -> io::Result<PathBuf> {
    if is_managed(folder, source) {
        return Ok(source.to_owned());
    }
    let name = source
        .file_name()
        .ok_or_else(|| io::Error::other("The audio file has no filename."))?;
    if !fs::metadata(source)?.is_file() {
        return Err(io::Error::other("Choose an audio file."));
    }
    store(folder, name, File::open(source)?)
}

pub fn store_new(folder: &Path, name: &OsStr, input: impl Read) -> io::Result<PathBuf> {
    let destination = folder.join(name);
    let (staged, _) = stage_file(folder, name, input)?;
    staged.as_file().sync_all()?;
    staged.persist_noclobber(&destination).map_err(|error| {
        if error.error.kind() == io::ErrorKind::AlreadyExists {
            io::Error::new(
                io::ErrorKind::AlreadyExists,
                "A file with this name already exists in the Music folder.",
            )
        } else {
            error.error
        }
    })?;
    Ok(destination)
}

fn stage_file(
    folder: &Path,
    name: &OsStr,
    mut input: impl Read,
) -> io::Result<(tempfile::NamedTempFile, u64)> {
    let text = name.to_string_lossy();
    let stem = text.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON"|"NUL"|"AUX"|"PRN"|"CONIN$"|"CONOUT$")
        || ["COM","LPT"].iter().any(|prefix| stem.strip_prefix(prefix)
            .is_some_and(|n| matches!(n,"1"|"2"|"3"|"4"|"5"|"6"|"7"|"8"|"9"|"\u{b9}"|"\u{b2}"|"\u{b3}")));
    if Path::new(name).file_name() != Some(name) || device || text.ends_with([' ','.'])
        || text.chars().any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c)) {
        return Err(io::Error::other("Choose a valid audio filename."));
    }
    fs::create_dir_all(folder)?;
    let mut staged = tempfile::NamedTempFile::new_in(folder)?;
    let size = io::copy(&mut input, &mut staged)?;
    staged.flush()?;
    Ok((staged, size))
}

pub fn store(folder: &Path, name: &OsStr, input: impl Read) -> io::Result<PathBuf> {
    let (mut staged, size) = stage_file(folder, name, input)?;
    let name = name.to_string_lossy();

    for number in 1..=1000 {
        let destination = folder.join(if number == 1 {
            name.to_string()
        } else {
            numbered_name(&name, number)
        });
        match fs::symlink_metadata(&destination) {
            Ok(metadata) => {
                if metadata.is_file()
                    && metadata.len() == size
                    && same_audio(staged.as_file_mut(), &destination, size)?
                {
                    return Ok(destination);
                }
                continue;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        staged.as_file().sync_all()?;
        match staged.persist_noclobber(&destination) {
            Ok(_) => return Ok(destination),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                // Another import claimed this name. Compare with its completed copy now.
                staged = error.file;
                if let Ok(metadata) = fs::symlink_metadata(&destination) {
                    if metadata.is_file()
                        && metadata.len() == size
                        && same_audio(staged.as_file_mut(), &destination, size)?
                    {
                        return Ok(destination);
                    }
                }
            }
            Err(error) => return Err(error.error),
        }
    }
    Err(io::Error::other(
        "Too many different audio files have this name. Rename the file and try again.",
    ))
}

fn numbered_name(name: &str, number: usize) -> String {
    let path = Path::new(name);
    let stem = path.file_stem().and_then(OsStr::to_str).unwrap_or("Audio");
    let extension = path.extension().and_then(OsStr::to_str).unwrap_or("");
    let extension = &extension[..extension.floor_char_boundary(64)];
    let suffix = if extension.is_empty() {
        format!(" ({number})")
    } else {
        format!(" ({number}).{extension}")
    };
    let stem = &stem[..stem.floor_char_boundary(255 - suffix.len())];
    format!("{stem}{suffix}")
}

fn same_audio(staged: &mut File, existing: &Path, mut remaining: u64) -> io::Result<bool> {
    let mut existing = File::open(existing)?;
    staged.seek(SeekFrom::Start(0))?;
    let (mut left, mut right) = ([0u8; 16_384], [0u8; 16_384]);
    while remaining != 0 {
        let len = remaining.min(left.len() as u64) as usize;
        staged.read_exact(&mut left[..len])?;
        existing.read_exact(&mut right[..len])?;
        if left[..len] != right[..len] {
            return Ok(false);
        }
        remaining -= len as u64;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_upload_names_are_checked_before_writing() {
        let root = tempfile::tempdir().unwrap();
        for name in ["song:stream.wav","NUL.wav","com1.mp3","LPT\u{b2}.wav","song.wav.","../song.wav"] {
            assert!(store(root.path(), OsStr::new(name), io::empty()).is_err());
            assert!(store_new(root.path(), OsStr::new(name), io::empty()).is_err());
        }
        assert_eq!(root.path().read_dir().unwrap().count(),0);
    }

    #[test]
    fn identical_uploads_share_a_copy_and_names_do_not_overwrite_other_songs() {
        let root = tempfile::tempdir().unwrap();
        let library = Library::for_schedule(&root.path().join("Config/schedule.txt"));
        let music = root.path().join("Music");
        assert_eq!(library.music, music);
        assert_eq!(library.bells, root.path().join("Bells"));
        let source = root.path().join("Song.mp3");
        fs::write(&source, b"first").unwrap();
        let saved = copy_file(&music, &source).unwrap();
        fs::rename(&source, root.path().join("Renamed.mp3")).unwrap();
        assert_eq!(fs::read(&saved).unwrap(), b"first");
        assert_eq!(
            store(&music, OsStr::new("Song.mp3"), &b"first"[..]).unwrap(),
            saved
        );
        let other = store(&music, OsStr::new("Song.mp3"), &b"other"[..]).unwrap();
        assert_eq!(other, music.join("Song (2).mp3"));
        assert_eq!(fs::read(other).unwrap(), b"other");
        assert_eq!(fs::read(saved).unwrap(), b"first");
    }
}
