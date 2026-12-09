use crate::{
    music::{self, ApplePlaylist, PlaylistPosition, Settings, Slot, Source},
    native_audio::{self, Player},
    playlist,
    schedule::{self, Bell, Clock, Sound},
};
use std::{
    collections::{HashSet, VecDeque},
    fs,
    hash::{BuildHasher, RandomState},
    path::{Path, PathBuf},
    process::Child,
    time::{Duration, Instant},
};

#[derive(Clone, PartialEq, Eq)]
enum Window {
    Manual,
    Test,
    Before { day: usize, index: usize },
}

struct PlayingMusic {
    window: Window,
    slot: Slot,
    tracks: Vec<PathBuf>,
    apple_playlist: Option<ApplePlaylist>,
    streaming: Option<crate::streaming::Session>,
    index: usize,
    player: Option<Player>,
    unavailable: bool,
    playlist_shuffle: bool,
}

#[derive(Default)]
struct ShuffleHistory {
    path: PathBuf,
    date: Option<i32>,
    last: Option<PathBuf>,
    played: HashSet<PathBuf>,
}

impl ShuffleHistory {
    fn load(path: PathBuf) -> Self {
        let mut history = Self {
            path,
            ..Self::default()
        };
        if let Ok(saved) = fs::read_to_string(&history.path) {
            let mut lines = saved.lines();
            history.date = lines.next().and_then(|date| date.parse().ok());
            let decode = |line| music::decode(line).map(PathBuf::from);
            history.last = lines.next().and_then(decode);
            history.played = lines.filter_map(decode).collect();
        }
        history
    }

    fn begin_day(&mut self, date: i32) -> bool {
        if self.date == Some(date) {
            return false;
        }
        self.date = Some(date);
        self.played.clear();
        true
    }

    fn allows(&self, path: &Path, track_count: usize) -> bool {
        track_count < 4 || (self.last.as_deref() != Some(path) && !self.played.contains(path))
    }

    fn record(&mut self, path: &Path) -> std::io::Result<()> {
        self.last = Some(path.to_owned());
        self.played.insert(path.to_owned());
        let encode = |path: &Path| music::encode(&path.to_string_lossy());
        let mut saved = format!("{}\n{}\n", self.date.unwrap_or_default(), encode(path));
        for track in &self.played {
            saved.push_str(&encode(track));
            saved.push('\n');
        }
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let temporary = self.path.with_extension("new");
        fs::write(&temporary, saved)?;
        fs::rename(temporary, &self.path)
    }
}

pub struct Playback {
    music: Option<PlayingMusic>,
    manual_music: bool,
    music_test: Option<Slot>,
    music_test_end: Option<Instant>,
    music_stop_error: Option<String>,
    shuffle: ShuffleHistory,
    playlist_history: playlist::History,
    pub playlist_position: Option<PlaylistPosition>,
    chimes: VecDeque<Sound>,
    chime: Option<Player>,
    alarm: Option<Player>,
    speech: Option<Child>,
}

impl Playback {
    pub fn new(playlist_position: Option<PlaylistPosition>, schedule_path: &Path) -> Self {
        Self {
            music: None,
            manual_music: false,
            music_test: None,
            music_test_end: None,
            music_stop_error: None,
            shuffle: ShuffleHistory::load(schedule_path.with_file_name("shuffle-history.txt")),
            playlist_history: playlist::History::load(schedule_path),
            playlist_position,
            chimes: VecDeque::new(),
            chime: None,
            alarm: None,
            speech: None,
        }
    }

    pub fn take_music_stop_error(&mut self) -> Option<String> {
        self.music_stop_error.take()
    }

    pub fn alarm_on(&self) -> bool {
        self.alarm.is_some()
    }

    pub fn toggle_alarm(&mut self, file: Option<&Path>) -> Result<(), String> {
        if self.alarm.take().is_some() {
            return Ok(());
        }
        let player = match file {
            Some(path) => Player::open(path)?,
            None => Player::from_wave(&schedule::alarm_wave())
                .ok_or("Could not load the emergency alarm.")?,
        };
        if !player.play(0.0, true) {
            return Err("Could not play the emergency alarm.".into());
        }
        self.stop_music_test();
        self.stop_music();
        self.chime = None;
        self.chimes.clear();
        self.stop_speech();
        self.alarm = Some(player);
        Ok(())
    }

    pub fn manual_music_on(&self) -> bool {
        self.manual_music
    }

    pub fn toggle_manual_music(&mut self) {
        self.manual_music = !self.manual_music;
        if !self.manual_music {
            self.stop_music();
        }
    }

    pub fn testing_music(&self) -> bool {
        self.music_test.is_some()
    }

