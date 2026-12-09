#[cfg(target_os = "macos")]
use std::fs;
use std::path::PathBuf;
#[cfg(any(windows, target_os = "macos"))]
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

#[derive(Clone, Default, PartialEq, Eq)]
pub enum Source {
    #[default]
    Off,
    File(PathBuf),
    Folder(PathBuf),
    OrderedFolder(PathBuf),
    Playlist,
    AppleMusic,
    Streaming(StreamingService, String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamingService {
    YouTubeMusic,
    Spotify,
    SoundCloud,
    Tidal,
}

impl StreamingService {
    pub const ALL: [Self; 4] = [
        Self::YouTubeMusic,
        Self::Spotify,
        Self::SoundCloud,
        Self::Tidal,
    ];
    #[cfg(target_os = "macos")]
    pub const LINK_ERROR: &str = "Paste a valid HTTPS link from the selected music service.";
    #[cfg(target_os = "macos")]
    pub const PLAYBACK_HELP: &str =
        "Bell Scheduler plays the link in Google Chrome and closes the player when the bell rings. Set up Chrome in Audio settings.";

    pub fn key(self) -> &'static str {
        match self {
            Self::YouTubeMusic => "youtube-music",
            Self::Spotify => "spotify",
            Self::SoundCloud => "soundcloud",
            Self::Tidal => "tidal",
        }
    }

    #[cfg(target_os = "macos")]
    pub fn name(self) -> &'static str {
        match self {
            Self::YouTubeMusic => "YouTube Music",
            Self::Spotify => "Spotify",
            Self::SoundCloud => "SoundCloud",
            Self::Tidal => "TIDAL",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|service| service.key() == key)
    }

