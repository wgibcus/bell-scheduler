use super::*;
use crate::{
    backup::{self, Backup},
    browser::{self, Browser},
    drills::{self, Drill, Store as DrillStore},
    library::{self, Library},
    microphone::{self, LiveMicrophone},
    preferences::{self, Preferences, VOICES},
    web_microphone::WebMicrophone,
};
use std::{
    collections::HashSet,
    fs, io,
    io::Write,
    net::{Ipv4Addr, SocketAddr},
    process::{Child, Command, Stdio},
    sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex},
    time::Instant,
};

#[derive(Clone, Copy)]
enum Picker {
    Phone(crate::phone::FileChoice),
    Track,
    BeforeMusic,
    BellSound,
    RingNowSound,
    Alarm,
    Voice,
    Export,
    Import,
}

enum MusicRun {
    Manual(usize),
    Scheduled(chrono::NaiveDateTime, schedule::MusicSource),
}

struct DrillForm {
    original: Option<(chrono::NaiveDateTime, u64)>,
    spoken_message: String,
    kind: usize,
    date: String,
    time: String,
    seconds: String,
    message: String,
}

impl DrillForm {
    fn new(now: chrono::NaiveDateTime, prefs: &Preferences) -> Self {
        let next = now + chrono::TimeDelta::minutes(5);
        Self {
            original: None,
            spoken_message: drills::default_message(prefs, 0),
            kind: 0,
            date: next.format("%Y-%m-%d").to_string(),
            time: next.format("%H:%M").to_string(),
            seconds: "30".into(),
            message: String::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum RemoteTab { Windows, Barix, Qsys, Redback }

enum SettingsPane {
    Bell(Sound),
    Remote(String, String,crate::qsys::Config,RemoteTab,crate::barix::Config,Box<crate::barix::Panel>,crate::redback::Config),
    Terms([(String, String); 4], String),
}

pub struct Console {
    pub redback:crate::redback::Controller,
    pub prefs: Preferences,
    path: PathBuf,
    library: Library,
    pub remote: audio::Remote,
    settings: Option<SettingsPane>,
    error: String,
    draft: Option<Preferences>,
    help: bool,
    topic: usize,
    track: Option<PathBuf>,
    music_run: Option<MusicRun>,
    last_music_window: Option<(chrono::NaiveDateTime, schedule::MusicSource)>,
    music_cancel: Option<Arc<AtomicBool>>,
    media: Option<audio::Playback>,
    manual_bell: Option<audio::ManualBell>,
    prepared_voices: crate::voice::PreparedVoices,
    alarming: bool,
    speech: bool,
    microphone: Option<LiveMicrophone>,
    microphone_live: bool,
    microphone_warning: Option<String>,
    web_microphone: WebMicrophone,
    alarm_file: Option<tempfile::NamedTempFile>,
    drill_store: DrillStore,
    drills: Vec<Drill>,
    drill_checked: Option<Instant>,
    drill_alarm: Option<(Instant, preferences::Announcement)>,
    drill_form: Option<DrillForm>,
    picker: Option<FilePicker>,
    kokoro_install: Option<mpsc::Receiver<io::Result<()>>>,
    kokoro_install_error: Option<String>,
    synthesis: Option<(Child, tempfile::NamedTempFile, preferences::Announcement)>,
    speech_clip: Option<tempfile::NamedTempFile>,
    browser: Option<Browser>,
    browser_login_attempts: Arc<browser::LoginAttempts>,
    browser_retry_at: Instant,
    browser_error: String,
    local_ip: Option<Ipv4Addr>,
    network_ips: Vec<Ipv4Addr>,
    ip_checked_at: Instant,
    password: String,
    repeat: String,
    port: String,
    actions: mpsc::Receiver<browser::Request>,
    sender: mpsc::Sender<browser::Request>,
    browser_rendered: Option<Instant>,
    region:usize,
    annual:Option<(usize,i32,mpsc::Receiver<io::Result<crate::victoria_terms::Dates>>)>,
    retry_terms:Option<Instant>,
    term_fill: Option<mpsc::Receiver<io::Result<crate::victoria_terms::Dates>>>,
    page: Arc<Mutex<String>>,
    about_open: bool,
}

impl Console {
    pub fn new(schedule: &Path) -> Self {
        let path = service::preferences_path(schedule);
        let (prefs, error) = match Preferences::load(&path) {
            Ok(prefs) => (prefs, String::new()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                (Preferences::default(), String::new())
            }
            Err(e) => (
                Preferences::default(),
                format!("Could not load desktop settings: {e}"),
            ),
        };
        let (sender, actions) = mpsc::channel();
        let remote = audio::Remote::default();
        remote.configure(&prefs.clients, &prefs.barix, &prefs.barix_config);
        *remote.qsys.lock().unwrap()=prefs.qsys.clone();
        Self {
            port: prefs.port.to_string(),
            redback:Default::default(),
            prefs,
            path,
            library: Library::for_schedule(schedule),
            remote,
            settings: None,
            error,
            draft: None,
            help: false,
            topic: 0,
            track: None,
            music_run: None,
            last_music_window: None,
            music_cancel: None,
            media: None,
            manual_bell: None,
            prepared_voices: crate::voice::PreparedVoices::new(schedule),
            alarming: false,
            speech: false,
            microphone: None,
            microphone_live: false,
            microphone_warning: None,
            web_microphone: WebMicrophone::default(),
            alarm_file: None,
            drill_store: DrillStore::new(schedule),
            drills: Vec::new(),
            drill_checked: None,
            drill_alarm: None,
            drill_form: None,
            picker: None,
            kokoro_install: None,
            kokoro_install_error: None,
            synthesis: None,
            speech_clip: None,
            browser: None,
            browser_login_attempts: Arc::default(),
            browser_retry_at: Instant::now(),
            browser_error: String::new(),
            local_ip: browser::lan_address().ok(),
            network_ips: browser::network_addresses().unwrap_or_default(),
            ip_checked_at: Instant::now(),
            password: String::new(),
            repeat: String::new(),
            actions,
            sender,
            browser_rendered: None,
            region:0,annual:None,retry_terms:None,term_fill: None,
            page: Arc::new(Mutex::new(String::new())),
            about_open: false,
        }
    }

    fn apply(&mut self, prefs: Preferences) -> io::Result<()> {
        prefs.save(&self.path)?;
        self.remote.configure(&prefs.clients, &prefs.barix, &prefs.barix_config);
        *self.remote.qsys.lock().unwrap()=prefs.qsys.clone();
        self.prefs = prefs;
        Ok(())
    }

    fn add_playlist_tracks(
        &mut self,
        tracks: impl IntoIterator<Item = PathBuf>,
    ) -> io::Result<usize> {
        let mut prefs = self.prefs.clone();
        let mut known: HashSet<_> = prefs.tracks.iter().cloned().collect();
        let previous = prefs.tracks.len();
        for source in tracks {
            let stored = library::copy_file(&self.library.music, &source).map_err(|error| {
                io::Error::other(format!(
                    "Could not save {} in the music library: {error}",
                    file_label(&source)
                ))
            })?;
            if known.insert(stored.clone()) {
                prefs.tracks.push(stored);
            }
        }
        let added = prefs.tracks.len() - previous;
        if added > 0 {
            self.apply(prefs)?;
        }
        Ok(added)
    }

    fn remove_playlist_track(&mut self, path: &Path) -> io::Result<()> {
        let mut prefs = self.prefs.clone();
        let index = prefs.tracks.iter().position(|track| track == path)
            .ok_or_else(|| io::Error::other("The selected song is no longer in the playlist."))?;
        prefs.tracks.remove(index);
        self.apply(prefs)?;
        if self.track.as_deref() == Some(path) {
            self.track = None;
        }
        Ok(())
    }

    fn restart_browser(&mut self) {
        self.browser = None;
        self.web_microphone.stop("Browser access was restarted.");
        self.browser_error.clear();
        self.browser_retry_at = Instant::now();
    }

    fn browser_tick(&mut self) {
        if self.browser.is_some() || Instant::now() < self.browser_retry_at {
            return;
        }
        let Some(password) = self.prefs.password.clone() else { return };
        self.browser_retry_at = Instant::now() + Duration::from_secs(10);
        match Browser::start(
            self.prefs.port, password, self.sender.clone(), self.page.clone(),
            self.prefs.all_network_access, &self.path,
            self.browser_login_attempts.clone(),
        ) {
            Ok(browser) => {
                self.browser = Some(browser);
                self.browser_error.clear();
                self.browser_rendered = None;
            }
            Err(error) => self.browser_error = format!("Could not start browser access. {error}"),
        }
    }

    fn add_browser_track(&mut self, name: &str, data: &[u8]) -> io::Result<()> {
        let source = Path::new(name);
        if source.file_name().and_then(|name| name.to_str()) != Some(name)
            || name.starts_with('.')
            || name.len() > 200
            || name.contains('\\')
            || name.chars().any(char::is_control)
            || !is_playlist_audio(source)
        {
            return Err(io::Error::other(
                "Choose a supported audio file with a valid filename.",
            ));
        }
        let stored = library::store_new(&self.library.music, source.as_os_str(), data)?;
        self.add_playlist_tracks([stored])?;
        Ok(())
    }

    pub(crate) fn adopt_saved_audio(&mut self) {
        let mut prefs = self.prefs.clone();
        let mut missing = None;
        for track in &mut prefs.tracks {
            match library::copy_file(&self.library.music, track) {
                Ok(stored) => *track = stored,
                Err(error) => {
                    missing.get_or_insert_with(|| {
                        format!(
                            "Could not save {} in the music library: {error}",
                            file_label(track)
                        )
                    });
                }
            }
        }
        let mut known = HashSet::new();
        prefs.tracks.retain(|path| known.insert(path.clone()));
        if let Some(alarm) = &mut prefs.alarm {
            match library::copy_file(&self.library.bells, alarm) {
                Ok(stored) => *alarm = stored,
                Err(error) => {
                    missing
                        .get_or_insert_with(|| format!("Could not save the alarm audio: {error}"));
                }
            }
        }

        if self.prefs.tracks != prefs.tracks || self.prefs.alarm != prefs.alarm {
            if let Err(error) = self.apply(prefs) {
                self.error = format!("Could not save the music library settings: {error}");
                return;
            }
            self.track = None;
        }
        if let Some(message) = missing {
            self.error = message;
        }
    }

    fn choose(&mut self, kind: Picker, title: &'static str) {
        self.error.clear();
        self.picker = Some(FilePicker::new(kind, title));
    }

    pub(crate) fn stop_microphone(&mut self) -> bool {
        self.microphone_live = false;
        let local = self.microphone.take().is_some();
        self.web_microphone.stop("Bell Scheduler stopped the live announcement.") || local
    }

    fn toggle_microphone(&mut self) {
        self.microphone_warning = None;
        if self.stop_microphone() {
            return;
        }
        self.stop();
        match self.prefs.qsys.open("Microphone").and_then(LiveMicrophone::start) {
            Ok(microphone) => self.microphone = Some(microphone),
            Err(error) => {
                self.microphone_warning = Some(format!("Could not start the microphone: {error}"))
            }
        }
    }

    fn microphone_tick(&mut self) {
        if self.browser.is_none() {
            self.web_microphone.stop("Browser access was turned off.");
        }
        if let Some(warning) = self.web_microphone.tick() {
            self.microphone_warning = Some(warning.into());
        }
        match self.microphone.as_ref().and_then(LiveMicrophone::poll) {
            Some(microphone::Event::Live) => self.microphone_live = true,
            Some(microphone::Event::Stopped(message)) => {
                self.stop_microphone();
                self.microphone_warning = Some(message);
            }
            None => {}
        }
    }

    fn stop(&mut self) {
        self.stop_microphone();
        self.manual_bell = None;
        self.interrupt_music();
        if let Some(mut child) = self.media.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some((mut child, _, _)) = self.synthesis.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.speech_clip = None;
        self.drill_alarm = None;
        self.alarming = false;
        self.speech = false;
    }

    fn start_manual_bell(&mut self) -> io::Result<()> {
        if self.manual_bell.is_none() {
            self.stop_microphone();
            self.redback.manual(&self.prefs.redback);
            self.manual_bell = Some(audio::ManualBell::play(self.prefs.ring_now_sound(), &self.remote.route("Manual bell"))?);
        }
        Ok(())
    }

    fn poll_manual_bell(&mut self) {
        if let Some(bell) = &mut self.manual_bell {
            match bell.finished() {
                Ok(false) => {}
                Ok(true) => self.manual_bell = None,
                Err(error) => {
                    self.manual_bell = None;
                    self.error = error.to_string();
                }
            }
        }
    }

    fn start_music(&mut self) {
        self.stop();
        self.error.clear();
        self.adopt_saved_audio();
        self.music_run = Some(MusicRun::Manual(self.prefs.tracks.len()));
        self.next_track();
    }

    pub(crate) fn interrupt_music(&mut self) {
        if self.music_run.take().is_none() {
            return;
        }
        if let Some(cancel) = self.music_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        if let Some(mut child) = self.media.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    pub(crate) fn scheduled_bell_start(&mut self) {
        if matches!(self.music_run, Some(MusicRun::Scheduled(..))) {
            self.last_music_window = None;
        }
        self.interrupt_music();
    }

    fn next_track(&mut self) {
        let track = match &mut self.music_run {
            Some(MusicRun::Manual(remaining)) if *remaining > 0 => {
                *remaining -= 1;
                self.next_playlist_track()
            }
            Some(MusicRun::Scheduled(_, schedule::MusicSource::Playlist)) => {
                self.next_playlist_track()
            }
            Some(MusicRun::Scheduled(_, schedule::MusicSource::File(path))) => {
                library::copy_file(&self.library.music, path).map(Some)
            }
            _ => Ok(None),
        };
        let track = match track {
            Ok(Some(path)) => path,
            Ok(None) => {
                if matches!(self.music_run, Some(MusicRun::Scheduled(..))) {
                    self.error = "Add a track to the music playlist first.".into();
                }
                self.interrupt_music();
                return;
            }
            Err(error) => {
                self.interrupt_music();
                self.error = format!("Could not prepare music playback: {error}");
                return;
            }
        };
        let cancelled = Arc::new(AtomicBool::new(false));
        match self.remote.route("Music").play_file(&track, Some(cancelled.clone())) {
            Ok(child) => {
                self.music_cancel = Some(cancelled);
                self.media = Some(child);
            }
            Err(e) => {
                self.interrupt_music();
                self.error = format!("Could not play {}: {e}", track.display());
            }
        }
    }

    fn next_playlist_track(&self) -> io::Result<Option<PathBuf>> {
        let tracks: Vec<_> = self.prefs.tracks.iter()
            .filter(|path| library::is_managed(&self.library.music, path))
            .cloned().collect();
        crate::playlist::next(&self.path, &tracks, self.prefs.shuffle, Local::now().date_naive())
    }

    fn play_alarm(&mut self) -> io::Result<()> {
        if let Some(source) = &self.prefs.alarm {
            let stored = library::copy_file(&self.library.bells, source).map_err(|error| {
                io::Error::other(format!("Could not save the alarm audio: {error}"))
            })?;
            if &stored != source {
                let mut prefs = self.prefs.clone();
                prefs.alarm = Some(stored);
                self.apply(prefs)?;
            }
        } else if self.alarm_file.is_none() {
            self.alarm_file = Some(audio::alarm_file()?);
        }
        let source = self
            .prefs
            .alarm
            .as_deref()
            .unwrap_or_else(|| self.alarm_file.as_ref().unwrap().path());
        self.media = Some(self.remote.route("Emergency").play(source)?);
        Ok(())
    }

    fn speak(
        &mut self,
        announcement: &preferences::Announcement,
        model: Option<&Path>,
    ) -> io::Result<()> {
        self.speak_with_preview(announcement, model, false)
    }

    fn speak_with_preview(
        &mut self,
        announcement: &preferences::Announcement,
        model: Option<&Path>,
        preview: bool,
    ) -> io::Result<()> {
        self.stop();
        let neural = if let Some(voice) = crate::voice::prepared_voice(announcement.voice) {
            if let Some(clip) = self.prepared_voices.ready(voice, &announcement.message) {
                match self.remote.route("Emergency").play(&clip) {
                    Ok(player) => {
                        self.media = Some(player);
                        self.speech = true;
                        return Ok(());
                    }
                    Err(error) => {
                        self.speak_system(announcement)?;
                        return Err(io::Error::other(format!("Could not play the prepared WAV. Using the Windows voice. {error}")));
                    }
                }
            }
            if !preview {
                self.speak_system(announcement)?;
                return Err(io::Error::other("The prepared WAV is not ready. Using the Windows voice for this announcement."));
            }
            Some(voice.synthesize(&announcement.message))
        } else if announcement.voice == crate::voice::AUSTRALIAN_MELO {
            Some(crate::voice::synthesize_melo(&announcement.message))
        } else {
            model.map(|model| synthesize(model, &announcement.message))
        };
        if let Some(neural) = neural {
            match neural {
                Ok((child, clip)) => {
                    self.synthesis = Some((child, clip, announcement.clone()));
                    self.speech = true;
                    return Ok(());
                }
                Err(e) => {
                    self.speak_system(announcement)?;
                    return Err(io::Error::other(format!(
                        "Neural voice unavailable. Using the Windows voice. {e}"
                    )));
                }
            }
        }
        self.speak_system(announcement)
    }

    fn speak_system(&mut self, announcement: &preferences::Announcement) -> io::Result<()> {
        let female = crate::voice::prepared_voice(announcement.voice)
            .map_or(announcement.voice % 2 == 0, |voice| voice.fallback_is_female());
        let voice = if female {
            "female1"
        } else {
            "male1"
        };
        let language = if announcement.voice < 2 || announcement.voice == crate::voice::AUSTRALIAN_MELO
            || matches!(crate::voice::prepared_voice(announcement.voice), Some(crate::voice::PreparedVoice::Librivox(_)))
        {
            "en-AU"
        } else {
            "en"
        };
        let guard=self.prefs.qsys.open("Emergency")?;
        self.media = Some(
            audio::Playback(
            crate::helper("speak").arg(voice).arg(language).arg(&announcement.message)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?,
            guard),
        );
        self.speech = true;
        Ok(())
    }

    fn start_kokoro_install(&mut self) {
        if crate::voice::kokoro_folder().is_none() && self.kokoro_install.is_none() {
            self.kokoro_install_error = None;
            self.kokoro_install = Some(crate::voice::install_kokoro());
        }
    }

    fn poll_kokoro_install(&mut self) {
        let result = self.kokoro_install.as_ref().and_then(|pending| match pending.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(io::Error::other("Kokoro setup stopped."))),
        });
        if let Some(result) = result {
            self.kokoro_install = None;
            self.kokoro_install_error = result.err().map(|error| error.to_string());
        }
    }

    fn speech_tick(&mut self) {
        let Some((child, _, _)) = &mut self.synthesis else {
            return;
        };
        match child.try_wait() {
            Ok(None) => return,
            Ok(Some(status)) => {
                let (_, clip, announcement) = self.synthesis.take().unwrap();
                let playback = if status.success() && fs::metadata(clip.path()).is_ok_and(|meta| meta.len() > 44) {
                    self.remote.route("Emergency").play(clip.path())
                } else {
                    Err(io::Error::other(
                        "The neural voice could not render the announcement.",
                    ))
                };
                match playback {
                    Ok(child) => {
                        self.media = Some(child);
                        self.speech_clip = Some(clip);
                    }
                    Err(error) => {
                        self.speech = false;
                        self.error = match self.speak_system(&announcement) {
                            Ok(()) => format!("{error} Using the Windows voice."),
                            Err(fallback) => {
                                format!("{error} Could not start the Windows voice: {fallback}")
                            }
                        };
                    }
                }
            }
            Err(error) => {
                self.stop();
                self.error = error.to_string();
            }
        }
    }

    pub(crate) fn tick_drills(&mut self, now: chrono::NaiveDateTime, allow_start: bool) {
        if let Some((until, _)) = &self.drill_alarm {
            if Instant::now() >= *until {
                let (_, announcement) = self.drill_alarm.take().unwrap();
                let result = self.speak_drill(&announcement);
                self.status(result);
            }
        }
        if self.drill_checked.is_some_and(|checked| checked.elapsed() < Duration::from_secs(1)) {
            return;
        }
        self.drill_checked = Some(Instant::now());
        match self.drill_store.tick(now, allow_start && !self.alarming) {
            Ok((drills, next)) => {
                self.drills = drills;
                if let Some(drill) = next {
                    let announcement = drill.announcement(&self.prefs);
                    self.stop();
                    match self.play_alarm() {
                        Ok(()) => {
                            self.alarming = true;
                            self.drill_alarm = Some((Instant::now() + Duration::from_secs(drill.seconds), announcement));
                        }
                        Err(error) => {
                            let _ = self.speak_drill(&announcement);
                            self.error = format!("Could not play the drill alarm. {error}");
                        }
                    }
                }
            }
            Err(error) => self.error = format!("Could not read the drill schedule. {error}"),
        }
    }

    fn speak_drill(&mut self, announcement: &preferences::Announcement) -> io::Result<()> {
        if announcement.message.is_empty() {
            self.stop();
            return Ok(());
        }
        let model = self.prefs.voice_model.clone();
        self.speak(announcement, model.as_deref())
    }

    pub(crate) fn playback_warning(&self) -> Option<&str> {
        (!self.error.is_empty()).then_some(&self.error)
    }

    pub(crate) fn has_pending_drills(&self, now: chrono::NaiveDateTime) -> bool {
        self.drills.iter().any(|drill| !drill.started && drill.at >= now) || self.drill_alarm.is_some()
    }

    pub(crate) fn playback_tick(&mut self) {
        if let Some(message)=self.redback.poll(){self.error=message;}
        self.poll_manual_bell();
        self.speech_tick();
        let Some(child) = &mut self.media else { return };
        let failure = match child.try_wait() {
            Ok(None) => return,
            Ok(Some(status)) if status.success() => {
                self.media = None;
                if self.alarming {
                    if let Err(error) = self.play_alarm() {
                        self.playback_failed(error.to_string());
                    }
                } else if self.speech {
                    self.speech = false;
                    self.speech_clip = None;
                } else {
                    self.next_track();
                }
                return;
            }
            Ok(Some(_)) => "Playback failed. Check the audio device and Windows playback tools.".into(),
            Err(error) => error.to_string(),
        };
        self.playback_failed(failure);
    }

    fn playback_failed(&mut self, message: String) {
        let announcement = self.drill_alarm.take().map(|(_, announcement)| announcement);
        self.stop();
        if let Some(announcement) = announcement {
            let _ = self.speak_drill(&announcement);
        }
        self.error = message;
    }

    fn status(&mut self, result: io::Result<()>) {
        self.error = result.err().map(|e| e.to_string()).unwrap_or_default();
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Desk {
    pub(crate) fn sync_shared_settings(&mut self) {
        if !self.headless && !self.service.running && self.shared_checked.is_none() {
            return;
        }
        if self.shared_checked.is_some_and(|check| check.elapsed() < Duration::from_secs(1)) {
            return;
        }
        self.shared_checked = Some(Instant::now());
        match service::load_schedule(&self.path) {
            Ok(mut saved) => {
                if saved.text() != self.schedule.text() {
                    self.schedule = saved;
                    self.editor = None;
                }
                self.allow_save = true;
            }
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                self.schedule.active = false;
                self.allow_save = false;
                self.notice = Some((format!("Could not read the shared schedule. {error}"), true));
            }
            _ => {}
        }
        if let Ok(prefs) = Preferences::load(&self.console.path) {
            let restart = prefs.port != self.console.prefs.port
                || prefs.all_network_access != self.console.prefs.all_network_access
                || prefs.password != self.console.prefs.password;
            if self.console.port == self.console.prefs.port.to_string() {
                self.console.port = prefs.port.to_string();
            }
            self.console.remote.configure(&prefs.clients, &prefs.barix, &prefs.barix_config);
        *self.console.remote.qsys.lock().unwrap()=prefs.qsys.clone();
            self.console.prefs = prefs;
            if restart {
                self.console.restart_browser();
            }
        }
        if !self.headless && !self.service.running {
            self.shared_checked = None;
        }
    }

    fn owns_browser(&self) -> bool {
        self.headless || (!self.service.running && !self.service.busy())
    }

    fn mark_terms(&mut self,state:usize)->io::Result<()> {
        let mut prefs=self.console.prefs.clone();
        prefs.term_state=state;
        prefs.term_year=chrono::Datelike::year(&self.now);
        self.console.apply(prefs)
    }
    fn annual_terms(&mut self){
        let year=chrono::Datelike::year(&self.now);
        let state=self.console.prefs.term_state.min(8);
        if self.console.prefs.term_year==year || self.capture.is_some() || !self.allow_save ||
            (!self.headless && (self.service.running || self.service.busy())) {
            self.console.annual=None;return
        }
        if let Some((region,y,rx))=&self.console.annual {
            if (*region,*y)!=(state,year){self.console.annual=None;self.console.retry_terms=None;return}
            let result=match rx.try_recv(){
                Ok(result)=>result,
                Err(mpsc::TryRecvError::Empty)=>return,
                Err(_)=>Err(io::Error::other("Calendar download interrupted"))
            };
            self.console.annual=None;
            let result=result.and_then(|rows|{
                let mut revised=self.schedule.clone();
                revised.set_calendar(&rows,&self.schedule.calendar_text().1).map_err(io::Error::other)?;
                self.save_web_schedule(revised)?;
                self.mark_terms(state)
            });
            if let Err(err)=result{self.notice=Some((format!("{err} Retrying in one hour."),true));}
        }else if self.console.retry_terms.is_none_or(|t|t.elapsed().as_secs()>=3600){
            self.console.retry_terms=Some(Instant::now());
            self.console.annual=Some((state,year,crate::victoria_terms::fetch(state)));
        }
    }
    pub(crate) fn console_tick(&mut self) {
        self.annual_terms();
        self.av.tick();
        self.phone.tick();
        self.console.poll_kokoro_install();
        self.console.microphone_tick();
        self.console.tick_drills(self.now.naive_local(), self.headless || !self.service.running);
        if self.headless || !self.service.running {
            let prefs = &self.console.prefs;
            let drills: Vec<_> = self.console.drills.iter()
                .filter(|drill| !drill.started && drill.at >= self.now.naive_local())
                .map(|drill| drill.announcement(prefs)).collect();
            self.console.prepared_voices.tick(prefs.announcements.iter().chain(&drills));
        }
        if self.console.ip_checked_at.elapsed() >= Duration::from_secs(10) {
            let address = browser::lan_address().ok();
            let addresses = browser::network_addresses().unwrap_or_default();
            if self.console.prefs.all_network_access
                && (self.console.local_ip != address || self.console.network_ips != addresses)
            {
                self.console.restart_browser();
            }
            self.console.network_ips = addresses;
            self.console.local_ip = address;
            self.console.ip_checked_at = Instant::now();
        }
        if self.owns_browser() {
            self.console.browser_tick();
        } else if self.console.browser.is_some() {
            self.console.restart_browser();
        }

        let requests: Vec<_> = self.console.actions.try_iter().collect();
        let mut replies = Vec::with_capacity(requests.len());
        let mut refresh_page = false;
        for request in requests {
            if let browser::Action::Av(key,body)=&request.action{
                let result=self.av.api(key,body,&self.schedule).map(Some).map_err(|e|e.to_string());
                let _=request.reply.send(result);
                continue;
            }
            if let browser::Action::FillTermDates(ref fields)=request.action {
                let pending = crate::victoria_terms::fetch(field(fields,"region").parse::<usize>().unwrap_or(self.console.prefs.term_state).min(8));
                std::thread::spawn(move || {
                    let result = pending.recv().map_err(io::Error::other)
                        .and_then(|result| result)
                        .and_then(|dates| serde_json::to_string(&dates).map_err(io::Error::other))
                        .map(Some).map_err(|error| error.to_string());
                    let _ = request.reply.send(result);
                });
                continue;
            }
            refresh_page |= !matches!(
                request.action,
                browser::Action::LiveAudio { .. } | browser::Action::RingStatus
            );
            let result = self
                .web_action(request.action)
                .map_err(|error| error.to_string());
            replies.push((request.reply, result));
        }
        if self.console.browser.is_some()
            && (refresh_page
                || self
                    .console
                    .browser_rendered
                    .is_none_or(|time| time.elapsed() >= Duration::from_secs(1)))
        {
            self.render_browser();
        }
        for (reply, result) in replies {
            let _ = reply.send(result);
        }
    }

    pub(crate) fn scheduled_music_tick(&mut self) {
        let window = if self.headless || !(self.service.running || self.service.busy()) {
            self.schedule.music_window(self.now.naive_local())
        } else {
            None
        };
        if let Some(MusicRun::Scheduled(end, source)) = &self.console.music_run {
            if !window.as_ref().is_some_and(|(next, track)| next == end && track == source) {
                self.console.interrupt_music();
            }
        }
        if self.console.last_music_window != window && !self.audio.busy()
            && self.console.manual_bell.is_none()
            && !self.console.alarming && !self.console.speech
            && self.console.microphone.is_none() && !self.console.web_microphone.active()
        {
            if let Some((end, source)) = &window {
                self.console.interrupt_music();
                self.console.error.clear();
                self.console.music_run = Some(MusicRun::Scheduled(*end, source.clone()));
                self.console.next_track();
            }
            self.console.last_music_window = window;
        }
        self.console.playback_tick();
    }

    fn render_browser(&mut self) {
        let status = if self.console.error.is_empty() {
            self.notice
                .as_ref()
                .map(|(message, error)| (message.as_str(), *error))
        } else {
            Some((self.console.error.as_str(), true))
        };
        let bell_sounds = self.bell_sounds();
        let music_files = playlist_folder_tracks(&self.console.library.music).unwrap_or_default();
        let dashboard = crate::browser_view::Dashboard {
            drills: &self.console.drills,
            melo_available: crate::voice::melo_folder().is_some(),
            kokoro_available: crate::voice::kokoro_folder().is_some(),
            kokoro_installing: self.console.kokoro_install.is_some(),
            kokoro_error: self.console.kokoro_install_error.as_deref(),
            bell_sounds: &bell_sounds,
            music_files: &music_files,
            schedule: &self.schedule,
            preferences: &self.console.prefs,
            now: self.now,
            ip: self.console.local_ip,
            service: self.headless || self.service.running,
            music: self.console.media.is_some() && !self.console.alarming && !self.console.speech,
            alarm: self.console.alarming,
            ringing: self.console.manual_bell.is_some(),
            voice_preparing: self.console.prepared_voices.status(),
            status,
        };
        *self.console.page.lock().unwrap() = self.phone.web(dashboard.render());
        self.console.browser_rendered = Some(Instant::now());
    }

    fn web_action(&mut self, action: browser::Action) -> io::Result<Option<String>> {
        use browser::Action;
        let today = self.now.date_naive();
        match action {
            Action::Av(..)=>unreachable!(),
            Action::FillTermDates(_) => unreachable!("term dates are fetched outside the playback loop"),
            Action::StopService => {
                if !self.headless {
                    return Err(io::Error::other("The background service is not running."));
                }
                service::prepare_web_stop()?;
                self.stop_service_requested = Some(Instant::now());
            }
            Action::Ring => self.console.start_manual_bell()?,
            Action::EndPhone => self.phone.stop_page(),
            Action::StopRing => self.console.manual_bell = None,
            Action::RingStatus => {
                self.console.poll_manual_bell();
                return Ok(Some(self.console.manual_bell.is_some().to_string()));
            }
            Action::SetRingNowSound(fields) => {
                let sound = web_sound(&self.console.library, &fields, None)?;
                if sound == Sound::Silent {
                    return Err(io::Error::other("Choose an audible bell sound."));
                }
                self.save_ring_now_sound(&sound)?;
            }
            Action::Pause | Action::Resume | Action::ShortDay | Action::RegularDay => {
                let mut revised = self.schedule.clone();
                match action {
                    Action::Pause => revised.active = false,
                    Action::Resume => revised.active = true,
                    Action::ShortDay => revised.short_date = Some(today),
                    _ => revised.short_date = None,
                }
                self.save_web_schedule(revised)?;
            }
            Action::Music => {
                if self.console.alarming || self.console.speech || self.console.microphone.is_some()
                    || self.console.web_microphone.active()
                {
                    return Err(io::Error::other(
                        "Stop the current announcement or alarm before playing music.",
                    ));
                }
                if self.console.media.is_some() {
                    self.console.stop();
                } else if self.console.prefs.tracks.is_empty() {
                    return Err(io::Error::other("Add a track to the music playlist first."));
                } else {
                    self.console.start_music();
                }
            }
            Action::Shuffle => {
                let mut prefs = self.console.prefs.clone();
                prefs.shuffle = !prefs.shuffle;
                self.console.apply(prefs)?;
            }
            Action::Alarm => {
                if self.console.alarming {
                    self.console.stop();
                } else {
                    self.console.stop();
                    self.console.play_alarm()?;
                    self.console.alarming = true;
                }
            }
            Action::Toggle(fields) => {
                let index = checked_bell(&self.schedule, &fields)?;
                let mut revised = self.schedule.clone();
                revised.bells[index].enabled = !revised.bells[index].enabled;
                self.save_web_schedule(revised)?;
                if self
                    .editor
                    .as_ref()
                    .is_some_and(|edit| edit.index == Some(index))
                {
                    self.editor = None;
                }
            }
            Action::SaveBell(fields) => {
                let index = if field(&fields, "index").is_empty() {
                    None
                } else {
                    Some(checked_bell(&self.schedule, &fields)?)
                };
                let existing = index.map(|i| &self.schedule.bells[i]);
                let name = field(&fields, "name").trim();
                if name.is_empty() || name.chars().count() > 80 || name.contains(['\n', '\r']) {
                    return Err(io::Error::other(
                        "Enter a bell name of up to 80 characters.",
                    ));
                }
                let minute = schedule::parse_time(field(&fields, "time"))
                    .ok_or_else(|| io::Error::other("Enter a time from 00:00 to 23:59."))?;
                let days = fields
                    .get("day")
                    .into_iter()
                    .flatten()
                    .filter_map(|day| day.parse::<u8>().ok())
                    .filter(|&day| day < 8)
                    .fold(0_u8, |mask, day| mask | (1 << day));
                if days == 0 {
                    return Err(io::Error::other("Select at least one day."));
                }
                let sound = web_sound(&self.console.library, &fields, existing)?;
                let mut bell = existing
                    .cloned()
                    .unwrap_or_else(|| Bell::example(("", 540, schedule::DEFAULT_SOUND)));
                bell.name = name.into();
                bell.minute = minute;
                bell.days = days;
                bell.sound = sound;
                bell.enabled = field(&fields, "enabled") == "1";
                if let Some(music) = web_before_music(&self.console.library, &fields, &bell)? {
                    if bell.before_music() != music {
                        bell.set_before_music(&music);
                    }
                }
                let mut revised = self.schedule.clone();
                if let Some(index) = index {
                    revised.bells[index] = bell;
                } else {
                    revised.bells.push(bell);
                }
                revised.sort();
                self.save_web_schedule(revised)?;
                self.editor = None;
            }
            Action::TestBell(fields) => {
                let existing = if field(&fields, "index").is_empty() {
                    None
                } else {
                    Some(&self.schedule.bells[checked_bell(&self.schedule, &fields)?])
                };
                let sound = web_sound(&self.console.library, &fields, existing)?;
                if sound != Sound::Silent {
                    self.preview(sound);
                }
            }
            Action::SetAllBellSounds(fields) => {
                let existing = if field(&fields, "index").is_empty() {
                    None
                } else {
                    Some(&self.schedule.bells[checked_bell(&self.schedule, &fields)?])
                };
                let sound = web_sound(&self.console.library, &fields, existing)?;
                self.set_all_bell_sounds(&sound)?;
                if let Some(edit) = &mut self.editor {
                    edit.bell.sound = sound;
                }
            }
            Action::DeleteBell(fields) => {
                let index = checked_bell(&self.schedule, &fields)?;
                let mut revised = self.schedule.clone();
                revised.bells.remove(index);
                self.save_web_schedule(revised)?;
                self.editor = None;
            }
            Action::Terms(fields) => {
                let rows = std::array::from_fn(|i| {
                    (
                        field(&fields, &format!("start{i}")).to_owned(),
                        field(&fields, &format!("end{i}")).to_owned(),
                    )
                });
                let mut revised = self.schedule.clone();
                revised
                    .set_calendar(&rows, field(&fields, "free"))
                    .map_err(io::Error::other)?;
                self.save_web_schedule(revised)?;
                self.mark_terms(field(&fields,"region").parse::<usize>().unwrap_or(self.console.prefs.term_state).min(8))?;
            }
            Action::RemoteAudio(fields) => {
                if fields.contains_key("qroute") {
                    let mut prefs = self.console.prefs.clone();
                    prefs.qsys.update_web(field(&fields,"qroute"),&fields,&self.schedule.bells)?;
                    self.console.apply(prefs)?;
                } else {
                let clients = field(&fields, "clients");
                if clients.len() > REMOTE_LIST_LIMIT {
                    return Err(io::Error::other(
                        "The remote audio client list is too long.",
                    ));
                }
                let mut prefs = self.console.prefs.clone();
                prefs.clients = remote_clients(clients)?;
                if fields.contains_key("barix") {
                    prefs.barix = barix_clients(field(&fields, "barix"))?;
                    prefs.barix_config.prune(&prefs.barix);
                }
                self.console.apply(prefs)?;
                }
                if matches!(self.console.settings, Some(SettingsPane::Remote(..))) {
                    self.console.settings = None;
                }
            }
            Action::RemoveTrack(fields) => {
                let path = field(&fields, "track").split_once(':')
                    .and_then(|(index, token)| {
                        let path = self.console.prefs.tracks.get(index.parse::<usize>().ok()?)?;
                        (token.parse::<u64>().ok()? == crate::browser_view::track_token(path))
                            .then(|| path.clone())
                    })
                    .ok_or_else(|| io::Error::other("Select a track from the current playlist."))?;
                self.console.remove_playlist_track(&path)?;
            }
            Action::InstallKokoro => self.console.start_kokoro_install(),
            Action::KokoroStatus => {
                return Ok(Some(serde_json::json!({
                    "available": crate::voice::kokoro_folder().is_some(),
                    "installing": self.console.kokoro_install.is_some(),
                    "error": self.console.kokoro_install_error,
                    "voices": [
                        (crate::voice::KOKORO_EMMA, VOICES[crate::voice::KOKORO_EMMA]),
                        (crate::voice::KOKORO_GEORGE, VOICES[crate::voice::KOKORO_GEORGE]),
                    ],
                }).to_string()));
            }
            Action::Announce(fields) => {
                let index = field(&fields, "index")
                    .parse::<usize>()
                    .ok()
                    .filter(|&i| i < self.console.prefs.announcements.len())
                    .ok_or_else(|| io::Error::other("Choose an announcement."))?;
                let announcement = self.console.prefs.announcements[index].clone();
                let model = self.console.prefs.voice_model.clone();
                if let Err(error) = self.console.speak(&announcement, model.as_deref()) {
                    if !self.console.speech {
                        return Err(error);
                    }
                    self.console.error = error.to_string();
                }
            }
            Action::Announcements(fields) => {
                let mut prefs = self.console.prefs.clone();
                if field(&fields, "revision").parse::<u64>().ok() != Some(prefs.announcement_revision()) {
                    return Err(io::Error::other("The emergency settings changed. Reopen them and try again."));
                }
                let names = fields.get("name").map(Vec::as_slice).unwrap_or_default();
                let messages = fields.get("message").map(Vec::as_slice).unwrap_or_default();
                let voices = fields.get("voice").map(Vec::as_slice).unwrap_or_default();
                if names.len() < prefs.announcements.len() || names.len() > preferences::MAX_ANNOUNCEMENTS
                    || names.len() != messages.len() || names.len() != voices.len()
                {
                    return Err(io::Error::other("Enter a name, message and voice for each announcement."));
                }
                let announcements = names.iter().zip(messages).zip(voices)
                    .map(|((label, message), voice)| {
                        Ok(preferences::Announcement {
                            label: label.clone(),
                            message: message.clone(),
                            voice: voice.parse().map_err(|_| io::Error::other("Choose a valid voice."))?,
                        })
                    }).collect::<io::Result<_>>()?;
                prefs.set_announcements(announcements)?;
                self.console.apply(prefs)?;
                self.notice = Some(("Emergency settings saved.".into(), false));
                self.console.draft = None;
                if self
                    .console
                    .picker
                    .as_ref()
                    .is_some_and(|picker| matches!(picker.kind, Picker::Alarm | Picker::Voice))
                {
                    self.console.picker = None;
                }
            }
            Action::ScheduleDrill(fields) => {
                let kind = field(&fields, "kind").parse().unwrap_or(usize::MAX);
                let drill = Drill::parse(kind, field(&fields, "date"), field(&fields, "time"),
                    field(&fields, "duration"), field(&fields, "message"), self.now.naive_local())?;
                let drill = if fields.contains_key("spoken") {
                    drill.with_spoken_message(field(&fields, "spoken"))?
                } else {
                    drill
                };
                let original = if field(&fields, "original").is_empty() {
                    None
                } else {
                    Some((field(&fields, "original").parse().map_err(io::Error::other)?,
                        field(&fields, "revision").parse().map_err(io::Error::other)?))
                };
                self.save_drill(drill, original)?;
            }
            Action::CancelDrill(fields) => {
                let at = field(&fields, "at").parse().map_err(io::Error::other)?;
                self.console.drill_store.remove(at)?;
                self.console.drills = self.console.drill_store.list()?;
                self.notice = Some(("Drill removed from the schedule.".into(), false));
            }
            Action::ExportSettings => {
                let archive = self.export_settings()?;
                return serde_json::to_string(&archive).map(Some).map_err(io::Error::other);
            }
            Action::ImportSettings(data) => {
                let archive = serde_json::from_slice(&data).map_err(io::Error::other)?;
                self.import_settings(archive, false)?;
            }
            Action::Upload { name, data } => self.console.add_browser_track(&name, &data)?,
            Action::UploadBellSound { name, data } => {
                let name = std::ffi::OsStr::new(&name);
                check_bell_audio(Path::new(name))?;
                let path = library::store(&self.console.library.bells, name, data.as_slice())?;
                return Ok(Some(file_label(&path).into_owned()));
            }
            Action::UploadBeforeMusic { name, data } => {
                let name = std::ffi::OsStr::new(&name);
                check_bell_audio(Path::new(name))?;
                let path = library::store_new(&self.console.library.music, name, data.as_slice())?;
                return Ok(Some(file_label(&path).into_owned()));
            }
            Action::LiveStart(owner) => {
                if self.console.browser.is_none() {
                    return Err(io::Error::other("Browser access was turned off."));
                }
                if self.console.alarming || self.console.speech || self.console.microphone.is_some()
                    || self.console.web_microphone.active()
                {
                    return Err(io::Error::other("An announcement or alarm is already playing."));
                }
                self.console.stop();
                self.console.microphone_warning = None;
                self.console.web_microphone.start(owner, &self.console.remote.route("Microphone"))?;
            }
            Action::LiveAudio { owner, pcm } => {
                let was_live = self.console.web_microphone.active();
                if let Err(error) = self.console.web_microphone.audio(&owner, pcm) {
                    if was_live && !self.console.web_microphone.active() {
                        self.console.microphone_warning = Some(error.to_string());
                    }
                    return Err(error);
                }
            }
            Action::LiveStop(owner) => self.console.web_microphone.stop_from_browser(&owner),
        }
        Ok(None)
    }

    pub(crate) fn set_all_bell_sounds(&mut self, sound: &Sound) -> io::Result<()> {
        let mut schedule = self.schedule.clone();
        schedule.set_all_sounds(sound);
        self.save_web_schedule(schedule)?;
        self.notice = Some(("Sound applied to all bells.".into(), false));
        Ok(())
    }

    pub(crate) fn bell_sounds(&self) -> Vec<PathBuf> {
        let mut paths: Vec<_> = fs::read_dir(&self.console.library.bells)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
            .map(|entry| entry.path())
            .filter(|path| is_playlist_audio(path))
            .collect();
        paths.sort();
        paths
    }

    pub(crate) fn before_music_controls(&mut self, ui: &mut Ui, edit: &mut Editor) {
        use schedule::MusicSource;
        ui.label("Music before the bell");
        ui.horizontal_wrapped(|ui| {
            let source = &mut edit.music.source;
            egui::ComboBox::from_id_salt("before-music-source")
                .selected_text(source.label())
                .show_ui(ui, |ui| {
                    let file = match source {
                        MusicSource::File(path) => path.clone(),
                        _ => PathBuf::new(),
                    };
                    ui.selectable_value(source, MusicSource::Off, "Off");
                    ui.selectable_value(source, MusicSource::Playlist, "Playlist");
                    ui.selectable_value(source, MusicSource::File(file), "Specific file");
                });
            if *source != MusicSource::Off {
                let label = ui.label("Minutes before the bell");
                ui.add(egui::TextEdit::singleline(&mut edit.music_minutes).desired_width(50.0).char_limit(3))
                    .labelled_by(label.id);
            }
        });
        if let MusicSource::File(path) = &mut edit.music.source {
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::from_id_salt("before-music-file")
                    .selected_text(if path.as_os_str().is_empty() { "Choose audio".into() } else { file_label(path) })
                    .show_ui(ui, |ui| {
                        for candidate in playlist_folder_tracks(&self.console.library.music).unwrap_or_default() {
                            let label = file_label(&candidate).into_owned();
                            ui.selectable_value(path, candidate, label);
                        }
                    });
                if ui.button("Browse").clicked() {
                    self.console.choose(Picker::BeforeMusic, "Browse for music before the bell");
                }
            });
        }
    }

    fn save_web_schedule(&mut self, mut schedule: Schedule) -> io::Result<()> {
        if !self.allow_save {
            return Err(io::Error::other(
                "The saved schedule could not be read. Import a valid schedule in the desktop app.",
            ));
        }
        schedule.save(&self.path)?;
        self.schedule = schedule;
        self.notice = None;
        Ok(())
    }

    pub(crate) fn open_bell_settings(&mut self) {
        self.console.settings = Some(SettingsPane::Bell(self.console.prefs.ring_now_sound()));
        self.console.error.clear();
    }

    fn save_ring_now_sound(&mut self, sound: &Sound) -> io::Result<()> {
        let mut prefs = self.console.prefs.clone();
        prefs.ring_now = sound.encode();
        self.console.apply(prefs)?;
        self.notice = Some(("Ring bell now sound saved.".into(), false));
        Ok(())
    }

    pub(crate) fn browse_bell_sound(&mut self) {
        self.console
            .choose(Picker::BellSound, "Browse for a bell sound");
    }

    fn picked(&mut self, kind: Picker, path: PathBuf) {
        if !matches!(kind, Picker::Export) && !path.is_file() {
            self.console.error = "Choose an existing file.".into();
            return;
        }
        let result = match kind {
            Picker::Phone(choice) => { self.phone.picked(choice,path); Ok(()) }
            Picker::Track => self.console.add_playlist_tracks([path]).map(|_| ()),
            Picker::BeforeMusic => {
                if let Some(editor) = &mut self.editor {
                    check_bell_audio(&path)
                        .and_then(|()| library::copy_file(&self.console.library.music, &path))
                        .map(|stored| editor.music.source = schedule::MusicSource::File(stored))
                } else {
                    Err(io::Error::other("Open a bell before choosing music."))
                }
            }
            Picker::RingNowSound => {
                copy_bell_sound(&self.console.library, &path).map(|sound| {
                    if let Some(SettingsPane::Bell(selected)) = &mut self.console.settings {
                        *selected = sound;
                    }
                })
            }
            Picker::BellSound => {
                if let Some(editor) = &mut self.editor {
                    copy_bell_sound(&self.console.library, &path).map(|sound| {
                        editor.bell.sound = sound;
                    })
                } else {
                    Err(io::Error::other("Open a bell before choosing its sound."))
                }
            }
            Picker::Alarm => library::copy_file(&self.console.library.bells, &path).map(|stored| {
                if let Some(draft) = &mut self.console.draft {
                    draft.alarm = Some(stored);
                }
            }),
            Picker::Voice => validate_model(&path).map(|()| {
                if let Some(draft) = &mut self.console.draft {
                    draft.voice_model = Some(path);
                }
            }),
            Picker::Export => self.export_settings().and_then(|backup| {
                let parent = path.parent().unwrap_or_else(|| Path::new("."));
                let mut file = tempfile::NamedTempFile::new_in(parent)?;
                serde_json::to_writer(&mut file, &backup).map_err(io::Error::other)?;
                file.as_file().sync_all()?;
                file.persist(&path)?;
                self.notice = Some(("Settings exported.".into(), false));
                Ok(())
            }),
            Picker::Import => (|| {
                let file = fs::File::open(path)?;
                if file.metadata()?.len() > backup::JSON_LIMIT as u64 {
                    return Err(io::Error::other("The JSON backup is too large."));
                }
                let backup = serde_json::from_reader(io::BufReader::new(file)).map_err(io::Error::other)?;
                self.import_settings(backup, true)
            })(),
        };
        if result.is_ok() {
            self.console.picker = None;
        }
        self.console.status(result);
    }

    fn export_settings(&self) -> io::Result<Backup> {
        Backup::export(&self.schedule, &self.console.prefs, self.console.drill_store.list()?)
    }

    fn import_settings(&mut self, backup: Backup, allow_local_paths: bool) -> io::Result<()> {
        let (mut schedule, mut prefs, drills) = backup.import(&self.console.library, allow_local_paths)?;
        prefs.password = self.console.prefs.password.clone();
        prefs.qsys = self.console.prefs.qsys.clone();
        prefs.redback = self.console.prefs.redback.clone();
        let restart = prefs.port != self.console.prefs.port
            || prefs.all_network_access != self.console.prefs.all_network_access;
        let previous_schedule = read_optional(&self.path)?;
        let previous_prefs = read_optional(&self.console.path)?;
        schedule.save(&self.path)?;
        let result = prefs.save(&self.console.path).and_then(|()| {
            if let Some(drills) = drills.clone() {
                self.console.drill_store.replace(drills)?;
            }
            Ok(())
        });
        if let Err(error) = result {
            let restore_schedule = restore_file(&self.path, previous_schedule);
            let restore_prefs = restore_file(&self.console.path, previous_prefs);
            restore_schedule.and(restore_prefs).map_err(|restore| io::Error::other(
                format!("Import failed. {error} Could not restore the previous settings. {restore}")
            ))?;
            return Err(error);
        }
        self.schedule = schedule;
        self.allow_save = true;
        self.editor = None;
        self.console.settings = None;
        self.console.draft = None;
        self.console.drill_form = None;
        self.console.stop();
        self.console.track = None;
        if let Some(drills) = drills {
            self.console.drills = drills;
        }
        self.console.remote.configure(&prefs.clients, &prefs.barix, &prefs.barix_config);
        *self.console.remote.qsys.lock().unwrap()=prefs.qsys.clone();
        self.console.port = prefs.port.to_string();
        self.console.prefs = prefs;
        if restart {
            self.console.restart_browser();
        }
        self.notice = Some(("Settings imported.".into(), false));
        Ok(())
    }

    fn browser_qr_url(&self) -> Option<String> {
        if let Some(browser) = &self.console.browser {
            return Some(format!("{}/", browser.1));
        }
        if self.confirm_service.is_some() || ((self.capture.is_some() || self.service.running) && self.console.prefs.password.is_some()) {
            let prefs = &self.console.prefs;
            let (scheme, address) = if prefs.all_network_access {
                ("https", self.console.local_ip?)
            } else {
                ("http", Ipv4Addr::LOCALHOST)
            };
            let endpoint = browser::browser_origin(scheme, (address, prefs.port).into());
            return Some(format!("{endpoint}/"));
        }
        None
    }

    fn update_header_qr(&mut self, ctx: &egui::Context, url: Option<&str>) {
        if self.header_qr.as_ref().map(|(url, _)| url.as_str()) == url {
            return;
        }
        self.header_qr = url.and_then(|url| {
            let code = crate::browser_qr::BrowserQr::encode(url)?;
            let size = crate::browser_qr::IMAGE_SIZE;
            let pixels = (0..size).flat_map(|y| (0..size).map(move |x| (x, y)))
                .map(|(x, y)| if code.dark(x, y) { Color32::BLACK } else { Color32::WHITE })
                .collect();
            let texture = ctx.load_texture("Browser access QR code",
                egui::ColorImage::new([size, size], pixels), egui::TextureOptions::NEAREST);
            Some((url.to_owned(), texture))
        });
    }

    pub(crate) fn dashboard(&mut self, ui: &mut Ui) {
        if self.av.open {self.av.ui(ui,&self.console.prefs.qsys);return;}
        let editing = self.editor.is_some()
            || self.console.settings.is_some()
            || self.console.draft.is_some()
            || self.console.picker.is_some();
        let today = self.now.date_naive();
        let next = self
            .schedule
            .next(today, minute(&self.now))
            .map(|(b, d)| {
                format!(
                    "Next bell   {}   ·   {}   {}",
                    b.name,
                    d.format("%-d %b %Y"),
                    schedule::time_text(b.minute)
                )
            })
            .unwrap_or_else(|| "No upcoming bells".into());
        let qr_url = self.browser_qr_url();
        self.update_header_qr(ui.ctx(), qr_url.as_deref());
        if let Some(start)=self.confirm_service {
            let action=if start {"Start service"}else{"Stop service"};
            egui::Modal::new(egui::Id::unique("service-confirm")).show(ui.ctx(), |ui|{
                ui.set_width(380.);
                ui.heading(format!("{action}?"));
                ui.label(if start {"Windows will run the schedule at boot, even before sign-in. Approve the administrator prompt to install the service."}else{"Automatic startup will be disabled. Keep the desktop open to continue scheduling."});
                if let Some((url,texture))=&self.header_qr {
                    ui.vertical_centered(|ui|{
                        ui.image((texture.id(),Vec2::splat(196.)));
                        ui.label(url);
                    });
                    if self.console.prefs.password.is_none(){ui.label("Set a browser password to activate this address.");}
                    if !self.console.prefs.all_network_access {ui.label("Local access only. Enable network access to scan from a phone.");}
                }else{ui.label("Set a browser password and enable network access to get a phone QR code.");}
                ui.horizontal(|ui|{
                    if ui.button("Cancel").clicked(){self.confirm_service=None;}
                    if ui.button(action).clicked(){
                        self.confirm_service=None;
                        if start!=self.service.running {
                            self.console.restart_browser();
                            self.service.toggle(self.path.clone());
                        }
                    }
                });
            });
        }
        card(TEAL, 14).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                let qr_width = if self.header_qr.is_some() { 84.0 + ui.spacing().item_spacing.x } else { 0.0 };
                let content_width = ui.available_width() - qr_width;
                ui.allocate_ui_with_layout(Vec2::new(content_width, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(content_width);
                    ui.horizontal(|ui| {
                        ui.image((self.header_icon.id(), Vec2::splat(35.0)));
                        ui.label(text("Bell Scheduler", 25.0, WHITE).strong());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.with_layout(Layout::top_down(Align::Max), |ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.label(
                                    text(
                                        self.now.format("%-d %b %Y   %H:%M:%S").to_string(),
                                        20.0,
                                        WHITE,
                                    )
                                    .strong(),
                                );
                                let ip = browser::local_address_label(
                                    self.console.local_ip,
                                    self.console.prefs.port,
                                );
                                ui.label(text(ip, 13.0, Color32::from_rgb(186, 220, 220)));
                            });
                        });
                    });
                    ui.horizontal(|ui| {
                        ui.label(text(next, 14.0, Color32::from_rgb(186, 220, 220)));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add_enabled(
                                    !editing,
                                    button(
                                        if self.console.help {
                                            "Close help"
                                        } else {
                                            "Help"
                                        },
                                        Color32::from_rgb(38, 79, 85),
                                        WHITE,
                                    ),
                                )
                                .clicked()
                            {
                                self.console.help = !self.console.help;
                                self.console.settings = None;
                                self.console.picker = None;
                                self.editor = None;
                            }
                            let current = match &self.console.settings {
                                Some(SettingsPane::Remote(_, _, _, tab, ..)) => Some(*tab),
                                _ => None,
                            };
                            let mut selected = current;
                            ui.add_enabled_ui(!editing || current.is_some(), |ui| {
                                egui::ComboBox::from_id_salt("remote-output")
                                    .width(176.0)
                                    .selected_text(match current {
                                        None => "Remote audio",
                                        Some(RemoteTab::Windows) => "Windows",
                                        Some(RemoteTab::Barix) => "Barix",
                                        Some(RemoteTab::Qsys) => "Q-SYS",
                                        Some(RemoteTab::Redback) => "REDBACK",
                                    })
                                    .show_ui(ui, |ui| {
                                        for (tab, title) in [
                                            (RemoteTab::Windows, "Windows"),
                                            (RemoteTab::Barix, "Barix"),
                                            (RemoteTab::Qsys, "Q-SYS"),
                                            (RemoteTab::Redback, "REDBACK"),
                                        ] {
                                            ui.selectable_value(&mut selected, Some(tab), title);
                                        }
                                    });
                            });
                            if let Some(choice) = selected.filter(|_| selected != current) {
                                if let Some(SettingsPane::Remote(_, _, _, tab, ..)) = &mut self.console.settings {
                                    *tab = choice;
                                } else {
                                    let list = |addresses: &[SocketAddr]| addresses.iter()
                                        .map(ToString::to_string).collect::<Vec<_>>().join("\n");
                                    let prefs = &self.console.prefs;
                                    self.console.settings = Some(SettingsPane::Remote(
                                        list(&prefs.clients), list(&prefs.barix), prefs.qsys.clone(), choice,prefs.barix_config.clone(),Default::default(),prefs.redback.clone(),
                                    ));
                                    self.console.help = false;
                                    self.console.error.clear();
                                }
                            }
                        });
                    });
                });
                if let Some((url, texture)) = &self.header_qr {
                    ui.image((texture.id(), Vec2::splat(84.0)))
                        .on_hover_text(format!("Scan to open the web interface
{url}"));
                }
            });
        });
        panel(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(!editing, button("Term dates", PAPER, INK))
                    .clicked()
                {
                    let (rows, free) = self.schedule.calendar_text();
                    self.console.region=self.console.prefs.term_state.min(8);
                    self.console.settings = Some(SettingsPane::Terms(rows, free));
                    self.console.picker = None;
                    self.console.error.clear();
                }
                if ui
                    .checkbox(&mut self.schedule.active, "Schedule active")
                    .on_hover_text(if self.service.running {
                        "The background service manages scheduled bells and power protection."
                    } else {
                        self.power.status()
                    })
                    .changed()
                {
                    self.persist();
                    if self.capture.is_none() {
                        self.power
                            .update(self.schedule.active && !self.service.running);
                    }
                }
                let mut short = self.schedule.short_date == Some(today);
                if ui.checkbox(&mut short, "Use Short Day today").changed() {
                    self.schedule.short_date = short.then_some(today);
                    self.persist();
                }
                if ui.button("Minimise to tray").clicked() && self.capture.is_none(){
                    self.console.status(crate::scm::tray());
                }
                let mic_width = 184.0;
                let centered_x = ui.max_rect().center().x - mic_width / 2.0;
                let reserved_for_bell_and_music = 255.0;
                let start = centered_x.min(ui.max_rect().right() - reserved_for_bell_and_music - mic_width);
                ui.add_space((start - ui.next_widget_position().x).max(0.0));
                self.live_announcement_button(ui, mic_width);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let ringing = self.console.manual_bell.is_some();
                    let bell_label = if ringing { "Stop bell ringing" } else { "Ring bell now" };
                    if ui.add(button(bell_label, if ringing { ERROR } else { GREEN }, WHITE)).clicked() && self.capture.is_none() {
                        if ringing {
                            self.console.manual_bell = None;
                        } else {
                            let result = self.console.start_manual_bell();
                            self.console.status(result);
                        }
                    }
                    let playing = self.console.media.is_some()
                        && !self.console.alarming
                        && !self.console.speech;
                    let can_play_music = self.console.microphone.is_none()
                        && !self.console.web_microphone.active()
                        && !self.console.prefs.tracks.is_empty()
                        && !self.console.alarming
                        && !self.console.speech;
                    if ui
                        .add_enabled(
                            playing || can_play_music,
                            button(
                                if playing {
                                    "Stop music"
                                } else {
                                    "Play music now"
                                },
                                PAPER,
                                INK,
                            ),
                        )
                        .clicked()
                    {
                        if playing {
                            self.console.stop();
                        } else {
                            self.console.start_music();
                        }
                    }
                });
            });
            if let Some(warning) = &self.console.microphone_warning {
                ui.colored_label(ERROR, warning);
            } else if self.console.web_microphone.active() {
                ui.label(text("Browser microphone live", 13.0, MUTED));
            } else if self.console.microphone.is_some() {
                let status = if self.console.microphone_live { "Microphone live" } else { "Connecting to microphone…" };
                ui.label(text(status, 13.0, MUTED));
            }
            if self.service.running {
                ui.label(text("Service running", 13.0, MUTED));
            }
        });
        let left = (ui.available_width() - 12.0) * 0.56;
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(Vec2::new(left, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(left);
                panel(ui, |ui| {
                    ui.set_min_height(329.0);
                    self.workspace(ui);
                });
            });
            ui.vertical(|ui| {
                panel(ui, |ui| {
                    ui.set_min_height(329.0);
                    self.emergency(ui, !editing);
                });
            });
        });
        panel(ui, |ui| self.browser_panel(ui, !editing));
        if !editing && !self.console.error.is_empty() {
            ui.colored_label(ERROR, &self.console.error);
        }
        if let Some(message) = self.power.warning() {
            ui.colored_label(ERROR, message);
        }
        if let Some((message, bad)) = &self.notice {
            ui.colored_label(if *bad { ERROR } else { MUTED }, message);
        }
    }

    pub(crate) fn about_footer(&mut self, ui: &mut Ui) {
        if self.console.about_open {
            ui.with_layout(Layout::top_down(Align::Max), |ui| {
                ui.label(text("About Bell Scheduler", 17.0, INK).strong());
                ui.hyperlink_to(branding::LICENCE, branding::LICENCE_URL);
                ui.hyperlink_to(branding::CONTACT, branding::CONTACT_URL);
            });
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let label = if self.console.about_open { "Close About" } else { "About" };
            if ui.link(label).clicked() {
                self.console.about_open = !self.console.about_open;
                ui.ctx().request_repaint();
            }
        });
    }

    fn workspace(&mut self, ui: &mut Ui) {
        let editing = if self.console.picker.as_ref()
            .is_some_and(|picker| !matches!(picker.kind, Picker::Alarm | Picker::Voice))
        {
            self.file_picker(ui);
            true
        } else if self.console.settings.is_some() {
            self.settings_pane(ui);
            true
        } else if self.editor.is_some() {
            self.bell_editor(ui);
            true
        } else {
            if self.console.help {
                self.guide(ui);
            } else {
                self.table(ui);
                self.playlist(ui);
            }
            false
        };
        if editing && !self.console.error.is_empty() {
            ui.colored_label(ERROR, &self.console.error);
        }
    }

    fn playlist(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(text("Music playlist", 16.0, INK).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let mut shuffle = self.console.prefs.shuffle;
                if ui.checkbox(&mut shuffle, "Shuffle playlist").changed() {
                    let mut prefs = self.console.prefs.clone();
                    prefs.shuffle = shuffle;
                    let result = self.console.apply(prefs);
                    self.console.status(result);
                }
            });
        });
        ui.horizontal_top(|ui| {
            let space = ui.available_width() - 119.0;
            card(PAPER, 5).show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(space - 10.0);
                    ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
                    egui::ScrollArea::vertical()
                        .id_salt("playlist")
                        .auto_shrink([false, false])
                        .max_height(50.0)
                        .show(ui, |ui| {
                            ui.set_min_height(46.0);
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.spacing_mut().button_padding.y = 2.0;
                            if self.console.prefs.tracks.is_empty() {
                                ui.label(text(
                                    "Browse to add songs or a folder of music.",
                                    13.0,
                                    MUTED,
                                ));
                            }
                            for path in &self.console.prefs.tracks {
                                let name = path
                                    .file_name()
                                    .unwrap_or(path.as_os_str())
                                    .to_string_lossy();
                                let row = egui::Button::selectable(
                                    self.console.track.as_ref() == Some(path),
                                    name.as_ref(),
                                )
                                .right_text("")
                                .truncate();
                                if ui.push_id(path, |ui| {
                                    ui.add_sized([ui.available_width(), 19.0], row)
                                }).inner.clicked() {
                                    self.console.track = Some(path.clone());
                                }
                            }
                        });
                });
            });
            ui.vertical(|ui| {
                if ui
                    .add_sized([106.0, 25.0], button("Browse", PAPER, INK))
                    .clicked()
                {
                    self.console
                        .choose(Picker::Track, "Browse for playlist audio");
                }
                if ui
                    .add_enabled(
                        self.console.track.is_some(),
                        button("Remove track", PAPER, INK),
                    )
                    .clicked()
                {
                    if let Some(path) = self.console.track.clone() {
                        let result = self.console.remove_playlist_track(&path);
                        if let Err(error) = result {
                            self.notice = Some((format!("Could not remove the track. {error}"), true));
                        } else {
                            self.notice = Some(("Track removed from the playlist.".into(), false));
                        }
                    }
                }
            });
        });
    }

    fn guide(&mut self, ui: &mut Ui) {
        let topics = [
            "Getting started",
            "Term dates and Short Day",
            "Music and emergency audio",
            "Remote and browser access",
        ];
        ui.horizontal(|ui| {
            ui.label(text("User guide", 18.0, INK).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                egui::ComboBox::from_id_salt("guide-topic")
                    .selected_text(topics[self.console.topic])
                    .show_ui(ui, |ui| {
                        for (i, title) in topics.iter().enumerate() {
                            ui.selectable_value(&mut self.console.topic, i, *title);
                        }
                    });
            });
        });
        let paragraphs = [
            "Choose New bell, enter a name and a time in 24-hour format, then choose the days and sound. Use Test bell to preview it, then save. Double-click a row to edit it. Use Start service to ring scheduled bells even when the window is closed.",
            "Use Term dates to limit ringing to school terms and exclude student-free days. A term’s last day uses the Short Day pattern. Use Short Day today applies that pattern until midnight.",
            "Use Browse to add individual songs or all the audio files in the open folder. Shuffle changes their playback order. Emergency settings let you choose the alarm and add or edit spoken announcements. Test your speakers before relying on these controls.",
            "Enter one Bell Audio Client address and port per line. Save a browser password to start browser access automatically. All network access lets other devices open the HTTPS address and sign in.",
        ];
        card(PAPER, 12).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(178.0);
            ui.label(paragraphs[self.console.topic]);
        });
        ui.horizontal_wrapped(|ui| {
            let enabled = preferences::autostart_path().is_ok_and(|p| p.is_file());
            if ui
                .add(button(
                    if enabled {
                        "Stop opening window at sign-in"
                    } else {
                        "Open window at sign-in"
                    },
                    PAPER,
                    INK,
                ))
                .clicked()
            {
                let result = preferences::set_autostart(!enabled);
                self.console.status(result);
            }
        });
    }

    fn emergency_settings(&mut self, ui: &mut Ui, mut draft: Preferences) {
        ui.label(text("Emergency settings", 18.0, INK).strong());
        ui.horizontal(|ui| {
            let title = draft.alarm.as_deref().and_then(Path::file_name)
                .map_or_else(|| "Australian evacuation tone".into(), |name| name.to_string_lossy());
            ui.add(egui::Label::new(title.as_ref()).truncate());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(button("Reset", PAPER, INK)).clicked() {
                    draft.alarm = None;
                }
                if ui.add(button("Choose audio…", PAPER, INK)).clicked() {
                    self.console.choose(Picker::Alarm, "Choose emergency alarm audio");
                }
            });
        });
        ui.horizontal(|ui| {
            let voice = draft.voice_model.as_deref().and_then(Path::file_name)
                .map_or_else(|| "Windows speech".into(), |name| name.to_string_lossy());
            ui.add(egui::Label::new(voice.as_ref()).truncate());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(button("Choose Piper voice", PAPER, INK)).clicked() {
                    self.console.choose(Picker::Voice, "Choose an offline Piper voice");
                }
                if draft.voice_model.is_some() && ui.button("Use Windows voice").clicked() {
                    draft.voice_model = None;
                }
            });
        });

        let kokoro_available = crate::voice::kokoro_folder().is_some();
        if kokoro_available {
            ui.label("Kokoro and LibriVox WAV files are prepared after saving.");
        } else if self.console.kokoro_install.is_some() {
            ui.label("Downloading and checking Kokoro voices…");
        } else {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Install Kokoro voices").on_hover_text("Download the offline Emma and George voices (about 350 MB plus the player).").clicked() {
                    self.console.start_kokoro_install();
                }
            });
            if let Some(error) = &self.console.kokoro_install_error {
                ui.colored_label(ERROR, error);
            }
        }
        ui.hyperlink_to(crate::voice::LIBRIVOX_CREDIT, crate::voice::LIBRIVOX_ATTRIBUTION);
        if let Some(status) = self.console.prepared_voices.status() {
            ui.label(status);
        }
        let melo_available = crate::voice::melo_folder().is_some();
        ui.label(text("Name and spoken message", 12.0, MUTED));
        for (index, announcement) in draft.announcements.iter_mut().enumerate() {
            ui.push_id(index, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut announcement.label)
                        .hint_text("Button name").char_limit(65)
                        .desired_width((ui.available_width() - 170.0).max(35.0)));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        egui::ComboBox::from_id_salt("voice")
                            .width(146.0)
                            .selected_text(VOICES.get(announcement.voice).copied().unwrap_or(VOICES[0]))
                            .show_ui(ui, |ui| {
                                for (voice, name) in VOICES.iter().enumerate() {
                                    if (voice != crate::voice::AUSTRALIAN_MELO || melo_available)
                                        && (crate::voice::kokoro_speaker(voice).is_none() || kokoro_available)
                                    {
                                        ui.selectable_value(&mut announcement.voice, voice, *name);
                                    }
                                }
                            });
                    });
                });
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::multiline(&mut announcement.message)
                        .hint_text("Spoken message").char_limit(1000)
                        .desired_rows(2).desired_width((ui.available_width() - 93.0).max(35.0)));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Preview").clicked() {
                            let result = self.console.speak_with_preview(announcement, draft.voice_model.as_deref(), true);
                            self.console.status(result);
                        }
                    });
                });
            });
        }
        let (mut save, mut cancel) = (false, false);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            save = ui.add(button("Save settings", GREEN, WHITE)).clicked();
            cancel = ui.add(button("Cancel", PAPER, INK)).clicked();
            if ui.add_enabled(draft.announcements.len() < preferences::MAX_ANNOUNCEMENTS,
                button("Add emergency button", PAPER, INK)).clicked()
            {
                draft.announcements.push(preferences::Announcement {
                    label: String::new(),
                    message: String::new(),
                    voice: 0,
                });
                ui.scroll_to_cursor(Some(Align::Max));
            }
        });
        if cancel {
            self.console.error.clear();
        } else if save {
            let mut settings = self.console.prefs.clone();
            settings.alarm = draft.alarm.clone();
            settings.voice_model = draft.voice_model.clone();
            let result = settings.set_announcements(draft.announcements.clone())
                .and_then(|()| self.console.apply(settings));
            cancel = result.is_ok();
            if cancel {
                self.notice = Some(("Emergency settings saved.".into(), false));
            }
            self.console.status(result);
        }
        if !cancel && !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.console.draft = Some(draft);
        } else if self.console.picker.as_ref()
            .is_some_and(|picker| matches!(picker.kind, Picker::Alarm | Picker::Voice))
        {
            self.console.picker = None;
        }
    }

    fn live_announcement_button(&mut self, ui: &mut Ui, width: f32) {
        let live = self.console.microphone.is_some() || self.console.web_microphone.active();
        let label = if live { "Stop announcement" } else { "Live announcement" };
        let fill = if live { Color32::from_rgb(154, 48, 34) } else { Color32::from_rgb(52, 54, 125) };
        let control = egui::Button::image_and_text(
            (self.microphone_icon.id(), Vec2::new(13.0, 15.0)),
            text(label, 15.0, WHITE).strong(),
        ).fill(fill).min_size(Vec2::new(width, 33.0));
        if ui.add_enabled(!self.console.alarming, control)
            .on_hover_text("Play your microphone through Bell Scheduler’s audio output.")
            .clicked()
        {
            self.console.toggle_microphone();
        }
    }

    fn emergency(&mut self, ui: &mut Ui, can_edit: bool) {
        if self.console.picker.as_ref().is_some_and(|picker| matches!(picker.kind, Picker::Alarm | Picker::Voice)) {
            self.file_picker(ui);
            if !self.console.error.is_empty() {
                ui.colored_label(ERROR, &self.console.error);
            }
            return;
        }
        if let Some(draft) = self.console.draft.take() {
            self.emergency_settings(ui, draft);
            if !self.console.error.is_empty() {
                ui.colored_label(ERROR, &self.console.error);
            }
            return;
        }
        ui.horizontal(|ui| {
            ui.label(text("Emergency", 18.0, INK).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(can_edit, button("Settings…", PAPER, INK))
                    .clicked()
                {
                    self.console.draft = Some(self.console.prefs.clone());
                    self.console.error.clear();
                }
            });
        });
        if ui
            .add_sized(
                [ui.available_width(), 42.0],
                button(
                    if self.console.alarming {
                        "Stop alarm"
                    } else {
                        "Emergency alarm"
                    },
                    Color32::from_rgb(255, 239, 238),
                    ERROR,
                ),
            )
            .clicked()
        {
            if self.console.alarming {
                self.console.stop();
            } else {
                self.console.stop();
                let result = self.console.play_alarm();
                self.console.alarming = result.is_ok();
                self.console.status(result);
            }
        }
        let mut play = None;
        for (i, announcement) in self.console.prefs.announcements.iter().enumerate() {
            if ui
                .add_sized(
                    [ui.available_width(), 42.0],
                    button(&announcement.label, PAPER, INK),
                )
                .clicked()
            {
                play = Some(i);
            }
        }
        if let Some(i) = play {
            let announcement = self.console.prefs.announcements[i].clone();
            let model = self.console.prefs.voice_model.clone();
            let result = self.console.speak(&announcement, model.as_deref());
            self.console.status(result);
        }
        self.drill_editor(ui, can_edit);
    }

    fn save_drill(
        &mut self,
        drill: Drill,
        original: Option<(chrono::NaiveDateTime, u64)>,
    ) -> io::Result<(chrono::NaiveDateTime, u64)> {
        let key = (drill.at, drill.revision());
        self.console.drill_store.save(drill, original)?;
        self.console.drills = self.console.drill_store.list()?;
        let status = if original.is_some() { "Drill updated." } else { "Drill scheduled." };
        self.notice = Some((status.into(), false));
        Ok(key)
    }

    fn drill_editor(&mut self, ui: &mut Ui, can_edit: bool) {
        if ui.add_enabled(can_edit, button("Schedule drill", PAPER, INK)).clicked() {
            if self.console.drill_form.is_some() {
                self.console.drill_form = None;
            } else {
                self.console.drill_form = Some(DrillForm::new(self.now.naive_local(), &self.console.prefs));
            }
        }
        let Some(mut form) = self.console.drill_form.take() else { return };
        let heading = ui.label(text(if form.original.is_some() { "Edit drill" } else { "New drill" }, 16.0, INK).strong());
        let previous_kind = form.kind;
        egui::ComboBox::from_id_salt("drill-type")
            .selected_text(drills::TYPES[form.kind])
            .show_ui(ui, |ui| {
                for (index, label) in drills::TYPES.iter().enumerate() {
                    ui.selectable_value(&mut form.kind, index, *label);
                }
            });
        if form.kind != previous_kind
            && form.spoken_message == drills::default_message(&self.console.prefs, previous_kind)
        {
            form.spoken_message = drills::default_message(&self.console.prefs, form.kind);
        }
        ui.horizontal_wrapped(|ui| {
            let date = ui.label("Date (YYYY-MM-DD)");
            ui.add(egui::TextEdit::singleline(&mut form.date).desired_width(100.0)).labelled_by(date.id);
            let time = ui.label("Time (24-hour)");
            ui.add(egui::TextEdit::singleline(&mut form.time).desired_width(65.0)).labelled_by(time.id);
        });
        ui.horizontal(|ui| {
            let duration = ui.label("Alarm duration (seconds)");
            ui.add(egui::TextEdit::singleline(&mut form.seconds).desired_width(64.0)).labelled_by(duration.id);
        });
        let spoken = ui.label("Spoken message");
        ui.add(egui::TextEdit::multiline(&mut form.spoken_message).desired_rows(2)
            .char_limit(drills::SPOKEN_LIMIT)).labelled_by(spoken.id);
        let extra = ui.label("Extra message (optional)");
        ui.add(egui::TextEdit::multiline(&mut form.message).desired_rows(2).char_limit(1000)).labelled_by(extra.id);
        ui.horizontal(|ui| {
            if ui.add(button("Save drill", GREEN, WHITE)).clicked() {
                let result = Drill::parse(form.kind, &form.date, &form.time, &form.seconds, &form.message, self.now.naive_local())
                    .and_then(|drill| drill.with_spoken_message(&form.spoken_message))
                    .and_then(|drill| self.save_drill(drill, form.original));
                if let Ok(key) = &result {
                    form.original = Some(*key);
                }
                self.console.status(result.map(|_| ()));
            }
            if form.original.is_some() && ui.button("New drill").clicked() {
                self.console.error.clear();
                form = DrillForm::new(self.now.naive_local(), &self.console.prefs);
            }
        });
        let mut remove = None;
        for drill in &self.console.drills {
            ui.push_id(drill.at, |ui| ui.horizontal_wrapped(|ui| {
                ui.label(format!("{} · {} · {} s · {}", drill.label(), drill.at.format("%d %b %Y %H:%M"), drill.seconds, drill.status(self.now.naive_local())));
                if !drill.started {
                    if ui.button("Edit").clicked() {
                        form = DrillForm {
                            original: Some((drill.at, drill.revision())),
                            spoken_message: drill.spoken_message(&self.console.prefs),
                            kind: drill.kind.min(drills::TYPES.len() - 1),
                            date: drill.at.format("%Y-%m-%d").to_string(),
                            time: drill.at.format("%H:%M").to_string(),
                            seconds: drill.seconds.to_string(),
                            message: drill.message.clone(),
                        };
                        self.console.error.clear();
                        ui.scroll_to_rect(heading.rect, Some(Align::Min));
                    }
                    if ui.button("Remove").clicked() {
                        remove = Some(drill.at);
                    }
                }
            }));
        }
        if let Some(at) = remove {
            let result = self.console.drill_store.remove(at).and_then(|()| {
                self.console.drills = self.console.drill_store.list()?;
                if form.original.is_some_and(|(original, _)| original == at) {
                    form = DrillForm::new(self.now.naive_local(), &self.console.prefs);
                }
                Ok(())
            });
            self.console.status(result);
        }
        self.console.drill_form = Some(form);
    }

    fn browser_panel(&mut self, ui: &mut Ui, can_edit: bool) {
        ui.label(text("Browser settings", 17.0, INK).strong());
        ui.horizontal_wrapped(|ui| {
            ui.label("Password");
            ui.add(
                egui::TextEdit::singleline(&mut self.console.password)
                    .password(true)
                    .desired_width(141.0)
                    .char_limit(128),
            );
            ui.label("Repeat password");
            ui.add(
                egui::TextEdit::singleline(&mut self.console.repeat)
                    .password(true)
                    .desired_width(141.0)
                    .char_limit(128),
            );
            ui.label("Port");
            ui.add(
                egui::TextEdit::singleline(&mut self.console.port)
                    .desired_width(53.0)
                    .char_limit(5),
            );
            if ui.add(button("Save port", PAPER, INK)).clicked() {
                let result = (|| {
                    let port = self
                        .console
                        .port
                        .parse::<u16>()
                        .ok()
                        .filter(|&p| p >= 1024)
                        .ok_or_else(|| io::Error::other("Enter a port from 1024 to 65535."))?;
                    let mut prefs = self.console.prefs.clone();
                    prefs.port = port;
                    self.console.apply(prefs)?;
                    self.console.restart_browser();
                    Ok(())
                })();
                self.console.status(result);
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.add(button("Save password", GREEN, WHITE)).clicked() {
                let result = (|| {
                    if self.console.password != self.console.repeat
                        || self.console.password.chars().count() < 8
                    {
                        return Err(io::Error::other(
                            "Enter the same password twice using at least eight characters.",
                        ));
                    }
                    let mut prefs = self.console.prefs.clone();
                    prefs.password = Some(browser::Verifier::new(&self.console.password)?);
                    self.console.apply(prefs)?;
                    self.console.password.clear();
                    self.console.repeat.clear();
                    self.console.restart_browser();
                    if self.owns_browser() {
                        self.console.browser_tick();
                    }
                    Ok(())
                })();
                self.console.status(result);
            }
            let has_password = self.console.prefs.password.is_some();
            if ui
                .add_enabled(self.browser_qr_url().is_some(), button("Open browser", PAPER, INK))
                .clicked()
            {
                if let Some(url) = self.browser_qr_url() {
                    let result = Command::new("explorer.exe").arg(url).spawn().map(|_| ());
                    self.console.status(result);
                }
            }
            let mut network = has_password && self.console.prefs.all_network_access;
            let toggle = egui::Checkbox::new(&mut network, "All network access");
            if ui.add_enabled(has_password, toggle)
                .on_disabled_hover_text("Save a browser password first.")
                .changed()
            {
                let mut prefs = self.console.prefs.clone();
                prefs.all_network_access = network;
                let result = self.console.apply(prefs);
                if result.is_ok() {
                    self.console.restart_browser();
                    if self.owns_browser() {
                        self.console.browser_tick();
                    }
                }
                self.console.status(result);
            }
            if ui.add_enabled(
                network,button("Allow through firewall",PAPER,INK)
            ).on_hover_text("Allow this port from the local subnet on private networks.").clicked() && self.capture.is_none(){
                self.console.status(crate::scm::firewall(self.console.prefs.port));
            }
            if ui.add_enabled(
                !self.service.busy(),
                button(if self.service.running { "Stop service" } else { "Start service" }, PAPER, INK),
            ).on_hover_text("Run scheduled bells in the background after closing the window. The service starts when Windows boots.")
            .clicked() && self.capture.is_none() {
                self.confirm_service=Some(!self.service.running);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled(can_edit, button("Export settings…", PAPER, INK)).clicked() {
                    self.console.choose(Picker::Export, "Export settings");
                }
                if ui.add_enabled(can_edit, button("Import settings…", PAPER, INK)).clicked() {
                    self.console.choose(Picker::Import, "Import settings");
                }
            });

        });
        let status = match &self.console.browser {
            Some(server) if self.console.prefs.all_network_access => format!(
                "Open {}/ and sign in with the saved browser password · Uses a local HTTPS certificate",
                server.1
            ),
            Some(server) => format!("Open {}/ on this computer and sign in with the saved browser password.", server.1),
            None if self.console.prefs.password.is_none() => "Save a browser password to start browser access automatically.".into(),
            None if !self.console.browser_error.is_empty() => self.console.browser_error.clone(),
            None if self.service.running => self.browser_qr_url().map_or_else(
                || "The background service is starting browser access.".into(),
                |url| format!("Open {url} and sign in with the saved browser password."),
            ),
            None if self.capture.is_some() => format!("Browser access starts automatically · Port {}", self.console.prefs.port),
            None => format!("Starting browser access · Port {}", self.console.prefs.port),
        };
        ui.label(text(status, 13.0, MUTED));
        if (self.console.browser.is_some() || self.service.running) && self.console.prefs.all_network_access
            && self.console.prefs.password.is_some()
        {
            ui.horizontal_wrapped(|ui| {
                if ui.add(button("Show HTTPS certificate", PAPER, INK)).clicked() {
                    let folder = crate::browser_tls::certificate_folder(&self.console.path);
                    let result = Command::new("explorer.exe").arg(folder).spawn().map(|_| ());
                    self.console.status(result);
                }
                ui.label(text("For live announcements, install and trust Bell Scheduler.cer on the device you’ll speak from.", 13.0, MUTED));
            });
        }
    }

    fn settings_pane(&mut self, ui: &mut Ui) {
        let Some(mut pane) = self.console.settings.take() else {
            return;
        };
        let button_name = match &mut pane {
            SettingsPane::Bell(sound) => {
                ui.label(text("Bell settings", 18.0, INK).strong());
                ui.label("Sound for Ring bell now");
                egui::ComboBox::from_id_salt("ring-now-sound")
                    .selected_text(sound.title())
                    .show_ui(ui, |ui| {
                        for (id, name) in SOUNDS.iter().enumerate() {
                            ui.selectable_value(sound, Sound::BuiltIn(id as u8), *name);
                        }
                        for path in self.bell_sounds() {
                            let choice = Sound::File(path);
                            ui.selectable_value(sound, choice.clone(), choice.title());
                        }
                    });
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Add bell sound…").clicked() {
                        self.console.choose(Picker::RingNowSound, "Browse for a bell sound");
                    }
                    if ui.button("Test sound").clicked() {
                        self.preview(sound.clone());
                    }
                });
                "Save bell settings"
            }
            SettingsPane::Remote(value, barix, qsys, tab, config, panel, redback) => {
                ui.horizontal(|ui| {
                    let title = match tab {
                        RemoteTab::Windows => "Windows remote audio",
                        RemoteTab::Barix => "Barix remote audio",
                        RemoteTab::Qsys => "Q-SYS configuration",
                        RemoteTab::Redback => "REDBACK bell system",
                    };
                    ui.label(text(title, 18.0, INK).strong());
                    if *tab == RemoteTab::Qsys && ui.add(button("Manage Q-SYS", GREEN, WHITE)).clicked() {
                        self.av.open = true;
                    }
                });
                match tab {
                    RemoteTab::Windows => {
                        ui.label("Enter one Windows client IP address and port per line.");
                        ui.add(egui::TextEdit::multiline(value)
                            .id_salt("windows-clients")
                            .hint_text("192.0.2.25:47120")
                            .desired_rows(7)
                            .desired_width(ui.available_width())
                            .char_limit(REMOTE_LIST_LIMIT));
                        ui.label("Clear this list to disable Windows audio.");
                    }
                    RemoteTab::Barix => {
                        panel.ui(ui,config,barix,self);
                        if let Some(choice)=self.phone.browse.take(){
                            let title=match choice{
                                crate::phone::FileChoice::Settings=>"Choose gateway settings (.json)",
                                crate::phone::FileChoice::Recording(_)=>"Choose a paging recording (.wav)",
                            };
                            self.console.choose(Picker::Phone(choice),title);
                        }
                    }
                    RemoteTab::Qsys => qsys.ui(ui, &self.schedule.bells),
                    RemoteTab::Redback => self.console.redback.ui(ui,redback,&self.schedule.bells),
                }
                "Save remote audio"
            }
            SettingsPane::Terms(rows, free) => {
                ui.label(text("Term dates", 18.0, INK).strong());
                use crate::victoria_terms::{STATES,url};
                ui.horizontal(|ui|{
                    egui::ComboBox::from_id_salt("term-region").selected_text(STATES[self.console.region].0).show_ui(ui,|ui|{
                        for (i,(name,_)) in STATES.iter().enumerate(){
                            if ui.selectable_value(&mut self.console.region,i,*name).changed(){self.console.term_fill=None;}
                        }
                    });
                    ui.hyperlink_to("Official calendar",url(self.console.region));
                });
                ui.label("Dates refresh each January. Check local student-free days.");
                if ui.add_enabled(self.console.term_fill.is_none(), button("Fill dates automatically", PAPER, INK)).clicked() {
                    self.console.error.clear();
                    self.console.term_fill = Some(crate::victoria_terms::fetch(self.console.region));
                }
                if let Some(result) = self.console.term_fill.as_ref().and_then(|pending| match pending.try_recv() {
                    Ok(result) => Some(result),
                    Err(mpsc::TryRecvError::Empty) => None,
                    Err(mpsc::TryRecvError::Disconnected) => Some(Err(io::Error::other("The term date lookup stopped."))),
                }) {
                    self.console.term_fill = None;
                    match result {
                        Ok(dates) => *rows = dates,
                        Err(error) => self.console.error = error.to_string(),
                    }
                }
                if self.console.term_fill.is_some() {
                    ui.label("Fetching school term dates…");
                }
                ui.label("Dates use YYYY-MM-DD. Blank terms are ignored.");
                for (i, (a, b)) in rows.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(format!("Term {}", i + 1));
                        ui.add(
                            egui::TextEdit::singleline(a)
                                .hint_text("Start date")
                                .desired_width(120.0),
                        );
                        ui.add(
                            egui::TextEdit::singleline(b)
                                .hint_text("End date")
                                .desired_width(120.0),
                        );
                    });
                }
                ui.label("Student-free dates, separated by spaces");
                ui.add(
                    egui::TextEdit::multiline(free)
                        .desired_rows(7)
                        .desired_width(ui.available_width()),
                );
                "Save term dates"
            }
        };
        let mut close = ui.input(|i| i.key_pressed(egui::Key::Escape));
        ui.horizontal(|ui| {
            if ui.add(button(button_name, GREEN, WHITE)).clicked() {
                let result = match &pane {
                    SettingsPane::Bell(sound) => self.save_ring_now_sound(sound),
                    SettingsPane::Remote(raw, groups, qsys, _, config, _, redback) => remote_clients(raw).and_then(|clients| {
                        let mut prefs = self.console.prefs.clone();
                        prefs.clients = clients;
                        prefs.barix = barix_clients(groups)?;
                        prefs.barix_config=config.clone();
                        redback.validate()?;
                        prefs.redback=redback.clone();
                        prefs.barix_config.prune(&prefs.barix);
                        qsys.validate()?;
                        prefs.qsys=qsys.clone();
                        self.console.apply(prefs)
                    }),
                    SettingsPane::Terms(rows, free) => {
                        let mut revised=self.schedule.clone();
                        revised.set_calendar(rows,free).map_err(io::Error::other)
                        .and_then(|_| self.save_web_schedule(revised))
                        .and_then(|_|self.mark_terms(self.console.region))
                    },
                };
                close = result.is_ok();
                self.console.status(result);
            }
            if ui.add(button("Cancel", PAPER, INK)).clicked() {
                close = true;
                self.console.error.clear();
            }
        });
        if !close {
            self.console.settings = Some(pane);
        } else {
            self.console.term_fill = None;
        }
    }

    fn file_picker(&mut self, ui: &mut Ui) {
        let Some(mut picker) = self.console.picker.take() else {
            return;
        };
        ui.label(text(picker.title, 18.0, INK).strong());
        ui.horizontal(|ui| {
            if ui.button("Up one folder").clicked() {
                if let Some(parent) = picker.folder.parent() {
                    picker.open(parent.to_path_buf());
                }
            }
            ui.add(egui::Label::new(picker.folder.display().to_string()).truncate());
        });
        let browsing_files = picker.uses_file_selection();
        let mut go = None;
        let mut apply = false;
        egui::ScrollArea::vertical()
            .id_salt("inline-files")
            .max_height(155.0)
            .show(ui, |ui| {
                if picker.entries.is_empty() {
                    ui.label(if matches!(picker.kind, Picker::BellSound) {
                        "No supported sound files in this folder."
                    } else {
                        "No files in this folder."
                    });
                }
                for (path, is_dir) in &picker.entries {
                    let name = path
                        .file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy();
                    let label = if *is_dir {
                        format!("{name}/")
                    } else {
                        name.into_owned()
                    };
                    let response = ui
                        .push_id(path, |ui| {
                            ui.selectable_label(picker.selection.as_ref() == Some(path), label)
                        })
                        .inner;
                    if response.clicked() || response.double_clicked() {
                        if *is_dir {
                            go = Some(path.clone());
                        } else if browsing_files {
                            picker.selection = Some(path.clone());
                            apply = response.double_clicked();
                        } else {
                            picker.input = path.display().to_string();
                        }
                    }
                }
            });
        if let Some(path) = go {
            picker.open(path);
        }
        if !browsing_files {
            ui.add(
                egui::TextEdit::singleline(&mut picker.input)
                    .hint_text("File path")
                    .desired_width(ui.available_width()),
            );
        }
        let selected = picker.selected();
        let mut add_folder = false;
        let mut close = ui.input(|i| i.key_pressed(egui::Key::Escape));
        ui.horizontal_wrapped(|ui| {
            apply |= ui
                .add_enabled(selected.is_some(), button(picker.action(), GREEN, WHITE))
                .clicked();
            if matches!(picker.kind, Picker::Track) {
                add_folder = ui.add(button("Add this folder", PAPER, INK)).clicked();
            }
            if ui.button("Cancel").clicked() {
                close = true;
                self.console.error.clear();
            }
        });
        if !close && (!matches!(picker.kind, Picker::BellSound) || self.editor.is_some()) {
            let kind = picker.kind;
            let folder = picker.folder.clone();
            self.console.picker = Some(picker);
            if add_folder {
                self.add_playlist_folder(&folder);
            } else if let Some(path) = selected.filter(|_| apply) {
                self.picked(kind, path);
            }
        }
    }
    fn add_playlist_folder(&mut self, folder: &Path) {
        let result = playlist_folder_tracks(folder).and_then(|tracks| {
            if tracks.is_empty() {
                return Err(io::Error::other(
                    "This folder has no supported audio files.",
                ));
            }
            let added = self.console.add_playlist_tracks(tracks)?;
            if added == 0 {
                return Err(io::Error::other(
                    "The playlist already contains this folder’s audio files.",
                ));
            }
            Ok(added)
        });
        match result {
            Ok(count) => {
                self.console.picker = None;
                self.console.error.clear();
                let unit = if count == 1 { "track" } else { "tracks" };
                self.notice = Some((format!("Added {count} {unit} to the playlist."), false));
            }
            Err(error) => self.console.status(Err(error)),
        }
    }
}

