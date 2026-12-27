use crate::{
    drills::Drill,
    library::{self, Library},
    preferences::Preferences,
    schedule::{Schedule, Sound},
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

pub(crate) const JSON_LIMIT: usize = 360 * 1024 * 1024;
const MEDIA_LIMIT: usize = 256 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
pub(crate) struct Backup {
    #[serde(default)]
    version: u8,
    schedule: String,
    preferences: Preferences,
    #[serde(default)]
    drills: Option<Vec<Drill>>,
    #[serde(default)]
    files: Vec<Asset>,
}

#[derive(Clone, Copy, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Music,
    Bell,
    Voice,
}

#[derive(Serialize, Deserialize)]
struct Asset {
    kind: Kind,
    name: String,
    data: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    voice_config: Option<String>,
}

impl Backup {
    pub(crate) fn export(
        schedule: &Schedule,
        prefs: &Preferences,
        drills: Vec<Drill>,
    ) -> io::Result<Self> {
        let mut schedule = schedule.clone();
        let mut preferences = prefs.clone();
        preferences.password = None;
        preferences.qsys.password.clear();
        preferences.redback = Default::default();
        let mut files = Vec::new();
        let mut seen = HashMap::new();
        let mut remaining = MEDIA_LIMIT;
        map_paths(&mut schedule, &mut preferences, |kind, path| {
            let key = (kind, path.to_owned());
            if let Some(reference) = seen.get(&key) {
                return Ok(PathBuf::from(reference));
            }
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| io::Error::other("A media file has an unsupported filename."))?;
            validate_name(kind, name)?;
            let data = encode(path, &mut remaining)?;
            let voice_config = if kind == Kind::Voice {
                Some(encode(&voice_config_path(path), &mut remaining)?)
            } else {
                None
            };
            let reference = format!("media/{}", files.len());
            files.push(Asset {
                kind,
                name: name.into(),
                data,
                voice_config,
            });
            seen.insert(key, reference.clone());
            Ok(reference.into())
        })?;
        Ok(Self {
            version: 1,
            schedule: schedule.text(),
            preferences,
            drills: Some(drills),
            files,
        })
    }

    pub(crate) fn import(
        mut self,
        library: &Library,
        allow_local_paths: bool,
    ) -> io::Result<(Schedule, Preferences, Option<Vec<Drill>>)> {
        if self.version > 1 {
            return Err(io::Error::other(
                "This backup was made with a newer version of Bell Scheduler.",
            ));
        }
        let mut schedule = Schedule::parse(&self.schedule)
            .ok_or_else(|| io::Error::other("The backup schedule is invalid."))?;
        self.preferences.password = None;
        self.preferences.qsys = Default::default();
        self.preferences.redback = Default::default();
        let announcements = std::mem::take(&mut self.preferences.announcements);
        self.preferences.set_announcements(announcements)?;
        self.preferences.update_default_emergency_messages();
        if self.preferences.port < 1024
            || self.drills.iter().flatten().any(|drill| {
                drill.kind >= crate::drills::TYPES.len()
                    || !(1..=3600).contains(&drill.seconds)
                    || drill.message.chars().count() > 1000
                    || drill.spoken_message.as_ref().is_some_and(|message| {
                        message.chars().count() > crate::drills::SPOKEN_LIMIT
                    })
            })
        {
            return Err(io::Error::other(
                "The backup contains invalid browser or drill settings.",
            ));
        }
        if let Some(drills) = &mut self.drills {
            drills.sort_by_key(|drill| drill.at);
            if drills.windows(2).any(|pair| pair[0].at == pair[1].at) {
                return Err(io::Error::other(
                    "The backup contains multiple drills at the same time.",
                ));
            }
        }
        let mut restored = HashMap::new();
        let mut remaining = MEDIA_LIMIT;
        let mut files: Vec<_> = self.files.into_iter().map(Some).collect();
        map_paths(&mut schedule, &mut self.preferences, |kind, path| {
            if self.version == 0 && allow_local_paths {
                return restore_legacy(library, kind, path);
            }
            let id = path
                .to_str()
                .and_then(|text| text.strip_prefix("media/"))
                .and_then(|id| id.parse::<usize>().ok())
                .ok_or_else(|| {
                    io::Error::other("The backup references a file that is missing from the JSON.")
                })?;
            if let Some(restored_path) = restored.get(&(kind, id)) {
                return Ok(PathBuf::from(restored_path));
            }
            let asset = files
                .get_mut(id)
                .and_then(Option::take)
                .filter(|asset| asset.kind == kind)
                .ok_or_else(|| io::Error::other("The backup has an invalid media reference."))?;
            validate_name(kind, &asset.name)?;
            let data = decode(&asset.data, &mut remaining)?;
            let target = match kind {
                Kind::Music => {
                    library::store(&library.music, asset.name.as_ref(), data.as_slice())?
                }
                Kind::Bell => library::store(&library.bells, asset.name.as_ref(), data.as_slice())?,
                Kind::Voice => {
                    let config = asset.voice_config.ok_or_else(|| {
                        io::Error::other("The backup is missing the voice model configuration.")
                    })?;
                    store_voice(
                        library,
                        &asset.name,
                        &data,
                        &decode(&config, &mut remaining)?,
                    )?
                }
            };
            restored.insert((kind, id), target.clone());
            Ok(target)
        })?;
        Ok((schedule, self.preferences, self.drills))
    }
}