    #[cfg(target_os = "macos")]
    pub fn sign_in_url(self) -> &'static str {
        match self {
            Self::YouTubeMusic => "https://music.youtube.com/",
            Self::Spotify => "https://open.spotify.com/",
            Self::SoundCloud => "https://soundcloud.com/login",
            Self::Tidal => "https://listen.tidal.com/",
        }
    }

    #[cfg(target_os = "macos")]
    pub fn playback_link(self, value: &str) -> Option<url::Url> {
        let mut url = self.link(value)?;
        if self == Self::Tidal {
            url.set_host(Some("listen.tidal.com")).ok()?;
            if let Some(path) = url.path().strip_prefix("/browse/") {
                let path = path.to_owned();
                url.set_path(&path);
            }
        }
        Some(url)
    }

    #[cfg(not(feature = "egui-desktop"))]
    pub fn link(self, value: &str) -> Option<String> {
        let value = value.trim();
        let (host, path) = value.strip_prefix("https://")?.split_once('/')?;
        if path.is_empty()
            || path.starts_with(['?', '#'])
            || value.contains('\\')
            || value.chars().any(char::is_whitespace)
        {
            return None;
        }
        let valid = match self {
            Self::YouTubeMusic => host.eq_ignore_ascii_case("music.youtube.com"),
            Self::Spotify => host.eq_ignore_ascii_case("open.spotify.com"),
            Self::SoundCloud => ["soundcloud.com", "www.soundcloud.com", "on.soundcloud.com"]
                .iter()
                .any(|domain| host.eq_ignore_ascii_case(domain)),
            Self::Tidal => ["tidal.com", "www.tidal.com", "listen.tidal.com"]
                .iter()
                .any(|domain| host.eq_ignore_ascii_case(domain)),
        };
        valid.then(|| value.to_owned())
    }

    #[cfg(feature = "egui-desktop")]
    pub fn link(self, value: &str) -> Option<url::Url> {
        let url = url::Url::parse(value.trim()).ok()?;
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.port().is_some()
            || url.path() == "/"
        {
            return None;
        }
        let valid_host = match self {
            Self::YouTubeMusic => url.host_str() == Some("music.youtube.com"),
            Self::Spotify => url.host_str() == Some("open.spotify.com"),
            Self::SoundCloud => matches!(
                url.host_str(),
                Some("soundcloud.com" | "www.soundcloud.com" | "on.soundcloud.com")
            ),
            Self::Tidal => matches!(
                url.host_str(),
                Some("tidal.com" | "www.tidal.com" | "listen.tidal.com")
            ),
        };
        valid_host.then_some(url)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Slot {
    pub minutes: u16,
    pub source: Source,
}

impl Default for Slot {
    fn default() -> Self {
        Self {
            minutes: 3,
            source: Source::Off,
        }
    }
}

pub type PlaylistPosition = (PathBuf, usize, f64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApplePlaylist {
    pub id: String,
    pub name: String,
}

impl ApplePlaylist {
    pub fn new(id: &str, name: String) -> Option<Self> {
        (id.len() == 16 && id.bytes().all(|byte| byte.is_ascii_hexdigit())).then(|| Self {
            id: id.to_owned(),
            name,
        })
    }
}

#[derive(Clone)]
pub struct Settings {
    pub short_day_date: Option<i32>,
    pub minimise_to_tray: bool,
    pub playlist: Vec<PathBuf>,
    pub playlist_shuffle: bool,
    pub apple_playlist: Option<ApplePlaylist>,
    pub message: String,
    pub alarm_file: Option<PathBuf>,
    pub announcements: [Announcement; 4],
    pub position: Option<PlaylistPosition>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            short_day_date: None,
            minimise_to_tray: false,
            playlist: Vec::new(),
            playlist_shuffle: false,
            apple_playlist: None,
            message: String::new(),
            alarm_file: None,
            announcements: Announcement::defaults(),
            position: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Announcement {
    pub label: String,
    pub text: String,
    pub male_voice: bool,
}

impl Announcement {
    pub fn defaults() -> [Self; 4] {
        [
            ("Fire", "Fire emergency"),
            ("Evacuation", "Evacuation required"),
            ("Lockdown", "Lockdown in effect"),
            ("Medical emergency", "Medical emergency"),
        ]
        .map(|(label, alert)| Self {
            label: label.into(),
            text: format!("Attention. {alert}. Please follow staff instructions."),
            male_voice: false,
        })
    }
}

pub fn encode(value: &str) -> String {
    value.bytes().map(|byte| format!("{byte:02x}")).collect()
}

pub fn decode(value: &str) -> Option<String> {
    if !value.is_ascii() || value.len() % 2 != 0 {
        return None;
    }
    let bytes = (0..value.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&value[i..i + 2], 16).ok())
        .collect::<Option<Vec<_>>>()?;
    String::from_utf8(bytes).ok()
}

#[cfg(any(windows, target_os = "macos"))]
pub const DURATION_ERROR: &str = "Enter a whole number from 1 to 120 minutes.";

pub fn parse_duration(value: &str) -> Option<u16> {
    value.trim().parse().ok().filter(|m| (1..=120).contains(m))
}

impl Slot {
    pub fn serialize(&self) -> String {
        let source = match &self.source {
            Source::Off => "off".into(),
            Source::Playlist => "playlist".into(),
            Source::AppleMusic => "apple-music".into(),
            Source::Streaming(service, link) => format!("{}:{}", service.key(), encode(link)),
            Source::File(path) => format!("file:{}", encode(&path.to_string_lossy())),
            Source::Folder(path) => format!("folder:{}", encode(&path.to_string_lossy())),
            Source::OrderedFolder(path) => {
                format!("ordered-folder:{}", encode(&path.to_string_lossy()))
            }
        };
        format!("{}:{source}", self.minutes)
    }

    pub fn parse(text: &str) -> Option<Self> {
        let (minutes, source) = text.split_once(':')?;
        let minutes = parse_duration(minutes)?;
        let source = match source {
            "off" => Source::Off,
            "playlist" => Source::Playlist,
            "apple-music" => Source::AppleMusic,
            _ => {
                let (kind, value) = source.split_once(':')?;
                let value = decode(value)?;
                if let Some(service) = StreamingService::from_key(kind) {
                    return Some(Self {
                        minutes,
                        source: Source::Streaming(service, service.link(&value)?.into()),
                    });
                }
                let path = PathBuf::from(value);
                match kind {
                    "file" => Source::File(path),
                    "folder" => Source::Folder(path),
                    "ordered-folder" => Source::OrderedFolder(path),
                    _ => return None,
                }
            }
        };
        Some(Self { minutes, source })
    }
}

#[cfg(target_os = "macos")]
pub fn folder_tracks(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let mut tracks = Vec::new();
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        if path.is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| {
                    matches!(
                        ext.to_ascii_lowercase().as_str(),
                        "mp3"
                            | "wav"
                            | "wave"
                            | "aif"
                            | "aiff"
                            | "aifc"
                            | "m4a"
                            | "aac"
                            | "flac"
                            | "caf"
                            | "mp4"
                            | "m4p"
                            | "au"
                    )
                })
        {
            tracks.push(path);
        }
    }
    tracks.sort();
    Ok(tracks)
}