fn panel(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(WHITE)
        .stroke(Stroke::new(1.0, LINE))
        .corner_radius(9)
        .inner_margin(Margin::symmetric(13, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            contents(ui);
        });
}

struct FilePicker {
    kind: Picker,
    title: &'static str,
    folder: PathBuf,
    entries: Vec<(PathBuf, bool)>,
    selection: Option<PathBuf>,
    input: String,
}

impl FilePicker {
    fn new(kind: Picker, title: &'static str) -> Self {
        let home = std::env::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        let music = home.join("Music");
        let folder = if matches!(kind, Picker::Track | Picker::BeforeMusic | Picker::RingNowSound | Picker::BellSound | Picker::Alarm)
            && music.is_dir()
        {
            music
        } else {
            home
        };
        let mut picker = Self {
            kind,
            title,
            folder: PathBuf::new(),
            entries: vec![],
            selection: None,
            input: String::new(),
        };
        picker.open(folder);
        if matches!(kind, Picker::Export) {
            picker.input = "bell-scheduler-settings.json".into();
        }
        picker
    }

    fn open(&mut self, path: PathBuf) {
        self.entries = fs::read_dir(&path)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
            .map(|entry| (entry.path(), entry.path().is_dir()))
            .filter(|(path, directory)| {
                if let Picker::Phone(choice)=self.kind {
                    let ext=match choice {crate::phone::FileChoice::Settings=>"json",crate::phone::FileChoice::Recording(_)=>"wav"};
                    return *directory || (path.is_file() && path.extension().is_some_and(|e|e.eq_ignore_ascii_case(ext)));
                }
                !matches!(self.kind, Picker::BellSound | Picker::RingNowSound | Picker::BeforeMusic)
                    || *directory
                    || (path.is_file() && is_playlist_audio(path))
            })
            .collect();
        self.entries
            .sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        self.folder = path;
        self.selection = None;
        if !matches!(self.kind, Picker::Export) {
            self.input.clear();
        }
    }

