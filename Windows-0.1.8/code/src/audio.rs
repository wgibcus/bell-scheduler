use crate::schedule::Sound;
use std::{
    io::{Read, Write},
    net::{SocketAddr, UdpSocket},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};

const RATE: u32 = 22_050;
const NOTES: [[(f32, f32); 2]; 3] = [
    [(523.25, 0.0), (783.99, 0.26)],
    [(880.0, 0.0), (1318.5, 0.15)],
    [(659.3, 0.0), (659.3, 0.45)],
];

pub struct Player {
    queue: mpsc::Sender<Vec<(String,Sound)>>,
    pending: Arc<AtomicU32>,
}

impl Player {
    pub fn send(&self, sounds: Vec<(String,Sound)>) {
        self.pending.fetch_add(1, Ordering::AcqRel);
        if self.queue.send(sounds).is_err() {
            self.pending.fetch_sub(1, Ordering::AcqRel);
        }
    }

    pub fn busy(&self) -> bool {
        self.pending.load(Ordering::Acquire) != 0
    }
}

pub fn player(remote: Remote) -> (Player, mpsc::Receiver<String>) {
    let (queue, incoming) = mpsc::channel::<Vec<(String,Sound)>>();
    let (messages, errors) = mpsc::channel();
    let pending = Arc::new(AtomicU32::new(0));
    let playing = pending.clone();
    std::thread::spawn(move || {
        for batch in incoming {
            for (key,sound) in batch {
                let remote = remote.route(&key);
                if sound != Sound::Silent {
                    let config = remote.qsys.lock().unwrap().clone();
                    match config.scheduled_page(&key) {
                        Ok(true) => continue,
                        Ok(false) => (),
                        Err(e) => { let _ = messages.send(format!("Scheduled page failed. {e}")); continue; }
                    }
                }
                if let Err(error) = play(sound, &remote) {
                    let _ = messages.send(format!("Could not play the bell. {error}"));
                    break;
                }
            }
            playing.fetch_sub(1, Ordering::AcqRel);
        }
    });
    (Player { queue, pending }, errors)
}

fn play(sound: Sound, remote: &Remote) -> std::io::Result<()> {
    match sound {
        Sound::Silent => Ok(()),
        Sound::File(file) => play_custom_sound(&file, remote),
        Sound::BuiltIn(index) => {
            let clip = bell_clip(index)?;
            run(clip.path(), remote)
        }
    }
}

fn bell_clip(index: u8) -> std::io::Result<tempfile::NamedTempFile> {
    let kind = if index == 6 { ".mp3" } else { ".wav" };
    let mut clip = tempfile::Builder::new().prefix("bell-").suffix(kind).tempfile()?;
    match index {
        6 => clip.write_all(include_bytes!("../assets/australian-school-bell.mp3"))?,
        3 => clip.write_all(include_bytes!("../assets/school-bell.wav"))?,
        4 => clip.write_all(include_bytes!("../assets/doorbell.wav"))?,
        5 => clip.write_all(include_bytes!("../assets/church-bell.wav"))?,
        _ => clip.write_all(&wave(NOTES[index as usize]))?,
    }
    Ok(clip)
}

pub(crate) struct ManualBell {
    player: Playback,
    _clip: Option<tempfile::NamedTempFile>,
    cancelled: Arc<AtomicBool>,
}

impl ManualBell {
    pub(crate) fn play(sound: Sound, remote: &Remote) -> std::io::Result<Self> {
        let (path, clip) = match sound {
            Sound::File(path) => (path, None),
            Sound::BuiltIn(index) => {
                let clip = bell_clip(index)?;
                (clip.path().to_owned(), Some(clip))
            }
            Sound::Silent => return Err(std::io::Error::other("Choose an audible bell sound.")),
        };
        let cancelled = Arc::new(AtomicBool::new(false));
        let player = remote.play_file(&path, Some(cancelled.clone()))?;
        Ok(Self { player, _clip: clip, cancelled })
    }

