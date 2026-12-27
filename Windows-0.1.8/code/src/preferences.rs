use serde::{Deserialize, Serialize};
use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Write},
    net::SocketAddr,
    path::{Path, PathBuf},
};

pub const PORT: u16 = 8214;
pub const ANNOUNCEMENTS: [&str; 4] = ["Fire", "Evacuation", "Lockdown", "Medical emergency"];
const EMERGENCY_PHRASES: [&str; 4] = [
    "a fire emergency",
    "an evacuation emergency",
    "a lockdown emergency",
    "a medical emergency",
];
pub const VOICES: [&str; 17] = [
    "Australian female",
    "Australian male",
    "Female",
    "Male",
    "MeloTTS Australian English",
    "Kokoro Emma (British female)",
    "Kokoro George (British male)",
    "LibriVox AU — Clancy (male)",
    "LibriVox AU — Bindi (female)",
    "LibriVox AU — Marlo (female)",
    "LibriVox AU — Kirra (female)",
    "LibriVox AU — Angus (male)",
    "LibriVox AU — Banjo (male)",
    "LibriVox AU — Flynn (male)",
    "LibriVox AU — Matilda (female)",
    "LibriVox AU — Tully (female)",
    "LibriVox AU — Willow (female)",
];

pub const MAX_ANNOUNCEMENTS: usize = 32;

#[derive(Clone, Serialize, Deserialize, Hash)]
pub struct Announcement {
    pub label: String,
    pub message: String,
    pub voice: usize,
}

fn emergency_message(phrase: &str) -> String {
    format!(
        "This is {phrase}. Please follow staff instructions. Repeat, this is {phrase}. Please follow staff instructions."
    )
}

pub(crate) fn uses_default_emergency_message(kind: usize, announcement: &Announcement) -> bool {
    ANNOUNCEMENTS.get(kind) == Some(&announcement.label.as_str())
        && EMERGENCY_PHRASES
            .get(kind)
            .is_some_and(|phrase| announcement.message == emergency_message(phrase))
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub tracks: Vec<PathBuf>,
    pub shuffle: bool,
    pub ring_now: String,
    pub alarm: Option<PathBuf>,
    pub voice_model: Option<PathBuf>,
    pub announcements: Vec<Announcement>,
    #[serde(default)]
    pub qsys: crate::qsys::Config,
    pub redback:crate::redback::Config,
    pub barix_config:crate::barix::Config,
    pub barix: Vec<SocketAddr>,
    pub clients: Vec<SocketAddr>,
    pub term_state:usize,
    pub term_year:i32,
    pub port: u16,
    pub all_network_access: bool,
    pub password: Option<crate::browser::Verifier>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            tracks: vec![],
            shuffle: false,
            ring_now: crate::schedule::DEFAULT_SOUND.to_string(),
            alarm: None,
            voice_model: None,
            announcements: ANNOUNCEMENTS
                .into_iter()
                .zip(EMERGENCY_PHRASES)
                .map(|(label, phrase)| Announcement {
                    label: label.into(),
                    message: emergency_message(phrase),
                    voice: 0,
                })
                .collect(),
            clients: vec![],
            qsys: Default::default(),
            redback:Default::default(),
            barix_config:Default::default(),
            barix: vec![],
            term_state:0,term_year:0,
            port: PORT,
            all_network_access: true,
            password: None,
        }
    }
}

impl Preferences {
    pub(crate) fn update_default_emergency_messages(&mut self) {
        for ((announcement, label), phrase) in self
            .announcements
            .iter_mut()
            .zip(ANNOUNCEMENTS)
            .zip(EMERGENCY_PHRASES)
        {
            if announcement.label == label
                && announcement.message == format!("{label}. Follow staff directions.")
            {
                announcement.message = emergency_message(phrase);
            }
        }
    }

    pub(crate) fn announcement_revision(&self) -> u64 {
        let mut hash = DefaultHasher::new();
        self.announcements.hash(&mut hash);
        hash.finish()
    }