#[cfg(any(windows, target_os = "macos"))]
fn syncsafe(bytes: &[u8]) -> Option<u64> {
    bytes.iter().try_fold(0, |n, &byte| {
        (byte < 128).then_some(n * 128 + u64::from(byte))
    })
}

// ID3v2.3 and ID3v2.4 can mark individual frames as encrypted.
#[cfg(any(windows, target_os = "macos"))]
pub fn encrypted_id3(path: &Path) -> io::Result<bool> {
    let mut file = File::open(path)?;
    let mut header = [0; 10];
    if file.read_exact(&mut header).is_err() || &header[..3] != b"ID3" {
        return Ok(false);
    }
    let version = header[3];
    if !matches!(version, 3 | 4) {
        return Ok(false);
    }
    let Some(size) = syncsafe(&header[6..]) else {
        return Ok(false);
    };
    let end = (10 + size).min(file.metadata()?.len());
    if header[5] & 0x40 != 0 {
        let mut extended = [0; 4];
        file.read_exact(&mut extended)?;
        let size = if version == 3 {
            u64::from(u32::from_be_bytes(extended)) + 4
        } else {
            syncsafe(&extended).unwrap_or(0)
        };
        if size < 4 || 10 + size > end {
            return Ok(false);
        }
        file.seek(SeekFrom::Start(10 + size))?;
    }
    while file.stream_position()? + 10 <= end {
        file.read_exact(&mut header)?;
        if header[0] == 0 {
            break;
        }
        if header[9] & if version == 3 { 0x40 } else { 0x04 } != 0 || &header[..4] == b"ENCR" {
            return Ok(true);
        }
        let bytes = [header[4], header[5], header[6], header[7]];
        let size = if version == 3 {
            u64::from(u32::from_be_bytes(bytes))
        } else {
            let Some(size) = syncsafe(&bytes) else { break };
            size
        };
        file.seek(SeekFrom::Current(size as i64))?;
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_slots_round_trip_and_validate_service_links() {
        let links = [
            "https://music.youtube.com/playlist?list=example",
            "https://open.spotify.com/playlist/example",
            "https://soundcloud.com/artist/sets/example",
            "https://tidal.com/browse/playlist/example",
        ];
        for (service, link) in StreamingService::ALL.into_iter().zip(links) {
            let slot = Slot {
                minutes: 5,
                source: Source::Streaming(service, link.into()),
            };
            assert!(Slot::parse(&slot.serialize()).is_some_and(|saved| saved == slot));
            assert!(service.link("https://example.com/playlist").is_none());
        }
        assert!(StreamingService::Spotify
            .link("https://open.spotify.com@example.com/playlist/example")
            .is_none());
        assert!(StreamingService::Tidal.link(links[1]).is_none());
    }

    #[test]
    fn duration_requires_whole_minutes_in_range() {
        for invalid in ["", "abc", "2.5", "-1", "0", "121"] {
            assert_eq!(parse_duration(invalid), None);
        }
        assert_eq!(parse_duration("1"), Some(1));
        assert_eq!(parse_duration("120"), Some(120));
    }
}