    fn uses_file_selection(&self) -> bool {
        matches!(self.kind, Picker::Phone(_) | Picker::Track | Picker::BeforeMusic | Picker::RingNowSound | Picker::BellSound)
    }

    fn selected(&self) -> Option<PathBuf> {
        if self.uses_file_selection() {
            self.selection.clone()
        } else {
            let input = self.input.trim();
            (!input.is_empty()).then(|| self.folder.join(input))
        }
    }

    fn action(&self) -> &'static str {
        match self.kind {
            Picker::Phone(_) => "Use selected file",
            Picker::Track => "Add audio",
            Picker::BeforeMusic => "Use music file",
            Picker::BellSound | Picker::RingNowSound => "Use bell sound",
            Picker::Alarm => "Use alarm sound",
            Picker::Voice => "Use Piper voice",
            Picker::Export => "Export settings",
            Picker::Import => "Import settings",
        }
    }
}

fn read_optional(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(data) => Ok(Some(data)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn restore_file(path: &Path, previous: Option<Vec<u8>>) -> io::Result<()> {
    if let Some(data) = previous {
        let mut temp = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
        temp.write_all(&data)?;
        temp.persist(path)?;
    } else if let Err(error) = fs::remove_file(path) {
        if error.kind() != io::ErrorKind::NotFound {
            return Err(error);
        }
    }
    Ok(())
}

fn field<'a>(fields: &'a browser::Fields, key: &str) -> &'a str {
    fields
        .get(key)
        .and_then(|values| values.first())
        .map_or("", String::as_str)
}