    pub(crate) fn finished(&mut self) -> std::io::Result<bool> {
        match self.player.try_wait()? {
            None => Ok(false),
            Some(status) if status.success() => Ok(true),
            Some(_) => Err(std::io::Error::other("Could not play the bell sound.")),
        }
    }
}

impl Drop for ManualBell {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        let _ = self.player.kill();
        let _ = self.player.wait();
    }
}

fn play_custom_sound(path: &Path, remote: &Remote) -> std::io::Result<()> {
    // Decode custom formats before playback. A raw player could treat an MP3 as noise.
    let result =
        remote.play(path).and_then(|mut child| {
            child.wait()?.success().then_some(()).ok_or_else(|| {
                std::io::Error::other("Could not decode or play the custom bell sound.")
            })
        });
    if result.is_err() && remote.disabled() {
        let mut header = [0u8; 12];
        let waveform = std::fs::File::open(path)
            .and_then(|mut file| file.read_exact(&mut header))
            .is_ok()
            && &header[..4] == b"RIFF"
            && &header[8..] == b"WAVE";
        if waveform {
            return run(path, remote);
        }
    }
    result
}

fn run(path: &Path, remote: &Remote) -> std::io::Result<()> {
    if remote.play(path)?.wait()?.success(){Ok(())}else{Err(std::io::Error::other("Check the Windows audio output."))}
}

fn wave(notes: [(f32, f32); 2]) -> Vec<u8> {
    encode_wave(RATE * 3 / 2, |frame| {
        let time = frame as f32 / RATE as f32;
        let mut amplitude = 0.0;
        for (frequency, delay) in notes {
            if time < delay {
                continue;
            }
            let age = time - delay;
            let phase = std::f32::consts::TAU * frequency * age;
            let envelope = (180.0 * age).min(1.0) * (-5.0 * age).exp();
            amplitude += envelope * (phase.sin() + (2.01 * phase).sin() * 0.24);
        }
        (amplitude * 9000.0) as i16
    })
}

fn encode_wave(frames: u32, sample: impl Fn(u32) -> i16) -> Vec<u8> {
    let bytes = frames * 2;
    let mut wave = Vec::with_capacity(bytes as usize + 44);
    wave.extend_from_slice(b"RIFF");
    wave.extend((bytes + 36).to_le_bytes());
    wave.extend_from_slice(b"WAVEfmt ");
    wave.extend(16_u32.to_le_bytes());
    wave.extend_from_slice(&[1, 0, 1, 0]);
    wave.extend(RATE.to_le_bytes());
    wave.extend((2 * RATE).to_le_bytes());
    wave.extend_from_slice(&[2, 0, 16, 0]);
    wave.extend_from_slice(b"data");
    wave.extend(bytes.to_le_bytes());

    for frame in 0..frames {
        wave.extend(sample(frame).to_le_bytes());
    }
    wave
}

#[derive(Clone, Default)]
pub struct Remote {
    pub qsys: Arc<Mutex<crate::qsys::Config>>,
    key:String,
    destinations: Arc<Mutex<(Vec<SocketAddr>, Vec<SocketAddr>,crate::barix::Config)>>,
    sequence: Arc<AtomicU32>,
}

// Remote::output worker at 0x9d9b40 in the pre-Barix Linux desktop.
const REMOTE_HZ: u64 = 44_100;
const PACKET_FRAMES: u32 = 220;
const PCM_BYTES: usize = PACKET_FRAMES as usize * 2 * 2;
const WINDOWS_HEADER: usize = 8;
const RTP_BYTES: usize = 12 + PCM_BYTES;

struct Rtp {
    sequence: u16,
    timestamp: u32,
    source: u32,
    first: bool,
}