fn map_paths(
    schedule: &mut Schedule,
    prefs: &mut Preferences,
    mut map: impl FnMut(Kind, &Path) -> io::Result<PathBuf>,
) -> io::Result<()> {
    for bell in &mut schedule.bells {
        if let Sound::File(path) = &mut bell.sound {
            *path = map(Kind::Bell, path)?;
        }
        let mut before = bell.before_music();
        if let crate::schedule::MusicSource::File(path) = &mut before.source {
            *path = map(Kind::Music, path)?;
            bell.set_before_music(&before);
        }
    }
    prefs.ring_now = match prefs.ring_now_sound() {
        Sound::File(path) => Sound::File(map(Kind::Bell, &path)?),
        sound => sound,
    }
    .encode();
    if let Some(path) = &mut prefs.alarm {
        *path = map(Kind::Bell, path)?;
    }
    for path in &mut prefs.tracks {
        *path = map(Kind::Music, path)?;
    }
    if let Some(path) = &mut prefs.voice_model {
        *path = map(Kind::Voice, path)?;
    }
    Ok(())
}

fn validate_name(kind: Kind, name: &str) -> io::Result<()> {
    let path = Path::new(name);
    if path.file_name() != Some(name.as_ref())
        || name.starts_with('.')
        || name.contains('\\')
        || name.chars().any(char::is_control)
        || (kind == Kind::Voice && path.extension().and_then(|ext| ext.to_str()) != Some("onnx"))
        || (kind != Kind::Voice && !crate::console::is_playlist_audio(path))
    {
        return Err(io::Error::other(
            "The backup contains an invalid media filename.",
        ));
    }
    Ok(())
}

fn encode(path: &Path, remaining: &mut usize) -> io::Result<String> {
    let mut data = Vec::new();
    fs::File::open(path)
        .map_err(|error| {
            io::Error::other(format!(
                "Could not back up {}. {error}",
                path.file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy()
            ))
        })?
        .take(*remaining as u64 + 1)
        .read_to_end(&mut data)?;
    *remaining = remaining
        .checked_sub(data.len())
        .ok_or_else(media_too_large)?;
    Ok(STANDARD.encode(data))
}

fn decode(text: &str, remaining: &mut usize) -> io::Result<Vec<u8>> {
    if text.len() > remaining.div_ceil(3) * 4 {
        return Err(media_too_large());
    }
    let data = STANDARD.decode(text).map_err(io::Error::other)?;
    *remaining = remaining
        .checked_sub(data.len())
        .ok_or_else(media_too_large)?;
    Ok(data)
}

fn media_too_large() -> io::Error {
    io::Error::other("This backup exceeds the 256 MB limit for included media.")
}

fn voice_config_path(model: &Path) -> PathBuf {
    let mut name = model.as_os_str().to_owned();
    name.push(".json");
    name.into()
}

fn store_voice(library: &Library, name: &str, data: &[u8], config: &[u8]) -> io::Result<PathBuf> {
    let dir = library.bells.with_file_name("Voices");
    fs::create_dir_all(&dir)?;
    let staged = tempfile::Builder::new().prefix("voice-").tempdir_in(dir)?;
    let model = staged.path().join(name);
    fs::write(&model, data)?;
    fs::write(voice_config_path(&model), config)?;
    Ok(staged.keep().join(name))
}