fn checked_bell(schedule: &Schedule, fields: &browser::Fields) -> io::Result<usize> {
    let token = field(fields, "token").parse::<u64>().ok();
    field(fields, "index")
        .parse::<usize>()
        .ok()
        .filter(|&index| {
            schedule
                .bells
                .get(index)
                .is_some_and(|bell| token == Some(crate::browser_view::bell_token(bell)))
        })
        .ok_or_else(|| io::Error::other("The bell schedule changed. Open the bell again."))
}

fn web_sound(library: &Library, fields: &browser::Fields, existing: Option<&Bell>) -> io::Result<Sound> {
    let sound = match field(fields, "sound") {
        "none" => Some(Sound::Silent),
        "existing" => existing
            .map(|bell| bell.sound.clone())
            .filter(|sound| matches!(sound, Sound::File(_))),
        value if value.starts_with("file:") => {
            let name = Path::new(&value[5..]);
            let path = library.bells.join(name);
            (name.file_name() == Some(name.as_os_str())
                && is_playlist_audio(&path)
                && library::is_managed(&library.bells, &path))
                .then_some(Sound::File(path))
        }
        value => value
            .parse::<u8>()
            .ok()
            .filter(|&i| usize::from(i) < SOUNDS.len())
            .map(Sound::BuiltIn),
    };
    sound.ok_or_else(|| io::Error::other("Choose a bell sound."))
}

