use std::{
    ffi::{c_int, c_void},
    io::{self, Read, Write},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    ptr::NonNull,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};

const RATE: c_int = 16_000;
pub(crate) const FRAME: usize = 320;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(5);
pub(crate) const FEEDBACK: &str = "Likely microphone feedback detected. Audio was stopped. Lower the speaker volume or move the microphone away from the speakers.";

pub enum Event {
    Live,
    Stopped(String),
}

pub struct LiveMicrophone {
    _guard: Option<crate::qsys::Guard>,
    session: Arc<Session>,
    events: mpsc::Receiver<Event>,
}

impl LiveMicrophone {
    pub fn start(_guard:Option<crate::qsys::Guard>) -> io::Result<Self> {
        let session = Arc::new(Session {
            stopping: AtomicBool::new(false),
            children: Mutex::new(Vec::new()),
            last_input: Mutex::new(Instant::now()),
        });
        let worker = session.clone();
        let (send, events) = mpsc::channel();
        std::thread::Builder::new()
            .name("live microphone".into())
            .spawn(move || {
                let result = run(&worker, &send);
                if let Err(error) = result {
                    if !worker.stopping.load(Ordering::Relaxed) {
                        let _ = send.send(Event::Stopped(error.to_string()));
                    }
                }
                worker.stop();
                let children = std::mem::take(&mut *worker.children.lock().unwrap());
                for mut child in children {
                    let _ = child.wait();
                }
            })?;
        Ok(Self { session, events, _guard })
    }

    pub fn poll(&self) -> Option<Event> {
        self.events.try_recv().ok().or_else(|| {
            (self.session.last_input.lock().unwrap().elapsed() >= STARTUP_TIMEOUT).then(|| {
                Event::Stopped("The microphone is not sending audio. Check the input and microphone access in Windows Sound settings.".into())
            })
        })
    }
}

impl Drop for LiveMicrophone {
    fn drop(&mut self) {
        self.session.stop();
    }
}

struct Session {
    stopping: AtomicBool,
    children: Mutex<Vec<Child>>,
    last_input: Mutex<Instant>,
}

impl Session {
    fn launch(
        &self,
        command: &mut Command,
    ) -> io::Result<(Option<ChildStdin>, Option<ChildStdout>)> {
        let mut children = self.children.lock().unwrap();
        if self.stopping.load(Ordering::Relaxed) {
            return Err(io::Error::from(io::ErrorKind::Interrupted));
        }
        let mut child = command.stderr(Stdio::null()).spawn()?;
        let pipes = (child.stdin.take(), child.stdout.take());
        children.push(child);
        Ok(pipes)
    }

    fn stop(&self) {
        self.stopping.store(true, Ordering::Relaxed);
        for child in self.children.lock().unwrap().iter_mut() {
            let _ = child.kill();
        }
    }
}

fn audio_commands(_: &Session)->io::Result<(Command,Command)>{
 Ok((crate::helper("capture"),crate::helper("monitor")))
}

#[cfg(test)]
fn property<'a>(info: &'a str, key: &str) -> Option<&'a str> {
    info.lines().find_map(|line| {
        let (name, value) = line.trim().trim_start_matches('*').trim().split_once('=')?;
        (name.trim() == key).then(|| value.trim().trim_matches('"'))
    })
}

#[cfg(test)]
fn valid_input(name: &str) -> bool {
    !name.is_empty() && !name.contains(['\r', '\n']) && !name.ends_with(".monitor")
}