fn restore_legacy(library: &Library, kind: Kind, path: &Path) -> io::Result<PathBuf> {
    match kind {
        Kind::Music => library::copy_file(&library.music, path),
        Kind::Bell => library::copy_file(&library.bells, path),
        Kind::Voice => {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| io::Error::other("The old backup has an invalid voice filename."))?;
            validate_name(kind, name)?;
            store_voice(
                library,
                name,
                &fs::read(path)?,
                &fs::read(voice_config_path(path))?,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_round_trip_restores_media_and_drills_to_another_machine() {
        let source = tempfile::tempdir().unwrap();
        let destination = tempfile::tempdir().unwrap();
        let song = source.path().join("Song.mp3");
        let bell = source.path().join("Bell.wav");
        let model = source.path().join("Voice.onnx");
        fs::write(&song, b"song").unwrap();
        fs::write(&bell, b"bell").unwrap();
        fs::write(&model, b"model").unwrap();
        fs::write(voice_config_path(&model), b"{}").unwrap();

        let mut schedule = Schedule::initial();
        schedule.bells[0].sound = Sound::File(bell.clone());
        schedule.bells[0].set_before_music(&crate::schedule::BeforeMusic {
            minutes: 5,
            source: crate::schedule::MusicSource::File(song.clone()),
        });
        let mut prefs = Preferences {
            tracks: vec![song],
            alarm: Some(bell.clone()),
            ring_now: Sound::File(bell).encode(),
            voice_model: Some(model),
            password: Some(crate::browser::Verifier::new("source only password").unwrap()),
            all_network_access: false,
            ..Preferences::default()
        };
        prefs.announcements[0].message = "Practice announcement.".into();
        let drill = Drill::parse(
            4,
            "2030-03-01",
            "09:00",
            "30",
            "Meet in the hall.",
            "2026-01-01T00:00:00".parse().unwrap(),
        )
        .unwrap();
        let backup = Backup::export(&schedule, &prefs, vec![drill]).unwrap();
        let json = serde_json::to_string(&backup).unwrap();
        assert!(!json.contains(source.path().to_str().unwrap()));
        assert_eq!(backup.files.len(), 3);
        assert!(backup.preferences.password.is_none());
        drop(source);

        let library = Library::for_schedule(&destination.path().join("Config/schedule.txt"));
        fs::create_dir_all(&library.music).unwrap();
        fs::write(library.music.join("Song.mp3"), b"existing song").unwrap();
        let decoded: Backup = serde_json::from_str(&json).unwrap();
        let (schedule, prefs, drills) = decoded.import(&library, false).unwrap();
        assert_eq!(fs::read(&prefs.tracks[0]).unwrap(), b"song");
        let before = schedule.bells[0].before_music();
        assert_eq!(before.minutes, 5);
        assert!(matches!(before.source, crate::schedule::MusicSource::File(path) if path == prefs.tracks[0]));
        assert_eq!(
            fs::read(library.music.join("Song.mp3")).unwrap(),
            b"existing song"
        );
        assert!(!prefs.all_network_access);
        assert_eq!(prefs.announcements[0].message, "Practice announcement.");
        assert_eq!(drills.unwrap()[0].message, "Meet in the hall.");
        let Sound::File(bell) = &schedule.bells[0].sound else {
            panic!("expected custom bell")
        };
        assert_eq!(prefs.alarm.as_ref(), Some(bell));
        assert!(prefs.ring_now_sound() == Sound::File(bell.clone()));
        assert_eq!(fs::read(bell).unwrap(), b"bell");
        let model = prefs.voice_model.unwrap();
        assert_eq!(fs::read(&model).unwrap(), b"model");
        assert_eq!(fs::read(voice_config_path(&model)).unwrap(), b"{}");
    }

    #[test]
    fn browser_import_cannot_use_a_path_from_an_old_machine() {
        let folder = tempfile::tempdir().unwrap();
        let library = Library::for_schedule(&folder.path().join("schedule.txt"));
        let backup = Backup {
            version: 0,
            schedule: Schedule::initial().text(),
            preferences: Preferences {
                tracks: vec!["/old/Music/Song.mp3".into()],
                ..Preferences::default()
            },
            drills: None,
            files: vec![],
        };
        assert!(backup.import(&library, false).is_err());
        assert!(!library.music.exists());
    }
}