fn web_before_music(library: &Library, fields: &browser::Fields, bell: &Bell) -> io::Result<Option<schedule::BeforeMusic>> {
    use schedule::MusicSource;
    let previous = bell.before_music();
    let source = match field(fields, "music_source") {
        "" => return Ok(None),
        "off" => MusicSource::Off,
        "playlist" => MusicSource::Playlist,
        "file" => {
            let value = field(fields, "music_file");
            let path = if value == "existing" {
                match previous.source {
                    MusicSource::File(path) => Some(path),
                    _ => None,
                }
            } else {
                value.strip_prefix("file:").and_then(|name| {
                    let name = Path::new(name);
                    let path = library.music.join(name);
                    (name.file_name() == Some(name.as_os_str())
                        && is_playlist_audio(&path)
                        && library::is_managed(&library.music, &path)).then_some(path)
                })
            };
            MusicSource::File(path.ok_or_else(|| io::Error::other("Choose a music file."))?)
        }
        _ => return Err(io::Error::other("Choose a source for music before the bell.")),
    };
    let minutes = if source == MusicSource::Off {
        previous.minutes
    } else {
        schedule::music_minutes(field(fields, "music_minutes"))
            .ok_or_else(|| io::Error::other("Enter 1 to 120 minutes for music before the bell."))?
    };
    Ok(Some(schedule::BeforeMusic { minutes, source }))
}