    pub(crate) fn set_announcements(
        &mut self,
        mut announcements: Vec<Announcement>,
    ) -> io::Result<()> {
        if !(ANNOUNCEMENTS.len()..=MAX_ANNOUNCEMENTS).contains(&announcements.len()) {
            return Err(io::Error::other(
                "Invalid number of emergency announcements.",
            ));
        }
        for announcement in &mut announcements {
            let label = announcement.label.trim();
            let message = announcement.message.trim();
            if label.is_empty()
                || label.chars().count() > 65
                || message.is_empty()
                || message.chars().count() > 1000
            {
                return Err(io::Error::other(
                    "Enter a name and spoken message for each announcement.",
                ));
            }
            if announcement.voice >= VOICES.len() {
                return Err(io::Error::other("Choose a valid voice."));
            }
            announcement.label = label.to_owned();
            announcement.message = message.to_owned();
        }
        self.announcements = announcements;
        Ok(())
    }

    pub(crate) fn ring_now_sound(&self) -> crate::schedule::Sound {
        use crate::schedule::Sound;
        Sound::decode(&self.ring_now)
            .filter(|sound| *sound != Sound::Silent)
            .unwrap_or(Sound::BuiltIn(crate::schedule::DEFAULT_SOUND))
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        let mut settings: Self = serde_json::from_slice(&fs::read(path)?).map_err(io::Error::other)?;
        settings.update_default_emergency_messages();
        Ok(settings)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let folder = path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(folder)?;
        let mut file = tempfile::NamedTempFile::new_in(folder)?;
        serde_json::to_writer_pretty(&mut file, self).map_err(io::Error::other)?;
        file.flush()?;
        file.persist(path)?;
        Ok(())
    }
}

pub fn autostart_path() -> io::Result<PathBuf> {
    Ok(PathBuf::from(std::env::var_os("APPDATA").ok_or_else(||io::Error::other("Windows profile missing"))?).join("Microsoft/Windows/Start Menu/Programs/Startup/Bell Scheduler.lnk"))
}

pub fn set_autostart(enabled: bool) -> io::Result<()> {
    let path = autostart_path()?;
    if !enabled {
        return fs::remove_file(path);
    }
    fs::create_dir_all(path.parent().unwrap())?;
    if !crate::helper("shortcut").arg(path).arg(std::env::current_exe()?).status()?.success(){return Err(io::Error::other("Could not create startup shortcut"))}
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updates_old_emergency_defaults_and_preserves_custom_messages_and_voices() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("settings.json");
        let mut settings = Preferences::default();
        settings.announcements[0].message = "Fire. Follow staff directions.".into();
        settings.announcements[0].voice = 7;
        settings.announcements[1].message = "Evacuation. Follow staff directions.".into();
        settings.announcements[2].message = "Stay in your classroom.".into();
        settings.save(&path).unwrap();

        let loaded = Preferences::load(&path).unwrap();
        assert_eq!(loaded.announcements[0].message, "This is a fire emergency. Please follow staff instructions. Repeat, this is a fire emergency. Please follow staff instructions.");
        assert_eq!(loaded.announcements[0].voice, 7);
        assert_eq!(loaded.announcements[1].message, "This is an evacuation emergency. Please follow staff instructions. Repeat, this is an evacuation emergency. Please follow staff instructions.");
        assert_eq!(loaded.announcements[2].message, "Stay in your classroom.");
        assert!(loaded.announcements[3].message.starts_with("This is a medical emergency."));
    }

    #[test]
    fn an_added_emergency_announcement_survives_saving_legacy_settings() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("desktop-settings.json");
        let original = Preferences::default().announcements;
        fs::write(
            &path,
            serde_json::to_vec(&serde_json::json!({
                "announcements": original
            }))
            .unwrap(),
        )
        .unwrap();
        let mut preferences = Preferences::load(&path).unwrap();
        assert_eq!(preferences.announcements.len(), 4);
        let mut edited = preferences.announcements.clone();
        edited.push(Announcement {
            label: " Assembly ".into(),
            message: " Meet in the assembly area. ".into(),
            voice: 1,
        });
        preferences.set_announcements(edited).unwrap();
        preferences.save(&path).unwrap();
        let saved = Preferences::load(&path).unwrap();
        assert_eq!(saved.announcements[4].label, "Assembly");
        assert_eq!(saved.announcements[4].message, "Meet in the assembly area.");
        assert_eq!(saved.announcements[4].voice, 1);
        assert!(crate::drills::default_message(&saved, 4).contains("Follow staff directions."));
    }
}