impl Rtp {
    fn packet(&mut self, pcm: &[u8; PCM_BYTES]) -> [u8; RTP_BYTES] {
        let mut data = [0; RTP_BYTES];
        data[0] = 0x80;
        data[1] = if self.first { 0x80 | 10 } else { 10 };
        self.first = false;
        data[2..4].copy_from_slice(&self.sequence.to_be_bytes());
        data[4..8].copy_from_slice(&self.timestamp.to_be_bytes());
        data[8..12].copy_from_slice(&self.source.to_be_bytes());
        data[12..].copy_from_slice(pcm);
        for sample in data[12..].chunks_exact_mut(2) {
            sample.swap(0, 1);
        }
        self.sequence = self.sequence.wrapping_add(1);
        self.timestamp = self.timestamp.wrapping_add(PACKET_FRAMES);
        data
    }
}

#[test]
fn barix_stereo() {
    let mut stream = Rtp { sequence: 65535, timestamp: 1, source: 3, first: true };
    let mut pcm = [0; 880];
    pcm[..4].copy_from_slice(&[1,2,3,4]);
    assert_eq!(&stream.packet(&pcm)[..16], &[128,138,255,255,0,0,0,1,0,0,0,3,2,1,4,3]);
    assert_eq!(&stream.packet(&pcm)[..8], &[128,10,0,0,0,0,0,221]);
}

pub struct Playback(pub(crate) Child,pub(crate) Option<crate::qsys::Guard>);
impl std::ops::Deref for Playback {
    type Target=Child;
    fn deref(&self)->&Child{&self.0}
}
impl std::ops::DerefMut for Playback {
    fn deref_mut(&mut self)->&mut Child{&mut self.0}
}
impl Drop for Playback{
    fn drop(&mut self){
        if self.1.is_some() && matches!(self.0.try_wait(),Ok(None)){
            let _=self.0.kill();
            let _=self.0.wait();
        }
    }
}
impl Remote {
    pub fn route(&self,key:&str)->Self{Self{key:key.into(),..self.clone()}}

    pub fn configure(&self, windows: &[SocketAddr], barix: &[SocketAddr],config:&crate::barix::Config) {
        *self.destinations.lock().unwrap() = (windows.to_vec(), barix.to_vec(),config.clone());
    }

    fn disabled(&self) -> bool {
        let lists = self.destinations.lock().unwrap();
        lists.0.is_empty() && lists.1.is_empty() && !self.qsys.lock().unwrap().enabled
    }

    pub fn play(&self, path: &Path) -> std::io::Result<Playback> {
        self.play_file(path, None)
    }

    pub(crate) fn play_file(&self, path: &Path, cancelled: Option<Arc<AtomicBool>>) -> std::io::Result<Playback> {
        let path = path.canonicalize()?;
        let mut cmd=crate::helper("file");
        cmd.arg(path);
        cmd.stdin(Stdio::null());
        self.output(cmd, cancelled)
    }

    pub(crate) fn play_microphone_pcm(&self) -> std::io::Result<Playback> {
        let mut cmd=crate::helper("stream");
        cmd.stdin(Stdio::piped());
        self.output(cmd, None)
    }

