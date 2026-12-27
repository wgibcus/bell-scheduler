use std::{
    io,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

pub(crate) const AUSTRALIAN_MELO: usize = 4;

fn bundled_voice_folders(name: &str) -> impl Iterator<Item = PathBuf> + '_ {
    let executable = std::env::current_exe().ok();
    executable
        .as_deref()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .into_iter()
        .chain([PathBuf::from(env!("CARGO_MANIFEST_DIR"))])
        .map(move |root| root.join("assets/voices").join(name))
}

pub(crate) fn melo_folder() -> Option<PathBuf> {
    bundled_voice_folders("melotts")
        .find(|folder| {
            [

                "model.onnx",
                "lexicon.txt",
                "tokens.txt",
            ]
            .iter()
            .all(|file| folder.join(file).is_file())
        })
}

pub(crate) fn synthesize_melo(message: &str) -> io::Result<(Child, tempfile::NamedTempFile)> {
    let folder = melo_folder()
        .ok_or_else(|| io::Error::other("MeloTTS Australian English is not installed."))?;
    let clip = tempfile::Builder::new().suffix(".wav").tempfile()?;
    let child = crate::helper("tts")
        .current_dir(&folder)
        .args([
            "--vits-model=model.onnx",
            "--vits-lexicon=lexicon.txt",
            "--vits-tokens=tokens.txt",
            // MeloTTS-English maps EN-AU to speaker 3.
            "--sid=3",
            "--num-threads=2",
        ])
        .arg(format!("--output-filename={}", clip.path().display()))
        .arg(format!(" {}", message.trim()))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok((child, clip))
}

pub(crate) const KOKORO_EMMA: usize = 5;
pub(crate) const KOKORO_GEORGE: usize = 6;

pub(crate) fn kokoro_speaker(voice: usize) -> Option<u8> {
    match voice {
        KOKORO_EMMA => Some(21),
        KOKORO_GEORGE => Some(26),
        _ => None,
    }
}

fn kokoro_root() -> io::Result<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::home_dir().map(|home| home.join(".local/share")))
        .map(|data| data.join("Bell Scheduler/Voices"))
        .ok_or_else(|| io::Error::other("Could not find the local voice installation folder."))
}

pub(crate) fn kokoro_folder() -> Option<PathBuf> {
    let installed = kokoro_root().ok().map(|root| root.join("kokoro"));
    bundled_voice_folders("kokoro").chain(installed).find(|folder| {
        [
            "model/model.onnx",
            "model/voices.bin",
            "model/tokens.txt",
            "model/lexicon-gb-en.txt",
        ]
        .iter()
        .all(|file| folder.join(file).is_file())
            && kokoro_runtime(folder).is_some()
    })
}

fn kokoro_runtime(folder: &Path) -> Option<(PathBuf, PathBuf)> {
    let installed = (folder.join("bin"), folder.join("model/espeak-ng-data"));
    let shared = folder.with_file_name("librivox-au");
    [installed, (shared.join("bin"), shared.join("espeak-ng-data"))]
        .into_iter()
        .find_map(|(_bin, data)| {
            let engine = crate::runtime().join("media.py");
            (engine.is_file() && data.is_dir()).then_some((engine, data))
        })
}

pub(crate) fn install_kokoro() -> std::sync::mpsc::Receiver<io::Result<()>> {
    let (reply, result) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let outcome=kokoro_folder().map(|_|()).ok_or_else(||io::Error::other("Restore the bundled Windows voice files to enable Kokoro."));
        let _ = reply.send(outcome);
    });
    result
}