    pub fn test_music(&mut self, slot: Slot) {
        self.music_test = Some(slot);
        self.music_test_end = None;
    }

    pub fn stop_music_test(&mut self) {
        self.music_test = None;
        self.music_test_end = None;
        if self
            .music
            .as_ref()
            .is_some_and(|music| music.window == Window::Test)
        {
            self.stop_music();
        }
    }

    pub fn speaking(&self) -> bool {
        self.speech.is_some()
    }

    pub fn toggle_message(&mut self, message: &str) -> Result<(), String> {
        if self.speaking() {
            self.stop_speech();
        } else {
            self.stop_music_test();
            self.stop_music();
            self.alarm = None;
            self.chime = None;
            self.chimes.clear();
            self.speech = Some(
                native_audio::speak(message)
                    .map_err(|e| format!("Could not speak the message. {e}"))?,
            );
        }
        Ok(())
    }

    fn stop_speech(&mut self) {
        if let Some(mut child) = self.speech.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    pub fn preview(&mut self, sound: Sound) {
        if self.alarm.is_none() && self.speech.is_none() {
            self.chimes.push_back(sound);
        }
    }

    pub fn pause(&mut self) {
        if !self.manual_music {
            self.stop_music();
        }
        self.chimes.clear();
        self.chime = None;
    }

    fn stop_music(&mut self) {
        if let Some(music) = self.music.take() {
            if let Some(playlist) = music.apple_playlist.as_ref().filter(|_| !music.unavailable) {
                self.music_stop_error = crate::apple_music::pause(playlist).err();
            }
            if music.tracks_playlist_history() {
                self.playlist_position = music
                    .player
                    .as_ref()
                    .filter(|player| !music.playlist_shuffle && player.playing())
                    .map(|player| {
                        (
                            music.tracks[music.index].clone(),
                            music.index,
                            player.position(),
                        )
                    });
            }
        }
    }

    pub fn update(
        &mut self,
        bells: &[Bell],
        due: Vec<usize>,
        now: Clock,
        armed: bool,
        settings: &Settings,
    ) -> Result<(), String> {
        if self.music_test_end.is_some_and(|end| Instant::now() >= end) {
            self.stop_music_test();
        }
        if self.music_test_end.is_none() {
            if let Some(music) = self
                .music
                .as_ref()
                .filter(|music| music.window == Window::Test)
            {
                if music
                    .streaming
                    .as_ref()
                    .is_none_or(crate::streaming::Session::take_started)
                {
                    self.music_test_end = Some(test_end(&music.slot));
                }
            }
        }
        let playlist = &settings.playlist;
        if let Some(child) = &mut self.speech {
            match child.try_wait() {
                Ok(None) => return Ok(()),
                Ok(Some(status)) if status.success() => self.speech = None,
                _ => {
                    self.stop_speech();
                    return Err("Could not speak the emergency message.".into());
                }
            }
        }
        if self.alarm.is_some() {
            return Ok(());
        }

        self.chimes
            .extend(due.into_iter().map(|i| bells[i].sound.clone()));
        if let Some(player) = &self.chime {
            if player.playing() {
                return Ok(());
            }
            self.chime = None;
        }
        while let Some(sound) = self.chimes.pop_front() {
            let player = match sound {
                Sound::Silent => continue,
                Sound::BuiltIn(index) => {
                    self.stop_music();
                    Player::from_wave(&schedule::wave(index))
                }
                Sound::File(path) => {
                    self.stop_music();
                    Some(Player::open(&path)?)
                }
            }
            .filter(|player| player.play(0.0, false))
            .ok_or("Could not play the bell.")?;
            self.chime = Some(player);
            return Ok(());
        }

        if playlist.is_empty() && settings.apple_playlist.is_none() {
            self.manual_music = false;
        }
        let scheduled = armed
            .then(|| upcoming(bells, now))
            .flatten()
            .map(|(window, slot)| (window, slot.clone()));
        let desired = if let Some(slot) = &self.music_test {
            Some((Window::Test, slot.clone()))
        } else if self.manual_music {
            Some((
                Window::Manual,
                Slot {
                    source: if settings.apple_playlist.is_some() {
                        Source::AppleMusic
                    } else {
                        Source::Playlist
                    },
                    ..Slot::default()
                },
            ))
        } else {
            scheduled
        };
        let new_day = self.shuffle.begin_day(now.date);
        let new_playlist_day = self.playlist_history.begin_day(now.date);
        if new_playlist_day {
            if let Some(current) = self
                .music
                .as_ref()
                .filter(|music| music.tracks_playlist_history())
            {
                if current.player.as_ref().is_some_and(Player::playing) {
                    self.playlist_history
                        .record(playlist::identity(&current.tracks[current.index]))
                        .map_err(playlist_history_error)?;
                }
            }
        }
        if self.music.as_ref().is_some_and(|current| {
            desired.as_ref().is_none_or(|(window, slot)| {
                current.window != *window
                    || current.slot != *slot
                    || (new_day && current.unavailable && matches!(slot.source, Source::Folder(_)))
                    || (slot.source == Source::Playlist
                        && (current.tracks != *playlist
                            || current.playlist_shuffle != settings.playlist_shuffle
                            || (new_playlist_day && current.unavailable)))
                    || (slot.source == Source::AppleMusic
                        && current.apple_playlist.as_ref().map(|p| &p.id)
                            != settings.apple_playlist.as_ref().map(|p| &p.id))
            })
        }) {
            self.stop_music();
        }
        if settings.playlist_shuffle {
            self.playlist_position = None;
        }
        if let Some(error) = self
            .music
            .as_ref()
            .and_then(|music| music.streaming.as_ref())
            .and_then(crate::streaming::Session::take_error)
        {
            if let Some(slot) = &self.music_test {
                // Keep the page available briefly for manual playback or sign-in.
                self.music_test_end = Some(test_end(slot));
            }
            return Err(error);
        }
        if let Some((window, slot)) = desired {
            if self.music.is_none() {
                let mut streaming = None;
                let external = match &slot.source {
                    Source::AppleMusic => Some(
                        settings
                            .apple_playlist
                            .as_ref()
                            .ok_or_else(|| {
                                "Choose an Apple Music playlist in Audio settings.".to_owned()
                            })
                            .and_then(crate::apple_music::play),
                    ),
                    Source::Streaming(service, link) => Some(
                        crate::streaming::Session::start(*service, link, window == Window::Test)
                            .map(|session| {
                                streaming = Some(session);
                            }),
                    ),
                    _ => None,
                };
                if let Some(result) = external {
                    let apple_playlist = if slot.source == Source::AppleMusic {
                        settings.apple_playlist.clone()
                    } else {
                        None
                    };
                    self.music = Some(PlayingMusic {
                        window,
                        slot,
                        tracks: Vec::new(),
                        apple_playlist,
                        streaming,
                        index: 0,
                        player: None,
                        unavailable: result.is_err(),
                        playlist_shuffle: false,
                    });
                    return result;
                }
                let (mut tracks, error) = match resolve(&slot, playlist) {
                    Ok(tracks) => (tracks, None),
                    Err(error) => (Vec::new(), Some(error)),
                };
                if window == Window::Test
                    && slot.source == Source::Playlist
                    && settings.playlist_shuffle
                {
                    let random = RandomState::new();
                    tracks.sort_by_cached_key(|path| random.hash_one(path));
                }
                let mut music = PlayingMusic {
                    window,
                    slot,
                    tracks,
                    apple_playlist: None,
                    streaming: None,
                    index: 0,
                    player: None,
                    unavailable: false,
                    playlist_shuffle: settings.playlist_shuffle,
                };
                let result = if music.tracks_playlist_history() {
                    music.start_playlist_track(
                        self.playlist_position.take(),
                        &mut self.playlist_history,
                    )
                } else {
                    music.start_track(&mut self.shuffle)
                };
                self.music = Some(music);
                error.map_or(result, Err)?;
            } else if let Some(music) = &mut self.music {
                if !music.unavailable
                    && music
                        .player
                        .as_ref()
                        .is_some_and(|player| !player.playing())
                {
                    if music.tracks_playlist_history() {
                        music.start_playlist_track(None, &mut self.playlist_history)?;
                    } else {
                        music.index = (music.index + 1) % music.tracks.len();
                        music.start_track(&mut self.shuffle)?;
                    }
                }
            }
        }
        Ok(())
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.stop_music();
        self.stop_speech();
    }
}

impl PlayingMusic {
    fn tracks_playlist_history(&self) -> bool {
        self.window != Window::Test && self.slot.source == Source::Playlist
    }