fn check_bell_audio(source: &Path) -> io::Result<()> {
    if !is_playlist_audio(source) {
        return Err(io::Error::other(
            "Choose an audio file such as WAV, MP3, FLAC or Ogg.",
        ));
    }
    Ok(())
}

fn copy_bell_sound(library: &Library, source: &Path) -> io::Result<Sound> {
    check_bell_audio(source)?;
    let stored = library::copy_file(&library.bells, source).map_err(|error| {
        io::Error::other(format!(
            "Could not copy the sound to the Bells folder: {error}"
        ))
    })?;
    Ok(Sound::File(stored))
}

fn file_label(path: &Path) -> std::borrow::Cow<'_, str> {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
}

pub(crate) fn is_playlist_audio(path: &Path) -> bool {
    const AUDIO_EXTENSIONS: &[&str] = &[
        "aac", "aif", "aiff", "alac", "ape", "au", "caf", "flac", "m4a", "m4b", "mka", "mp2",
        "mp3", "oga", "ogg", "opus", "wav", "wave", "wma", "wv",
    ];
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            AUDIO_EXTENSIONS
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
        })
}

fn playlist_folder_tracks(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let mut tracks = Vec::new();
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        if path.is_file() && is_playlist_audio(&path) {
            tracks.push(path);
        }
    }
    tracks.sort_unstable();
    Ok(tracks)
}