fn kokoro_command(folder: &Path, speaker: u8, message: &str, output: &Path) -> Command {
    let (_engine, data) = kokoro_runtime(folder).unwrap_or_else(|| {
        (folder.join("bin/sherpa-onnx-offline-tts"), folder.join("model/espeak-ng-data"))
    });
    let mut command = crate::helper("tts");
    command
        .current_dir(folder)
        .args([
            "--kokoro-model=model/model.onnx",
            "--kokoro-voices=model/voices.bin",
            "--kokoro-tokens=model/tokens.txt",
            "--kokoro-lexicon=model/lexicon-gb-en.txt",
            "--num-threads=2",
        ])
        .arg(format!("--kokoro-data-dir={}", data.display()))
        .arg(format!("--sid={speaker}"))
        .arg(format!("--output-filename={}", output.display()))
        .arg(format!(" {}", message.trim()))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kokoro_voices_generate_a_wav_with_distinct_speaker_ids() {
        for (voice, flag) in [(KOKORO_EMMA, "--sid=21"), (KOKORO_GEORGE, "--sid=26")] {
            let command = kokoro_command(
                Path::new("/voices/kokoro"),
                kokoro_speaker(voice).unwrap(),
                "Test message.",
                Path::new("/tmp/announcement.wav"),
            );
            assert!(command.get_args().any(|value| value == flag));
            assert!(command
                .get_args()
                .any(|value| value == "--output-filename=/tmp/announcement.wav"));
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum PreparedVoice {
    Kokoro(u8),
    Librivox(u8),
}

pub(crate) fn prepared_voice(voice: usize) -> Option<PreparedVoice> {
    if let Some(speaker) = kokoro_speaker(voice) {
        return Some(PreparedVoice::Kokoro(speaker));
    }
    voice
        .checked_sub(7)
        .filter(|&speaker| speaker < 10)
        .map(|speaker| PreparedVoice::Librivox(speaker as u8))
}

pub(crate) const LIBRIVOX_CREDIT: &str =
    "LibriVox AU by DataCraftsmanAustralia · CC BY 4.0 · based on Jenny (Dioco)";
pub(crate) const LIBRIVOX_ATTRIBUTION: &str =
    "https://huggingface.co/DataCraftsmanAustralia/piper-en_AU-librivox-medium/blob/main/ATTRIBUTION.md";

fn librivox_folder() -> Option<PathBuf> {
    bundled_voice_folders("librivox-au")
        .find(|folder| {
            crate::runtime().join("media.py").is_file()
                && folder.join("model.onnx").is_file()
        })
}

impl PreparedVoice {
    fn cache_key(self) -> (&'static str, u8) {
        match self {
            Self::Kokoro(id) => ("kokoro-v1.0-gb", id),
            Self::Librivox(id) => ("librivox-au-v1", id),
        }
    }

    pub(crate) fn engine_folder(self) -> Option<PathBuf> {
        match self {
            Self::Kokoro(_) => kokoro_folder(),
            Self::Librivox(_) => librivox_folder(),
        }
    }

    pub(crate) fn fallback_is_female(self) -> bool {
        match self {
            Self::Kokoro(id) => id == 21,
            Self::Librivox(id) => matches!(id, 1 | 2 | 3 | 7 | 8 | 9),
        }
    }

    pub(crate) fn synthesize(self, message: &str) -> io::Result<(Child, tempfile::NamedTempFile)> {
        let folder = self
            .engine_folder()
            .ok_or_else(|| io::Error::other("The voice files are unavailable."))?;
        let clip = tempfile::Builder::new().suffix(".wav").tempfile()?;
        let child = self.command(&folder, message, clip.path()).spawn()?;
        Ok((child, clip))
    }

    fn command(self, root: &Path, message: &str, output: &Path) -> Command {
        match self {
            Self::Kokoro(id) => kokoro_command(root, id, message, output),
            Self::Librivox(id) => {
                let mut command = crate::helper("tts");
                command
                    .current_dir(root)
                    .args([
                        "--vits-model=model.onnx",
                        "--vits-tokens=tokens.txt",
                        "--vits-data-dir=espeak-ng-data",
                        "--num-threads=2",
                    ])
                    .arg(format!("--sid={id}"))
                    .arg(format!("--output-filename={}", output.display()))
                    .arg(format!(" {}", message.trim()))
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                command
            }
        }
    }
}

pub(crate) struct PreparedVoices {
    folder: PathBuf,
    job: Option<std::sync::mpsc::Receiver<io::Result<()>>>,
    next_check: std::time::Instant,
    failed: Option<(PathBuf, std::time::Instant, String)>,
    working_on: Option<PathBuf>,
}

impl PreparedVoices {
    pub(crate) fn new(settings: &Path) -> Self {
        Self {
            folder: settings.with_file_name("Announcement WAVs"),
            job: None,
            next_check: std::time::Instant::now(),
            failed: None,
            working_on: None,
        }
    }

    pub(crate) fn path(&self, voice: PreparedVoice, message: &str) -> PathBuf {
        let (engine, speaker) = voice.cache_key();
        let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
        hash.update(engine.as_bytes());
        hash.update(&[speaker]);
        hash.update(message.trim().as_bytes());
        let fingerprint = hash
            .finish()
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let prefix = match voice {
            PreparedVoice::Kokoro(_) => "kokoro",
            PreparedVoice::Librivox(_) => engine,
        };
        self.folder
            .join(format!("{prefix}-{speaker}-{fingerprint}.wav"))
    }

    pub(crate) fn ready(&self, voice: PreparedVoice, message: &str) -> Option<PathBuf> {
        let path = self.path(voice, message);
        usable_wave(&path).then_some(path)
    }

    pub(crate) fn status(&self) -> Option<&str> {
        if self.job.is_some() {
            Some("Preparing announcement WAV files…")
        } else {
            self.failed.as_ref().map(|(_, _, message)| message.as_str())
        }
    }

    pub(crate) fn tick<'a>(
        &mut self,
        messages: impl Iterator<Item = &'a crate::preferences::Announcement>,
    ) {
        use std::sync::mpsc::TryRecvError;
        use std::time::{Duration, Instant};
        if let Some(job) = &self.job {
            let result = match job.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    Err(io::Error::other("Audio preparation stopped."))
                }
            };
            if let (Some(path), Err(error)) = (self.working_on.take(), result) {
                self.failed = Some((
                    path,
                    Instant::now(),
                    format!("Could not prepare an announcement WAV. {error}"),
                ));
            }
            self.job = None;
        }
        if self
            .failed
            .as_ref()
            .is_some_and(|(_, at, _)| at.elapsed() >= Duration::from_secs(30))
        {
            self.failed = None;
        }
        if Instant::now() < self.next_check {
            return;
        }
        self.next_check = Instant::now() + Duration::from_secs(1);
        let next = messages
            .filter_map(|announcement| {
                let message = announcement.message.trim();
                let voice = prepared_voice(announcement.voice)?;
                (!message.is_empty()).then(|| (voice, message, self.path(voice, message)))
            })
            .filter(|(_, _, path)| {
                !usable_wave(path)
                    && !self
                        .failed
                        .as_ref()
                        .is_some_and(|(failed, _, _)| failed == path)
            })
            .find_map(|(voice, message, path)| {
                Some((voice.engine_folder()?, voice, message, path))
            });
        let Some((engine, voice, message, path)) = next else {
            return;
        };
        let message = message.to_owned();
        let destination = path.clone();
        let (reply, result) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = reply.send(prepare_wave(&destination, &engine, voice, &message));
        });
        self.working_on = Some(path);
        self.job = Some(result);
    }
}