    fn start_playlist_track(
        &mut self,
        resume: Option<PlaylistPosition>,
        history: &mut playlist::History,
    ) -> Result<(), String> {
        self.player = None;
        let mut first_error = None;
        let resume = resume
            .and_then(|position| history.resume(&self.tracks, self.playlist_shuffle, position));
        let choices = history.candidates(&self.tracks, self.playlist_shuffle);
        for (index, key, seconds, starts_new_pass) in resume
            .into_iter()
            .map(|(index, key, seconds)| (index, key, seconds, false))
            .chain(choices.map(|(index, key, starts_new_pass)| (index, key, 0.0, starts_new_pass)))
        {
            let path = &self.tracks[index];
            match Player::open(path) {
                Ok(player) if seconds < player.duration() && player.play(seconds, false) => {
                    self.index = index;
                    self.player = Some(player);
                    history
                        .record_candidate(key, starts_new_pass)
                        .map_err(playlist_history_error)?;
                    return first_error.map_or(Ok(()), Err);
                }
                Ok(_) => {
                    first_error
                        .get_or_insert_with(|| format!("Could not play {}.", path.display()));
                }
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        self.unavailable = true;
        first_error.map_or(Ok(()), Err)
    }

    fn start_track(&mut self, history: &mut ShuffleHistory) -> Result<(), String> {
        let random = matches!(self.slot.source, Source::Folder(_));
        self.player = None;
        let mut first_error = None;
        let start = self.index;
        for step in 0..self.tracks.len() {
            self.index = (start + step) % self.tracks.len();
            let path = &self.tracks[self.index];
            let identity = (random && self.window != Window::Test)
                .then(|| fs::canonicalize(path).unwrap_or_else(|_| path.clone()));
            if identity
                .as_deref()
                .is_some_and(|path| !history.allows(path, self.tracks.len()))
            {
                continue;
            }
            match Player::open(path) {
                Ok(player) if player.play(0.0, false) => {
                    self.player = Some(player);
                    if let Some(path) = identity {
                        history
                            .record(&path)
                            .map_err(|e| format!("Could not save music playback history. {e}"))?;
                    }
                    return first_error.map_or(Ok(()), Err);
                }
                Ok(_) => {
                    first_error
                        .get_or_insert_with(|| format!("Could not play {}.", path.display()));
                }
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        self.unavailable = true;
        match first_error {
            Some(error) => Err(error),
            None if random && !self.tracks.is_empty() => Ok(()),
            None => Err("No playable tracks are available.".into()),
        }
    }
}

fn playlist_history_error(error: std::io::Error) -> String {
    format!("Could not save playlist history. {error}")
}

fn test_end(slot: &Slot) -> Instant {
    Instant::now() + Duration::from_secs(u64::from(slot.minutes) * 60)
}

fn upcoming(bells: &[Bell], now: Clock) -> Option<(Window, &Slot)> {
    let second = i32::from(now.minute) * 60 + i32::from(now.second);
    [0, 1].into_iter().find_map(|offset| {
        let day = now.scheduled_day(offset);
        bells
            .iter()
            .enumerate()
            .filter(|(_, bell)| {
                bell.enabled && bell.days & (1 << day) != 0 && bell.before.source != Source::Off
            })
            .filter(|(_, bell)| {
                let until = i32::from(bell.minute) * 60 + offset as i32 * 86_400 - second;
                (1..=i32::from(bell.before.minutes) * 60).contains(&until)
            })
            .min_by_key(|(_, bell)| bell.minute)
            .map(|(index, bell)| (Window::Before { day, index }, &bell.before))
    })
}

fn resolve(slot: &Slot, playlist: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let ordered = |folder: &Path| {
        music::folder_tracks(folder)
            .map_err(|e| format!("Could not read {}. {e}", folder.display()))
    };
    let shuffled = |folder: &Path| {
        let mut files = ordered(folder)?;
        let random = RandomState::new();
        files.sort_by_cached_key(|path| random.hash_one(path));
        Ok::<_, String>(files)
    };
    match &slot.source {
        Source::File(path) => {
            let mut tracks = vec![path.clone()];
            if let Some(folder) = path.parent() {
                if let Ok(files) = shuffled(folder) {
                    tracks.extend(files.into_iter().filter(|file| file != path));
                }
            }
            Ok(tracks)
        }
        Source::Folder(path) => shuffled(path),
        Source::OrderedFolder(path) => ordered(path),
        Source::Playlist => Ok(playlist.to_vec()),
        Source::Off | Source::AppleMusic | Source::Streaming(..) => Ok(Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shuffle_limits_survive_a_restart_and_respect_the_local_day() {
        let path = std::env::temp_dir().join(format!("bell-shuffle-{}.txt", std::process::id()));
        let mut history = ShuffleHistory {
            path: path.clone(),
            ..Default::default()
        };
        let tracks = ["one", "two", "three", "four"].map(Path::new);
        history.begin_day(100);
        for track in tracks {
            assert!(history.allows(track, 4));
            history.record(track).unwrap();
        }

        let mut history = ShuffleHistory::load(path.clone());
        fs::remove_file(path).unwrap();
        assert!(!history.begin_day(100));
        assert!(tracks.iter().all(|track| !history.allows(track, 4)));
        assert!(tracks.iter().all(|track| history.allows(track, 3)));
        assert!(history.begin_day(101));
        assert!(tracks[..3].iter().all(|track| history.allows(track, 4)));
        assert!(!history.allows(tracks[3], 4));
    }
}