const REMOTE_LIST_LIMIT: usize = 3_000;

pub(crate) fn barix_clients(raw: &str) -> io::Result<Vec<SocketAddr>> {
    let addresses = remote_clients(raw)?;
    if raw.len() > REMOTE_LIST_LIMIT || addresses.iter().any(|a| !a.is_ipv4() || a.ip() == std::net::Ipv4Addr::BROADCAST) {
        return Err(io::Error::other("Use IPv4 unit or multicast addresses and ports, up to 3000 characters."));
    }
    Ok(addresses)
}

fn remote_clients(raw: &str) -> io::Result<Vec<SocketAddr>> {
    let mut clients = raw
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            line.parse::<SocketAddr>()
                .ok()
                .filter(|addr| addr.port() != 0 && !addr.ip().is_unspecified())
                .ok_or_else(|| io::Error::other("Enter one valid IP address and port per line."))
        })
        .collect::<io::Result<Vec<_>>>()?;
    clients.sort_unstable();
    clients.dedup();
    Ok(clients)
}

fn validate_model(model: &Path) -> io::Result<()> {
    let mut config = model.as_os_str().to_owned();
    config.push(".json");
    if model.extension().is_some_and(|ext| ext == "onnx")
        && model.is_file()
        && Path::new(&config).is_file()
    {
        Ok(())
    } else {
        Err(io::Error::other(
            "Choose a Piper .onnx voice with its matching .onnx.json file in the same folder.",
        ))
    }
}