pub(crate) fn usable_wave(path: &Path) -> bool {
    use std::io::Read as _;
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut header = [0; 12];
    file.metadata().is_ok_and(|meta| meta.len() > 44)
        && file.read_exact(&mut header).is_ok()
        && &header[..4] == b"RIFF"
        && &header[8..] == b"WAVE"
}

fn prepare_wave(path: &Path, engine: &Path, voice: PreparedVoice, message: &str) -> io::Result<()> {
    let folder = path
        .parent()
        .ok_or_else(|| io::Error::other("Missing WAV folder."))?;
    std::fs::create_dir_all(folder)?;
    let lock = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(folder.join(".prepare.lock"))?;
    lock.lock()?;
    if usable_wave(path) {
        return Ok(());
    }
    let temp = tempfile::Builder::new()
        .suffix(".wav")
        .tempfile_in(folder)?;
    let mut child = voice.command(engine, message, temp.path()).spawn()?;
    let start = std::time::Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() || !usable_wave(temp.path()) {
                return Err(io::Error::other(
                    "The voice engine did not produce a playable WAV file.",
                ));
            }
            temp.persist(path)?;
            return Ok(());
        }
        if start.elapsed() >= std::time::Duration::from_secs(120) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::other(
                "The voice engine took too long to generate the WAV file.",
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

#[cfg(test)]
mod prepared_tests {
    use super::*;

    #[test]
    fn prepares_and_reuses_a_separate_wav_for_each_announcement() {
        let root=tempfile::tempdir().unwrap();
        let folder=&kokoro_folder().unwrap();
        let cache = PreparedVoices::new(&root.path().join("desktop-settings.json"));
        let first = cache.path(PreparedVoice::Kokoro(21), "First call");
        let second = cache.path(PreparedVoice::Kokoro(26), "Second call");
        assert!(cache
            .ready(PreparedVoice::Kokoro(21), "First call")
            .is_none());
        prepare_wave(&first, folder, PreparedVoice::Kokoro(21), "First call").unwrap();
        prepare_wave(&second, folder, PreparedVoice::Kokoro(26), "Second call").unwrap();
        assert_ne!(first, second);
        assert_eq!(
            cache.ready(PreparedVoice::Kokoro(21), " First call "),
            Some(first.clone())
        );
        assert_eq!(
            cache.ready(PreparedVoice::Kokoro(26), "Second call"),
            Some(second)
        );
        assert!(cache
            .ready(PreparedVoice::Kokoro(21), "Edited call")
            .is_none());
        assert!(cache
            .ready(PreparedVoice::Kokoro(26), "First call")
            .is_none());

        prepare_wave(&first, folder, PreparedVoice::Kokoro(21), "First call").unwrap();
    }
}