fn run(session: &Session, events: &mpsc::Sender<Event>) -> io::Result<()> {
    let (mut capture, mut playback) = audio_commands(session)?;
    let (output, _) = session
        .launch(playback.stdin(Stdio::piped()).stdout(Stdio::null()))
        .map_err(|error| io::Error::other(format!("Could not open the audio output: {error}")))?;
    let (_, input) = session
        .launch(capture.stdin(Stdio::null()).stdout(Stdio::piped()))
        .map_err(|error| io::Error::other(format!("Could not open the microphone: {error}")))?;
    let (mut input, mut output) = (input.unwrap(), output.unwrap());
    let mut echo = Echo::load();
    let mut guard = FeedbackGuard::new();
    let mut ready = false;
    let mut received = [0u8; FRAME * 2];
    let mut mic = [0i16; FRAME];
    let mut clean = [0i16; FRAME];
    let mut played = [0i16; FRAME];
    let mut level = OutputLevel::default();
    while !session.stopping.load(Ordering::Relaxed) {
        input.read_exact(&mut received).map_err(|_| {
            io::Error::other("The microphone stopped sending audio. Check the input and microphone access in Windows Sound settings.")
        })?;
        *session.last_input.lock().unwrap() = Instant::now();
        for (sample, bytes) in mic.iter_mut().zip(received.chunks_exact(2)) {
            *sample = i16::from_le_bytes([bytes[0], bytes[1]]);
        }
        if guard.sustained_tone(&mic) {
            return Err(io::Error::other(FEEDBACK));
        }
        if let Some(echo) = &mut echo {
            echo.cancel(&mic, &played, &mut clean);
        } else {
            clean = mic;
        }
        for ((sample, prior), bytes) in clean
            .iter()
            .zip(&mut played)
            .zip(received.chunks_exact_mut(2))
        {
            *prior = level.apply(*sample, &guard);
            bytes.copy_from_slice(&prior.to_le_bytes());
        }
        output.write_all(&received).map_err(|_| {
            io::Error::other("The microphone is available, but the audio output stopped. Check Windows Sound settings.")
        })?;
        if !ready {
            ready = true;
            let _ = events.send(Event::Live);
        }
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct OutputLevel {
    previous: f32,
    highpass: f32,
}

impl OutputLevel {
    pub(crate) fn apply(&mut self, sample: i16, guard: &FeedbackGuard) -> i16 {
        let current = f32::from(sample);
        self.highpass = 0.943 * (self.highpass + current - self.previous);
        self.previous = current;
        // Attenuate a possible howl before the stop threshold is reached.
        let gain = if guard.frames >= 3 { 0.07 } else { 0.25 };
        (self.highpass * gain).clamp(-5000.0, 5000.0) as i16
    }
}

pub(crate) struct FeedbackGuard {
    window: [f32; FRAME],
    bins: [f32; 115],
    previous: Option<usize>,
    frames: u8,
}

impl FeedbackGuard {
    pub(crate) fn new() -> Self {
        Self {
            window: std::array::from_fn(|i| {
                0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / FRAME as f32).cos()
            }),
            bins: std::array::from_fn(|i| {
                2.0 * (std::f32::consts::TAU * (i + 6) as f32 / FRAME as f32).cos()
            }),
            previous: None,
            frames: 0,
        }
    }

    pub(crate) fn sustained_tone(&mut self, mic: &[i16; FRAME]) -> bool {
        let windowed: [f32; FRAME] = std::array::from_fn(|i| f32::from(mic[i]) * self.window[i]);
        let energy: f32 = windowed.iter().map(|v| v * v).sum();
        let peak = if energy > 145_000_000.0 {
            self.bins
                .iter()
                .enumerate()
                .map(|(index, &coefficient)| {
                    let (mut older, mut previous) = (0.0, 0.0);
                    for &sample in &windowed {
                        let next = sample + coefficient * previous - older;
                        older = previous;
                        previous = next;
                    }
                    (
                        index,
                        previous * previous + older * older - coefficient * older * previous,
                    )
                })
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .filter(|&(_, power)| power > 0.44 * energy * FRAME as f32 / 2.0)
                .map(|(bin, _)| bin)
        } else {
            None
        };

        self.frames = match (self.previous, peak) {
            (Some(old), Some(new)) if old.abs_diff(new) <= 1 => self.frames.saturating_add(1),
            (_, Some(_)) => 1,
            _ => 0,
        };
        self.previous = peak;
        self.frames >= 8
    }
}

type EchoCancel = unsafe extern "C" fn(*mut c_void, *const i16, *const i16, *mut i16);
type EchoDestroy = unsafe extern "C" fn(*mut c_void);

struct Echo {
    _library: libloading::Library,
    state: NonNull<c_void>,
    process: EchoCancel,
    destroy: EchoDestroy,
}

impl Echo {
    fn load() -> Option<Self> {
        // Match the stable libspeexdsp ABI. Keep the library alive as long as its state and callbacks.
        unsafe {
            let library = libloading::Library::new(crate::runtime().join("libspeexdsp-1.dll")).ok()?;
            let init = *library
                .get::<unsafe extern "C" fn(c_int, c_int) -> *mut c_void>(
                    b"speex_echo_state_init\0",
                )
                .ok()?;
            let control = *library
                .get::<unsafe extern "C" fn(*mut c_void, c_int, *mut c_void) -> c_int>(
                    b"speex_echo_ctl\0",
                )
                .ok()?;
            let process = *library
                .get::<EchoCancel>(b"speex_echo_cancellation\0")
                .ok()?;
            let destroy = *library
                .get::<EchoDestroy>(b"speex_echo_state_destroy\0")
                .ok()?;
            let state = NonNull::new(init(FRAME as c_int, RATE / 5))?;
            let echo = Self {
                _library: library,
                state,
                process,
                destroy,
            };
            let mut rate = RATE;
            const SET_SAMPLING_RATE: c_int = 24;
            (control(
                state.as_ptr(),
                SET_SAMPLING_RATE,
                (&mut rate as *mut c_int).cast(),
            ) == 0)
                .then_some(echo)
        }
    }

    fn cancel(&mut self, mic: &[i16; FRAME], played: &[i16; FRAME], output: &mut [i16; FRAME]) {
        // All three buffers match the frame length used when creating the state.
        unsafe {
            (self.process)(
                self.state.as_ptr(),
                mic.as_ptr(),
                played.as_ptr(),
                output.as_mut_ptr(),
            );
        }
    }
}

impl Drop for Echo {
    fn drop(&mut self) {
        // This object owns the echo state, and its library is still loaded.
        unsafe {
            (self.destroy)(self.state.as_ptr());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(frequency: f32, offset: usize) -> [i16; FRAME] {
        std::array::from_fn(|i| {
            (8000.0 * (std::f32::consts::TAU * frequency * (i + offset) as f32 / RATE as f32).sin())
                as i16
        })
    }

    #[test]
    fn mutes_on_a_sustained_howl_but_not_on_changing_tones() {
        let mut guard = FeedbackGuard::new();
        for frame in 0..7 {
            assert!(!guard.sustained_tone(&tone(1133.0, frame * FRAME)));
        }
        assert!(guard.sustained_tone(&tone(1133.0, 7 * FRAME)));
        assert!(!guard.sustained_tone(&[0; FRAME]));
        for frame in 0..32 {
            assert!(!guard.sustained_tone(&tone(350.0 + (frame % 9) as f32 * 120.0, frame * FRAME)));
        }
    }

    #[test]
    fn uses_audio_sources_without_accepting_a_monitor_name() {
        let info = " * media.class = \"Audio/Source\"\n * node.name = \"alsa_input.mic\"\n";
        assert_eq!(property(info, "media.class"), Some("Audio/Source"));
        assert!(valid_input(property(info, "node.name").unwrap()));
        assert!(!valid_input("alsa_output.speakers.monitor"));
        assert!(!valid_input(""));
    }
}