fn synthesize(model: &Path, message: &str) -> io::Result<(Child, tempfile::NamedTempFile)> {
    validate_model(model)?;
    let clip = tempfile::Builder::new().suffix(".wav").tempfile()?;
    let spawn = |command: &mut Command| {
        command
            .arg("-m")
            .arg(model)
            .arg("-f")
            .arg(clip.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    };
    let mut child = spawn(&mut crate::helper("piper"))?;
    let phrase = message.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Err(error) = writeln!(child.stdin.take().unwrap(), "{phrase}") {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    Ok((child, clip))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headless_service_processes_web_controls_and_reloads_desktop_changes() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("schedule.txt");
        let mut service = Desk::new(&egui::Context::default(), path.clone(), None, true);
        let (reply, outcome) = mpsc::channel();
        service.console.sender.send(browser::Request {
            action: browser::Action::Pause,
            reply,
        }).unwrap();
        service.console_tick();
        assert!(matches!(outcome.try_recv().unwrap(), Ok(None)));
        let mut saved = Schedule::load(&path).unwrap();
        assert!(!saved.active);
        saved.active = true;
        saved.save(&path).unwrap();
        service.sync_shared_settings();
        assert!(service.schedule.active);
    }

    #[test]
    fn browser_upload_rejects_an_existing_file_even_outside_the_playlist() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("Music/Bell Scheduler");
        let mut console = Console::new(&root.join("Config/schedule.txt"));
        console.add_browser_track("Song.mp3", b"original").unwrap();
        let path = root.join("Music/Song.mp3");
        assert_eq!(console.prefs.tracks, [path.clone()]);
        console.remove_playlist_track(&path).unwrap();
        for data in [b"original".as_slice(), b"replacement".as_slice()] {
            let error = console.add_browser_track("Song.mp3", data).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        }
        assert!(console.prefs.tracks.is_empty());
        assert_eq!(fs::read(&path).unwrap(), b"original");
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn removing_selected_track_updates_the_saved_playlist_and_keeps_the_audio() {
        let folder = tempfile::tempdir().unwrap();
        let schedule = folder.path().join("Config/schedule.txt");
        let audio = b"audio contents";
        let mut console = Console::new(&schedule);
        console.add_browser_track("First.mp3", audio).unwrap();
        console.add_browser_track("Second.mp3", audio).unwrap();
        let first = console.prefs.tracks[0].clone();
        let second = console.prefs.tracks[1].clone();
        console.track = Some(second.clone());
        console.remove_playlist_track(&second).unwrap();
        assert!(console.track.is_none());
        assert_eq!(Console::new(&schedule).prefs.tracks, [first]);
        assert_eq!(fs::read(second).unwrap(), audio);
    }

    #[test]
    fn network_access_defaults_on_but_browser_cannot_start_without_a_password() {
        let folder = tempfile::tempdir().unwrap();
        let schedule = folder.path().join("Config/schedule.txt");
        let mut console = Console::new(&schedule);
        assert!(console.prefs.all_network_access);
        console.browser_tick();
        assert!(console.browser.is_none());
        let mut preferences = console.prefs.clone();
        preferences.all_network_access = false;
        console.apply(preferences).unwrap();
        assert!(!Console::new(&schedule).prefs.all_network_access);
    }

    #[test]
    fn playlist_browse_uses_the_selected_file_and_clears_it_when_changing_folders() {
        let music = tempfile::tempdir().unwrap();
        let first = music.path().join("First.ogg");
        fs::write(&first, b"").unwrap();
        let mut picker = FilePicker::new(Picker::Track, "Browse for playlist audio");
        picker.open(music.path().to_path_buf());

        picker.input = "Other file.ogg".into();
        assert!(picker.selected().is_none());
        assert_eq!(picker.entries, vec![(first.clone(), false)]);
        picker.selection = Some(first.clone());
        assert_eq!(picker.selected(), Some(first));

        let next = music.path().join("Another album");
        fs::create_dir(&next).unwrap();
        picker.open(next);
        assert!(picker.selected().is_none());
    }
    #[test]
    fn playlist_folder_adds_audio_in_filename_order_and_skips_existing_tracks() {
        let music = tempfile::tempdir().unwrap();
        let first = music.path().join("A.mp3");
        let second = music.path().join("B.FLAC");
        let third = music.path().join("C.ogg");
        fs::write(&third, b"").unwrap();
        fs::write(&second, b"").unwrap();
        fs::write(&first, b"").unwrap();
        fs::write(music.path().join("album.txt"), b"").unwrap();
        fs::create_dir(music.path().join("nested.mp3")).unwrap();

        let tracks = playlist_folder_tracks(music.path()).unwrap();
        assert_eq!(tracks, [first.clone(), second.clone(), third.clone()]);
        let mut console = Console::new(&music.path().join("schedule.txt"));
        assert_eq!(console.add_playlist_tracks([second.clone()]).unwrap(), 1);
        assert_eq!(console.add_playlist_tracks(tracks.clone()).unwrap(), 2);
        assert_eq!(console.add_playlist_tracks(tracks).unwrap(), 0);
        assert_eq!(
            Preferences::load(&console.path).unwrap().tracks,
            ["B.FLAC", "A.mp3", "C.ogg"].map(|name| console.library.music.join(name))
        );
    }
    #[test]
    fn a_stale_browser_edit_cannot_delete_a_different_bell() {
        let mut schedule = Schedule::initial();
        let mut fields = browser::Fields::new();
        fields.insert("index".into(), vec!["0".into()]);
        fields.insert(
            "token".into(),
            vec![crate::browser_view::bell_token(&schedule.bells[0]).to_string()],
        );
        assert_eq!(checked_bell(&schedule, &fields).unwrap(), 0);
        schedule.bells.remove(0);
        assert!(checked_bell(&schedule, &fields).is_err());
    }
    #[test]
    fn desktop_and_browser_preserve_audio_after_an_old_source_is_removed() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let original = outside.path().join("Sample.wav");
        let data = include_bytes!("../assets/school-bell.wav");
        fs::write(&original, data).unwrap();
        let schedule = root.path().join("Config/schedule.txt");
        let mut console = Console::new(&schedule);
        let mut old = console.prefs.clone();
        old.tracks.push(original.clone());
        console.apply(old).unwrap();
        console.adopt_saved_audio();
        let duplicate = console.add_browser_track("Sample.wav", data).unwrap_err();
        assert_eq!(duplicate.kind(), io::ErrorKind::AlreadyExists);
        console.add_browser_track("Uploaded.wav", data).unwrap();
        fs::remove_file(original).unwrap();

        let reopened = Console::new(&schedule);
        assert_eq!(
            reopened.prefs.tracks,
            [
                root.path().join("Music/Sample.wav"),
                root.path().join("Music/Uploaded.wav"),
            ]
        );
        for file in &reopened.prefs.tracks {
            assert!(library::is_managed(&reopened.library.music, file));
            assert_eq!(fs::read(file).unwrap(), data);
        }
        if let Some(path) = std::env::var_os("BELL_TEST_SAVED_AUDIO") {
            fs::copy(&reopened.prefs.tracks[0], path).unwrap();
        }
    }
    #[test]
    fn browser_can_save_uploaded_pre_bell_music_and_reject_unmanaged_paths() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("Config/schedule.txt");
        let mut desk = Desk::new(&egui::Context::default(), path.clone(), None, true);
        let name = "Music intro.wav";
        desk.web_action(browser::Action::UploadBeforeMusic {
            name: name.into(),
            data: include_bytes!("../assets/doorbell.wav").to_vec(),
        }).unwrap();
        let mut fields = browser::Fields::from([
            ("index".into(), vec!["0".into()]),
            ("token".into(), vec![crate::browser_view::bell_token(&desk.schedule.bells[0]).to_string()]),
            ("name".into(), vec!["Start".into()]),
            ("time".into(), vec!["09:00".into()]),
            ("day".into(), vec!["0".into()]),
            ("enabled".into(), vec!["1".into()]),
            ("sound".into(), vec!["0".into()]),
            ("music_source".into(), vec!["file".into()]),
            ("music_file".into(), vec![format!("file:{name}")]),
            ("music_minutes".into(), vec!["5".into()]),
        ]);
        desk.web_action(browser::Action::SaveBell(fields.clone())).unwrap();
        let saved = Schedule::load(&path).unwrap();
        let music = saved.bells[0].before_music();
        assert_eq!(music.minutes, 5);
        assert!(matches!(music.source, schedule::MusicSource::File(path) if path == root.path().join("Music").join(name)));
        assert!(desk.console.prefs.tracks.is_empty());
        fields.insert("music_file".into(), vec!["file:../outside.wav".into()]);
        assert!(web_before_music(&desk.console.library, &fields, &saved.bells[0]).is_err());
    }

    #[test]
    fn uploaded_bell_sound_can_replace_every_saved_sound_without_changing_the_schedule() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("Config/schedule.txt");
        let library = Library::for_schedule(&path);
        let audio = include_bytes!("../assets/doorbell.wav");
        let name = "Assembly & lunch.wav";
        let stored = library::store(&library.bells, name.as_ref(), audio.as_slice()).unwrap();
        let mut fields = browser::Fields::from([("sound".into(), vec![format!("file:{name}")])]);
        let sound = web_sound(&library, &fields, None).unwrap();
        let mut schedule = Schedule::initial();
        schedule.bells[0].days = 1 << 6;
        schedule.bells[1].days = 1 << 7;
        schedule.bells[1].enabled = false;
        let previous = schedule.bells.clone();
        schedule.set_all_sounds(&sound);
        schedule.save(&path).unwrap();
        let saved = Schedule::load(&path).unwrap();
        assert_eq!(saved.bells.len(), previous.len());
        for (bell, original) in saved.bells.iter().zip(previous) {
            assert_eq!(bell.name, original.name);
            assert_eq!(bell.minute, original.minute);
            assert_eq!(bell.days, original.days);
            assert_eq!(bell.enabled, original.enabled);
            assert!(matches!(&bell.sound, Sound::File(file) if file == &stored));
        }
        fields.insert("sound".into(), vec!["file:../outside.wav".into()]);
        assert!(web_sound(&library, &fields, None).is_err());
    }

    #[test]
    fn browsed_bell_sound_is_saved_and_scheduled_from_the_bells_folder() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let source = outside.path().join("Assembly.wav");
        let audio = include_bytes!("../assets/doorbell.wav");
        fs::write(&source, audio).unwrap();
        fs::write(outside.path().join("notes.txt"), b"not a sound").unwrap();

        let mut picker = FilePicker::new(Picker::BellSound, "Browse for a bell sound");
        picker.open(outside.path().to_path_buf());
        assert_eq!(picker.entries, vec![(source.clone(), false)]);
        picker.selection = Some(source.clone());

        let path = root.path().join("Config/schedule.txt");
        let library = Library::for_schedule(&path);
        let selected = copy_bell_sound(&library, &picker.selected().unwrap()).unwrap();
        let mut schedule = Schedule::initial();
        schedule.bells[0].sound = selected;
        schedule.save(&path).unwrap();
        fs::remove_file(source).unwrap();

        let loaded = Schedule::load(&path).unwrap();
        let monday = chrono::NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        let due = schedule::Ringer::default().due(&loaded, monday, 540);
        let [(_,Sound::File(stored))] = due.as_slice() else {
            panic!("expected the custom bell")
        };
        assert_eq!(stored, &root.path().join("Bells/Assembly.wav"));
        assert_eq!(fs::read(stored).unwrap(), audio);
        if let Some(path) = std::env::var_os("BELL_TEST_CUSTOM_SOUND") {
            fs::copy(stored, path).unwrap();
        }
    }
}

#[test]
fn barix_addresses() {
    assert_eq!(barix_clients("239.10.10.1:5004\n239.10.10.1:5004\n192.0.2.2:5004").unwrap().len(), 2);
    assert!(barix_clients("239.0.0.1:0").is_err());
    assert!(barix_clients("").unwrap().is_empty());
}

#[test]
fn paging_browser_filters_files_and_keeps_folders() {
    use crate::phone::FileChoice;
    let dir = tempfile::tempdir().unwrap();
    for name in ["menu.WAV", "config.json", "notes.txt"] {
        fs::write(dir.path().join(name), b"").unwrap();
    }
    fs::create_dir(dir.path().join("Recordings")).unwrap();
    for (choice, expected) in [(FileChoice::Settings, "config.json"), (FileChoice::Recording(0), "menu.WAV")] {
        let mut picker = FilePicker::new(Picker::Phone(choice), "Browse");
        picker.open(dir.path().to_owned());
        assert!(picker.uses_file_selection());
        assert_eq!(picker.entries.len(), 2);
        assert!(picker.entries[0].1);
        assert_eq!(picker.entries[1].0, dir.path().join(expected));
    }
}