    fn output(&self, mut cmd: Command, cancelled: Option<Arc<AtomicBool>>) -> std::io::Result<Playback> {
        let guard=self.qsys.lock().unwrap().clone().open(&self.key)?;
        let (clients, addresses, config) = self.destinations.lock().unwrap().clone();
        let barix=config.outputs(&self.key,&addresses);
        cmd.stderr(Stdio::null());
        if clients.is_empty() && barix.is_empty() {
            return cmd
                .arg("local")
                .stdout(Stdio::null())
                .spawn().map(|c|Playback(c,guard));
        }
        let mut child = cmd.arg("mirror")
            .stdout(Stdio::piped())
            .spawn()?;
        let mut output = child.stdout.take().unwrap();
        let sequence = self.sequence.clone();
        std::thread::spawn(move || {
            let v4 = UdpSocket::bind("0.0.0.0:0").ok();
            if let Some(s)=&v4 {let _=s.set_multicast_ttl_v4(config.ttl());}
            let v6 = UdpSocket::bind("[::]:0").ok();
            let mut stream = Rtp { sequence: rand::random(), timestamp: rand::random(), source: rand::random(), first: true };
            let mut packet = [0u8; WINDOWS_HEADER + PCM_BYTES];
            packet[..4].copy_from_slice(b"BSA1");
            let mut sent_frames = 0u64;
            let mut start = None;
            while output.read_exact(&mut packet[WINDOWS_HEADER..]).is_ok() {
                let clock = *start.get_or_insert_with(Instant::now);
                let when = Duration::from_secs_f64(sent_frames as f64 / REMOTE_HZ as f64);
                std::thread::sleep(when.saturating_sub(clock.elapsed()));
                if cancelled.as_ref().is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                    break;
                }
                packet[4..8]
                    .copy_from_slice(&sequence.fetch_add(1, Ordering::Relaxed).to_le_bytes());
                for addr in &clients {
                    if let Some(socket) = if addr.is_ipv4() { &v4 } else { &v6 } {
                        let _ = socket.send_to(&packet, addr);
                    }
                }
                if !barix.is_empty() {
                    if let Some(socket) = &v4 {
                        let rtp = stream.packet(packet[WINDOWS_HEADER..].try_into().unwrap());
                        for addr in &barix {
                            let _ = socket.send_to(&rtp, addr);
                        }
                    }
                }
                sent_frames += u64::from(PACKET_FRAMES);
            }
        });
        Ok(Playback(child,guard))
    }
}

pub fn alarm_file() -> std::io::Result<tempfile::NamedTempFile> {
    let mut file = tempfile::Builder::new().suffix(".wav").tempfile()?;
    file.write_all(include_bytes!("../assets/australian-evacuation-tone.wav"))?;
    Ok(file)
}

#[test]
fn default_sounds_are_the_supplied_recordings_and_decode() {
    use crate::{preferences::Preferences, schedule::{Schedule, DEFAULT_SOUND, SOUNDS}};
    let supplied = Sound::BuiltIn(DEFAULT_SOUND);
    assert_eq!(supplied.title(), "Australian school bell");
    assert!(Preferences::default().ring_now_sound() == supplied);
    assert!(Schedule::initial().bells.iter().all(|bell| bell.sound == supplied));
    // 8000 samples a second, two bytes each.
    let seconds = |path: &Path| {
        let decoded = crate::helper("decode").arg(path).output().unwrap();
        assert!(decoded.status.success());
        decoded.stdout.len() as f32 / 16_000.0
    };
    assert!((6.5..7.5).contains(&seconds(bell_clip(DEFAULT_SOUND).unwrap().path())));
    assert!((5.3..5.7).contains(&seconds(alarm_file().unwrap().path())));
    for index in 0..SOUNDS.len() as u8 {
        assert!(seconds(bell_clip(index).unwrap().path()) > 1.0);
    }
}

#[test]
#[cfg(target_os = "linux")]
#[ignore = "requires permission to bind loopback UDP sockets"]
fn both_remote_protocols() {
    let windows = UdpSocket::bind("127.0.0.1:0").unwrap();
    let barix = UdpSocket::bind("127.0.0.1:0").unwrap();
    let remote = Remote::default();
    remote.configure(&[windows.local_addr().unwrap()], &[barix.local_addr().unwrap()],&Default::default());
    let mut cmd = Command::new("sh");
    cmd.args(["-c", "head -c 880 /dev/zero"]);
    assert!(remote.output(cmd, None).unwrap().wait().unwrap().success());
    let mut buf = [0; 1000];
    for (socket, size, prefix) in [
        (windows, 888, &b"BSA1"[..]),
        (barix, 892, &[128, 138][..]),
    ] {
        socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        assert_eq!(socket.recv(&mut buf).unwrap(), size);
        assert!(buf.starts_with(prefix));
    }
}
