use eframe::egui::{self, Ui};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, VecDeque},
    io::{self, Write},
    net::{Ipv4Addr, SocketAddr, UdpSocket},
    path::PathBuf,
    process::Stdio,
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};
#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Zone {
    digit: u8,
    name: String,
    menu_text: String,
}
#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Caller {
    extension: String,
    name: String,
    enabled: bool,
    allowed_zones: BTreeSet<u8>,
}
#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default)]
struct Speaker {
    name: String,
    address: String,
    port: u16,
    volume: u8,
    enabled: bool,
    zones: BTreeSet<u8>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Config {
    domain: String,
    pbx: String,
    port: u16,
    local: String,
    listen: u16,
    rtp: u16,
    ext: String,
    user: String,
    trust: String,
    expiry: u32,
    volume: u8,
    tone: bool,
    max: u32,
    timeout: u32,
    voice: u8,
    zones: Vec<Zone>,
    callers: Vec<Caller>,
    speakers: Vec<Speaker>,
    script: [String; 8],
    wav: [String; 8],
}
impl Default for Config {
    fn default() -> Self {
        Self {
            domain: String::new(),
            pbx: String::new(),
            port: 5060,
            local: String::new(),
            listen: 5070,
            rtp: 31000,
            ext: "7900".into(),
            user: String::new(),
            trust: String::new(),
            expiry: 120,
            volume: 70,
            tone: true,
            max: 180,
            timeout: 10,
            voice: 1,
            zones: [
                "Everywhere",
                "Neighbourhood 1",
                "Neighbourhood 2",
                "Neighbourhood 3",
                "Enterprise",
                "Hub",
                "Gymnasium and grounds",
            ]
            .iter()
            .enumerate()
            .map(|(i, n)| Zone {
                digit: i as u8,
                name: n.to_string(),
                menu_text: String::new(),
            })
            .collect(),
            callers: vec![],
            speakers: vec![],
            script: [
                "Welcome to paging. {locations} Press star to repeat or hang up to cancel.",
                "Press {number} for {name}.",
                "Ready. Speak after the tone. Hang up to finish.",
                "Please select an authorised location.",
                "No speakers are available there.",
                "No selection. Goodbye.",
                "",
                "Your time is up. Goodbye.",
            ]
            .map(String::from),
            wav: Default::default(),
        }
    }
}
fn err(s: &str) -> io::Error {
    io::Error::other(s)
}
fn ip(s: &str) -> io::Result<Ipv4Addr> {
    s.parse::<Ipv4Addr>()
        .ok()
        .filter(|x| !x.is_unspecified() && x.octets()[0] < 224)
        .ok_or_else(|| err("Enter individual IPv4 addresses."))
}
fn extension(s: &str) -> bool {
    (1..=12).contains(&s.len()) && s.bytes().all(|x| x.is_ascii_digit())
}
impl Config {
    fn validate(&self) -> io::Result<()> {
        ip(&self.pbx)?;
        ip(&self.local)?;
        if self.trust.trim().is_empty() {
            return Err(err("Specify trusted PBX addresses."));
        }
        for a in self.trust.split_whitespace() {
            ip(a)?;
        }
        if self.domain.is_empty()
            || !self
                .domain
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
            || !extension(&self.ext)
            || self.user.contains(['"', '\\', '\r', '\n'])
        {
            return Err(err("Check domain, extension and authentication ID."));
        }
        if self.listen < 1024
            || self.port == 0
            || self.rtp < 1024
            || self.rtp > 65532
            || self.rtp % 2 != 0
            || [self.port, self.rtp, self.rtp + 1].contains(&self.listen)
            || !(60..=3600).contains(&self.expiry)
            || !(3..=60).contains(&self.timeout)
            || !(15..=1800).contains(&self.max)
            || self.volume > 100
            || self.voice > 9
        {
            return Err(err(
                "Check SIP and RTP ports, voice, time limits and volume.",
            ));
        }
        let mut z = BTreeSet::new();
        for l in &self.zones {
            if l.digit > 9 || !z.insert(l.digit) || l.name.trim().is_empty() {
                return Err(err("Use a unique digit and name for each location."));
            }
        }
        if !z.contains(&0) {
            return Err(err("Location 0 must cover all speakers."));
        }
        let mut ext = BTreeSet::new();
        for c in &self.callers {
            if !extension(&c.extension)
                || !ext.insert(&c.extension)
                || !c.allowed_zones.is_subset(&z)
            {
                return Err(err("Check caller extensions and permissions."));
            }
        }
        let mut seen = BTreeSet::new();
        for d in &self.speakers {
            let addr = ip(&d.address)?;
            if d.port < 1024
                || d.port % 2 != 0
                || !seen.insert((addr, d.port))
                || d.volume > 100
                || !d.zones.is_subset(&z)
            {
                return Err(err(
                    "Use distinct speaker destinations, even RTP ports and valid locations.",
                ));
            }
        }
        Ok(())
    }
    fn allowed(&self, ext: &str, n: Option<u8>) -> bool {
        self.callers.iter().any(|c| {
            c.enabled
                && c.extension == ext
                && c.allowed_zones
                    .iter()
                    .any(|i| n.is_none_or(|d| d == *i) && self.zones.iter().any(|z| z.digit == *i))
        })
    }
    fn targets(&self, d: u8) -> impl Iterator<Item = &Speaker> {
        self.speakers
            .iter()
            .filter(move |s| s.enabled && (d == 0 || s.zones.contains(&d)))
    }
    fn render(&self, i: usize) -> String {
        let mut sorted = self.zones.iter().collect::<Vec<_>>();
        sorted.sort_by_key(|z| z.digit);
        let opts = sorted
            .into_iter()
            .map(|z| {
                if z.menu_text.is_empty() {
                    &self.script[1]
                } else {
                    &z.menu_text
                }
                .replace("{number}", &z.digit.to_string())
                .replace("{name}", &z.name)
            })
            .collect::<Vec<_>>()
            .join(" ");
        self.script[i].replace("{locations}", &opts)
    }
    fn clip(&self, i: usize) -> io::Result<Vec<i16>> {
        let mut temporary = None;
        let path = if i == 6 && !self.wav[i].is_empty() {
            PathBuf::from(&self.wav[i])
        } else if i == 6 {
            return Ok(chime());
        } else if !self.wav[i].is_empty() {
            PathBuf::from(&self.wav[i])
        } else {
            let text = self.render(i);
            if text.trim().is_empty() || text.len() > 6000 {
                return Err(err("Check prompt text length."));
            }
            let (mut child, file) =
                crate::voice::PreparedVoice::Librivox(self.voice).synthesize(&text)?;
            if !child.wait()?.success() {
                return Err(err("Prompt synthesis failed."));
            }
            let p = file.path().to_owned();
            temporary = Some(file);
            p
        };
        if !path.is_file() {
            return Err(err("Recording file not found."));
        }
        let out = crate::helper("decode").arg(path)
            .output()?;
        if !out.status.success(){return Err(err(&String::from_utf8_lossy(&out.stderr)))}
        drop(temporary);
        if !out.status.success()
            || out.stdout.is_empty()
            || out.stdout.len() > 16000 * if i == 6 { 10 } else { 180 }
        {
            return Err(err(
                "Use a valid recording up to three minutes or a tone up to ten seconds.",
            ));
        }
        Ok(out
            .stdout
            .chunks_exact(2)
            .map(|x| i16::from_le_bytes([x[0], x[1]]))
            .collect())
    }
}
fn chime() -> Vec<i16> {
    (0..6400)
        .map(|n| {
            let t = n as f64 / 8000.;
            let (x, f) = if t < 0.32 {
                (t, 660.)
            } else {
                (t - 0.40, 880.)
            };
            (6500.
                * (x / 0.015).clamp(0., 1.)
                * ((0.32 - x) / 0.03).clamp(0., 1.)
                * (std::f64::consts::TAU * f * t).sin()) as i16
        })
        .collect()
}
fn mu(x: i16) -> u8 {
    let n = (x as i32).abs().min(32635) + 132;
    let e = 24 - n.leading_zeros();
    let a = ((n >> (e + 3)) & 15) as u8;
    !((if x < 0 { 128 } else { 0 }) | (e as u8) << 4 | a)
}
fn pcm(v: u8) -> i16 {
    let x = !v;
    let n = (((x as i32 & 15) * 8 + 132) << ((x >> 4) & 7)) - 132;
    if x & 128 != 0 {
        -n as i16
    } else {
        n as i16
    }
}
struct Stream {
    seq: u16,
    ts: u32,
    id: u32,
    first: bool,
}
impl Stream {
    fn new() -> Self {
        Self {
            seq: rand::random(),
            ts: rand::random(),
            id: rand::random(),
            first: true,
        }
    }
    fn frame(&mut self, s: &UdpSocket, to: SocketAddr, data: &[i16], gain: f32) -> io::Result<()> {
        let mut b = [255; 172];
        b[0] = 128;
        b[1] = if self.first { 128 } else { 0 };
        self.first = false;
        b[2..4].copy_from_slice(&self.seq.to_be_bytes());
        b[4..8].copy_from_slice(&self.ts.to_be_bytes());
        b[8..12].copy_from_slice(&self.id.to_be_bytes());
        for (o, x) in b[12..].iter_mut().zip(data) {
            *o = mu((*x as f32 * gain).round() as i16);
        }
        self.seq = self.seq.wrapping_add(1);
        self.ts = self.ts.wrapping_add(160);
        s.send_to(&b, to)?;
        Ok(())
    }
}
fn header<'a>(msg: &'a str, key: &str) -> &'a str {
    msg.lines()
        .take_while(|l| !l.is_empty())
        .filter_map(|l| l.split_once(':'))
        .find(|(n, _)| n.eq_ignore_ascii_case(key))
        .map_or("", |(_, v)| v.trim())
}
fn sip_user(s: &str) -> &str {
    s.split_once("sip:")
        .and_then(|(_, v)| v.split_once('@'))
        .map_or("", |p| p.0)
}
fn hash(s: &str) -> io::Result<String> {
    let mut c = crate::helper("digest").stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    c.stdin.take().unwrap().write_all(s.as_bytes())?;
    let o = c.wait_with_output()?;
    if !o.status.success() {
        return Err(err("SIP digest unavailable"));
    }
    Ok(o.stdout.iter().map(|b| format!("{b:02x}")).collect())
}
fn digest(c: &Config, pass: &str, h: &str) -> io::Result<String> {
    let field = |k: &str| {
        h.trim_start_matches("Digest ")
            .split(',')
            .filter_map(|s| s.trim().split_once('='))
            .find(|(n, _)| *n == k)
            .map_or("", |(_, s)| s.trim_matches('"'))
    };
    let realm = field("realm");
    let nonce = field("nonce");
    let uri = format!("sip:{}", c.domain);
    if nonce.is_empty() || !matches!(field("algorithm"), "" | "MD5") {
        return Err(err("Unsupported PBX digest challenge"));
    }
    let user = if c.user.is_empty() { &c.ext } else { &c.user };
    let a = hash(&format!("{user}:{realm}:{pass}"))?;
    let b = hash(&format!("REGISTER:{uri}"))?;
    let cn = format!("{:016x}", rand::random::<u64>());
    let (middle, extra) = if field("qop").is_empty() {
        (String::new(), String::new())
    } else {
        (
            format!("00000001:{cn}:auth:"),
            format!(", qop=auth, nc=00000001, cnonce=\"{cn}\""),
        )
    };
    let response = hash(&format!("{a}:{nonce}:{middle}{b}"))?;
    Ok(format!("Digest username=\"{user}\", realm=\"{realm}\", nonce=\"{nonce}\", uri=\"{uri}\", response=\"{response}\", algorithm=MD5{extra}"))
}
fn registration(c: &Config, id: u64, n: u32, auth: &str, expiry: u32) -> String {
    let host = format!("{}:{}", c.local, c.listen);
    let a = format!("sip:{}@{}", c.ext, c.domain);
    format!("REGISTER sip:{} SIP/2.0\r\nVia: SIP/2.0/UDP {host};branch=z9hG4bK{id}-{n};rport\r\nMax-Forwards: 70\r\nFrom: <{a}>;tag={id}\r\nTo: <{a}>\r\nCall-ID: {id}@{host}\r\nCSeq: {n} REGISTER\r\nContact: <sip:{}@{host}>\r\nExpires: {expiry}\r\n{auth}Content-Length: 0\r\n\r\n",c.domain,c.ext)
}
fn reply(c: &Config, m: &str, status: &str, body: &str, tag: u64) -> String {
    let mut to = header(m, "To").to_owned();
    if !to.contains(";tag=") {
        to.push_str(&format!(";tag={tag}"))
    }
    let ct = if body.is_empty() {
        ""
    } else {
        "Content-Type: application/sdp\r\n"
    };
    format!("SIP/2.0 {status}\r\nVia: {}\r\nFrom: {}\r\nTo: {to}\r\nCall-ID: {}\r\nCSeq: {}\r\nContact: <sip:{}@{}:{}>\r\nAllow: INVITE, ACK, BYE, OPTIONS, CANCEL\r\n{ct}Content-Length: {}\r\n\r\n{body}",header(m,"Via"),header(m,"From"),header(m,"Call-ID"),header(m,"CSeq"),c.ext,c.local,c.listen,body.len())
}
fn offer(m: &str) -> Option<(SocketAddr, u8)> {
    let addr = m.lines().find_map(|l| l.strip_prefix("c=IN IP4 "))?;
    let audio = m
        .lines()
        .find_map(|l| l.strip_prefix("m=audio "))?
        .split_whitespace()
        .collect::<Vec<_>>();
    if audio.get(1) != Some(&"RTP/AVP") || !audio[2..].contains(&"0") {
        return None;
    }
    let pt = m
        .lines()
        .filter_map(|l| l.strip_prefix("a=rtpmap:"))
        .filter_map(|l| l.split_once(' '))
        .find(|(id, v)| audio[2..].contains(id) && v.eq_ignore_ascii_case("telephone-event/8000"))?
        .0
        .parse()
        .ok()?;
    let port = audio[0].parse().ok()?;
    if port == 0 {
        return None;
    }
    Some((SocketAddr::new(ip(addr).ok()?.into(), port), pt))
}
struct Call {
    invite: String,
    peer: SocketAddr,
    media: SocketAddr,
    pt: u8,
    tag: u64,
    ack: bool,
    created: Instant,
    resent: Instant,
    stream: Stream,
    fan: Stream,
    digit: Option<u8>,
    event: Option<u32>,
    attempts: u8,
    stage: usize,
    pos: usize,
    queue: VecDeque<i16>,
    last: Option<u16>,
}
impl Call {
    fn answer(&self, c: &Config) -> String {
        let id = self.tag;
        let ip = &c.local;
        let pt = self.pt;
        let body=format!("v=0\r\no=- {id} 1 IN IP4 {ip}\r\ns=Paging\r\nc=IN IP4 {ip}\r\nt=0 0\r\nm=audio {} RTP/AVP 0 {pt}\r\na=rtpmap:0 PCMU/8000\r\na=rtpmap:{pt} telephone-event/8000\r\na=fmtp:{pt} 0-15\r\na=ptime:20\r\na=sendrecv\r\n",c.rtp);
        reply(c, &self.invite, "200 OK", &body, id)
    }
    fn bye(&self, c: &Config) -> String {
        let m = &self.invite;
        let contact = header(m, "Contact")
            .split_once('<')
            .and_then(|(_, s)| s.split_once('>'))
            .map(|p| p.0)
            .unwrap_or_else(|| header(m, "Contact"));
        format!("BYE {contact} SIP/2.0\r\nVia: SIP/2.0/UDP {}:{};branch=z9hG4bK{}\r\nMax-Forwards: 70\r\nFrom: {};tag={}\r\nTo: {}\r\nCall-ID: {}\r\nCSeq: 1 BYE\r\nContent-Length: 0\r\n\r\n",c.local,c.listen,self.tag,header(m,"To"),self.tag,header(m,"From"),header(m,"Call-ID"))
    }
    fn enter(&mut self, s: usize) {
        self.stage = s;
        self.pos = 0;
        self.queue.clear();
    }
    fn input(&mut self, b: &[u8], c: &Config, log: &Sender<String>) {
        if !self.ack || b.len() < 12 || b[0] >> 6 != 2 {
            return;
        }
        let mut i = 12 + 4 * (b[0] & 15) as usize;
        if b[0] & 16 != 0 {
            if b.len() < i + 4 {
                return;
            }
            i += 4 + 4 * u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        }
        let Some(data) = b.get(i..) else { return };
        if b[1] & 127 == self.pt && data.len() >= 4 && self.stage == 0 {
            let stamp = u32::from_be_bytes(b[4..8].try_into().unwrap());
            if self.event == Some(stamp) {
                return;
            }
            self.event = Some(stamp);
            let n = data[0];
            let caller = sip_user(header(&self.invite, "From")).to_owned();
            if n == 10 {
                self.enter(0);
                return;
            }
            self.attempts += 1;
            if !c.allowed(&caller, Some(n)) {
                self.enter(3);
                let _ = log.send(format!("Denied {caller} · digit {n}"));
            } else if c.targets(n).next().is_none() {
                self.enter(4);
            } else {
                self.digit = Some(n);
                self.enter(2);
                let _ = log.send(format!(
                    "Paging · {caller} → zone {n} · {} receivers",
                    c.targets(n).count()
                ));
            }
        } else if b[1] & 127 == 0 && self.stage == 7 {
            let seq = u16::from_be_bytes([b[2], b[3]]);
            if let Some(prev) = self.last {
                let gap = seq.wrapping_sub(prev);
                if gap == 0 || gap > 32768 {
                    return;
                }
                if gap > 1 && gap < 5 {
                    self.queue
                        .extend(std::iter::repeat_n(0, 160 * (gap as usize - 1)));
                }
            }
            self.last = Some(seq);
            self.queue.extend(data.iter().map(|x| pcm(*x)));
            while self.queue.len() > 1600 {
                self.queue.pop_front();
            }
        }
    }
    fn tick(&mut self, c: &Config, clips: &[Vec<i16>], rtp: &UdpSocket) -> io::Result<bool> {
        if !self.ack {
            return Ok(self.created.elapsed().as_secs() < 30);
        }
        let data = clips.get(self.stage).map_or(&[][..], |v| v.as_slice());
        let frame = data.get(self.pos..).unwrap_or_default();
        self.stream.frame(
            rtp,
            self.media,
            if self.stage == 6 { &[] } else { frame },
            1.,
        )?;
        if self.stage == 6 || self.stage == 7 {
            let live: [i16; 160] = std::array::from_fn(|_| self.queue.pop_front().unwrap_or(0));
            let mut fan = Stream {
                seq: self.fan.seq,
                ts: self.fan.ts,
                id: self.fan.id,
                first: self.fan.first,
            };
            for d in c.targets(self.digit.unwrap()) {
                fan.seq = self.fan.seq;
                fan.ts = self.fan.ts;
                fan.first = self.fan.first;
                fan.frame(
                    rtp,
                    (ip(&d.address)?, d.port).into(),
                    if self.stage == 6 { frame } else { &live },
                    c.volume as f32 * d.volume as f32 / 10000.,
                )?;
            }
            self.fan = fan;
        }
        self.pos += 160;
        if self.pos >= data.len() {
            match self.stage {
                0 if self.pos >= data.len() + 8000 * c.timeout as usize => self.enter(5),
                2 => self.enter(if c.tone { 6 } else { 7 }),
                3 | 4 if self.attempts < 3 => self.enter(0),
                3 | 4 | 5 | 8 => return Ok(false),
                6 => self.enter(7),
                7 if self.pos >= c.max as usize * 8000 => self.enter(8),
                _ => (),
            }
        }
        Ok(true)
    }
}
enum Control {
    Stop,
    Hangup,
    Update(Config),
    Test(usize),
}
fn run(mut c: Config, pass: String, rx: Receiver<Control>, log: Sender<String>) -> io::Result<()> {
    c.validate()?;
    let sip = UdpSocket::bind((ip(&c.local)?, c.listen))?;
    let media = UdpSocket::bind((ip(&c.local)?, c.rtp))?;
    sip.set_nonblocking(true)?;
    media.set_nonblocking(true)?;
    let pbx: SocketAddr = (ip(&c.pbx)?, c.port).into();
    let trusted: BTreeSet<_> = c.trust.split_whitespace().collect();
    let _ = log.send("Preparing spoken prompts".into());
    let mut clips = Vec::new();
    for i in 0..9 {
        match rx.try_recv() {
            Ok(Control::Stop) | Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
            Ok(Control::Update(update)) => {
                c.callers = update.callers;
                c.speakers = update.speakers;
                c.volume = update.volume;
            }
            _ => (),
        }
        clips.push(match i {
            1 | 7 => vec![],
            8 => c.clip(7)?,
            _ => c.clip(i)?,
        });
    }
    let id = rand::random::<u64>();
    let mut seq = 0;
    let mut auth = String::new();
    let mut renew = Instant::now();
    let mut retry = 0;
    let mut call: Option<Call> = None;
    let mut test = None;
    let mut buf = [0u8; 16384];
    let mut next = Instant::now();
    loop {
        let mut stop = false;
        let mut finish = false;
        match rx.try_recv() {
            Ok(Control::Stop) | Err(mpsc::TryRecvError::Disconnected) => {
                stop = true;
                finish = true;
            }
            Ok(Control::Hangup) => {
                finish = true;
                test = None;
            }
            Ok(Control::Update(v)) => {
                c.callers = v.callers;
                c.speakers = v.speakers;
                c.volume = v.volume;
                if let Some(a) = &call {
                    finish = !c.allowed(sip_user(header(&a.invite, "From")), a.digit);
                }
            }
            Ok(Control::Test(n)) => {
                if call.is_none() && test.is_none() {
                    if let Some(d) = c.speakers.get(n) {
                        test = Some((d.clone(), Stream::new(), 0usize));
                    }
                } else {
                    let _ = log.send("Busy · speaker test skipped".into());
                }
            }
            Err(_) => (),
        }
        if Instant::now() >= renew {
            seq += 1;
            auth.clear();
            retry = 0;
            sip.send_to(registration(&c, id, seq, "", c.expiry).as_bytes(), pbx)?;
            renew = Instant::now() + Duration::from_secs(60);
            let _ = log.send("Registering with 3CX".into());
        }
        for _ in 0..32 {
            let Ok((n, peer)) = sip.recv_from(&mut buf) else {
                break;
            };
            let Ok(m) = std::str::from_utf8(&buf[..n]) else {
                continue;
            };
            if m.starts_with("SIP/2.0 ") {
                if peer != pbx
                    || header(m, "Call-ID") != format!("{id}@{}:{}", c.local, c.listen)
                    || header(m, "CSeq") != format!("{seq} REGISTER")
                {
                    continue;
                }
                let code = m.split_whitespace().nth(1).unwrap_or("");
                match code {
                    "401" | "407" if retry == 0 => {
                        let (h, k) = if code == "401" {
                            ("WWW-Authenticate", "Authorization")
                        } else {
                            ("Proxy-Authenticate", "Proxy-Authorization")
                        };
                        auth = format!("{k}: {}\r\n", digest(&c, &pass, header(m, h))?);
                        retry += 1;
                        seq += 1;
                        sip.send_to(registration(&c, id, seq, &auth, c.expiry).as_bytes(), pbx)?;
                    }
                    "200" => {
                        renew = Instant::now() + Duration::from_secs((c.expiry * 4 / 5) as u64);
                        let _ = log.send(format!("Registered · extension {}", c.ext));
                    }
                    "100" => (),
                    _ => {
                        let _ = log.send(format!("Registration response {code} · retry in 60 s"));
                    }
                }
                continue;
            }
            if !trusted.contains(peer.ip().to_string().as_str()) {
                continue;
            }
            let same = call.as_ref().is_some_and(|a| {
                a.peer == peer && header(&a.invite, "Call-ID") == header(m, "Call-ID")
            });
            let method = m.split_whitespace().next().unwrap_or("");
            let response = match method {
                "OPTIONS" => reply(&c, m, "200 OK", "", id),
                "ACK" if same => {
                    call.as_mut().unwrap().ack = true;
                    continue;
                }
                "BYE" | "CANCEL" if same => {
                    let a = call.take().unwrap();
                    let _ = log.send("Caller disconnected".into());
                    reply(&c, m, "200 OK", "", a.tag)
                }
                "INVITE" if same => call.as_ref().unwrap().answer(&c),
                "INVITE" => {
                    let caller = sip_user(header(m, "From"));
                    if sip_user(m.lines().next().unwrap_or("")) != c.ext
                        || !c.allowed(caller, None)
                        || header(m, "Call-ID").is_empty()
                    {
                        let _ = log.send("Rejected unauthorised extension".into());
                        reply(&c, m, "403 Forbidden", "", id)
                    } else if call.is_some() || test.is_some() {
                        reply(&c, m, "486 Busy Here", "", id)
                    } else if let Some((addr, pt)) =
                        offer(m).filter(|(a, _)| trusted.contains(a.ip().to_string().as_str()))
                    {
                        let a = Call {
                            invite: m.into(),
                            peer,
                            media: addr,
                            pt,
                            tag: rand::random(),
                            ack: false,
                            created: Instant::now(),
                            resent: Instant::now(),
                            stream: Stream::new(),
                            fan: Stream::new(),
                            digit: None,
                            event: None,
                            attempts: 0,
                            stage: 0,
                            pos: 0,
                            queue: VecDeque::new(),
                            last: None,
                        };
                        let r = a.answer(&c);
                        call = Some(a);
                        let _ = log.send(format!("Incoming · {caller} · menu"));
                        r
                    } else {
                        let _ =
                            log.send("Need trusted PBX media IP, PCMU and telephone-event".into());
                        reply(&c, m, "488 Not Acceptable Here", "", id)
                    }
                }
                _ => continue,
            };
            sip.send_to(response.as_bytes(), peer)?;
        }
        for _ in 0..64 {
            let Ok((n, peer)) = media.recv_from(&mut buf) else {
                break;
            };
            if let Some(a) = &mut call {
                if a.media == peer {
                    a.input(&buf[..n], &c, &log);
                }
            }
        }
        if Instant::now() >= next {
            next += Duration::from_millis(20);
            if next < Instant::now() {
                next = Instant::now() + Duration::from_millis(20)
            }
            if let Some(a) = &mut call {
                if !a.ack && a.resent.elapsed() >= Duration::from_secs(1) {
                    sip.send_to(a.answer(&c).as_bytes(), a.peer)?;
                    a.resent = Instant::now();
                }
                if !finish && !a.tick(&c, &clips, &media)? {
                    finish = true;
                }
            }
            if let Some((d, s, n)) = &mut test {
                s.frame(
                    &media,
                    (ip(&d.address)?, d.port).into(),
                    &clips[6][*n..],
                    c.volume as f32 * d.volume as f32 / 10000.,
                )?;
                *n += 160;
                if *n >= clips[6].len() {
                    test = None;
                    let _ = log.send("Test tone sent".into());
                }
            }
        }
        if finish {
            if let Some(a) = call.take() {
                let _ = sip.send_to(a.bye(&c).as_bytes(), a.peer);
                let _ = log.send("Page stopped".into());
            }
        }
        if stop {
            let _ = sip.send_to(registration(&c, id, seq + 1, &auth, 0).as_bytes(), pbx);
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(3));
    }
}
#[derive(Clone, Copy)]
pub(crate) enum FileChoice {
    Settings,
    Recording(usize),
}

fn gateway_field(ui: &mut Ui, value: &mut String, hint: &str, password: bool) -> egui::Response {
    let width = ui.available_width().max(210.0);
    ui.add(
        egui::TextEdit::singleline(value)
            .hint_text(hint)
            .password(password)
            .desired_width(width)
            .min_size(egui::vec2(width, 30.0)),
    )
}

fn path_field(ui: &mut Ui, path: &mut String, hint: &str) -> bool {
    gateway_field(ui, path, hint, false);
    ui.button("Browse…").clicked()
}

fn connection_field(ui: &mut Ui, label: &str, value: &mut String) -> egui::Response {
    let password = label == "SIP password";
    if ui.available_width() < 450.0 {
        ui.label(label);
        gateway_field(ui, value, "", password)
    } else {
        ui.horizontal(|ui| {
            ui.add_sized([175.0, 30.0], egui::Label::new(label));
            gateway_field(ui, value, "", password)
        })
        .inner
    }
}

#[derive(Default)]
pub struct Panel {
    pub(crate) browse: Option<FileChoice>,
    import_path: String,
    config: Config,
    pass: String,
    loaded: bool,
    tab: usize,
    which: usize,
    session: Option<(Sender<Control>, Receiver<String>)>,
    history: VecDeque<String>,
    status: String,
}
fn folder() -> PathBuf {
    crate::service::schedule_path().with_extension("phone")
}
fn permissions(ui: &mut Ui, zones: &[Zone], set: &mut BTreeSet<u8>, speaker: bool) {
    ui.horizontal_wrapped(|ui| {
        for z in zones {
            if speaker && z.digit == 0 {
                continue;
            }
            let mut on = set.contains(&z.digit);
            if ui
                .checkbox(&mut on, format!("{} {}", z.digit, z.name))
                .changed()
            {
                if on {
                    set.insert(z.digit);
                } else {
                    set.remove(&z.digit);
                }
            }
        }
    });
}
fn file() -> PathBuf {
    folder().join("gateway.json")
}
impl Panel {
    pub(crate) fn picked(&mut self, choice: FileChoice, path: PathBuf) {
        let field = match choice {
            FileChoice::Settings => &mut self.import_path,
            FileChoice::Recording(i) => &mut self.config.wav[i],
        };
        *field = path.display().to_string();
    }
    fn save(&mut self) -> io::Result<()> {
        self.config.validate()?;
        std::fs::create_dir_all(folder())?;
        let mut f = tempfile::NamedTempFile::new_in(folder())?;
        serde_json::to_writer_pretty(&mut f, &self.config)?;
        f.persist(file())?;
        if let Some((tx, _)) = &self.session {
            tx.send(Control::Update(self.config.clone()))
                .map_err(io::Error::other)?;
        }
        Ok(())
    }
    pub fn tick(&mut self) {
        let Some((_, rx)) = &self.session else { return };
        loop {
            match rx.try_recv() {
                Ok(s) => {
                    self.status = s.clone();
                    let line = format!("{} · {s}", chrono::Local::now().format("%F %T"));
                    if let Ok(mut f) = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(folder().join("activity.log"))
                    {
                        let _ = writeln!(f, "{line}");
                    }
                    self.history.push_front(line);
                    self.history.truncate(100);
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(_) => {
                    self.session = None;
                    break;
                }
            }
        }
    }
    pub fn ui(&mut self, ui: &mut Ui, existing: &[SocketAddr]) {
        if !self.loaded {
            if let Ok(data) = std::fs::read(file()) {
                match serde_json::from_slice(&data) {
                    Ok(v) => self.config = v,
                    Err(_) => self.status = "Could not read saved phone settings".into(),
                }
            }
            if let Ok(s) = std::fs::read_to_string(folder().join("activity.log")) {
                self.history = s.lines().rev().take(100).map(String::from).collect();
            }
            self.loaded = true;
        }
        let running = self.session.is_some();
        ui.heading("3CX phone paging");
        ui.label("PCMU · 8 kHz mono · UDP. Use a trusted voice network and PBX-anchored media. Keep this window’s application running.");
        ui.horizontal_wrapped(|ui| {
            for (i, n) in [
                "Connection",
                "Locations",
                "Callers",
                "Speakers",
                "Prompts",
                "Activity",
            ]
            .iter()
            .enumerate()
            {
                ui.selectable_value(&mut self.tab, i, *n);
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("Save phone settings").clicked() {
                self.status = self
                    .save()
                    .map(|_| "Phone settings saved".into())
                    .unwrap_or_else(|e| e.to_string());
            }
            if let Some((tx, _)) = &self.session {
                if ui.button("End page").clicked() {
                    let _ = tx.send(Control::Hangup);
                }
                if ui.button("Stop gateway").clicked() {
                    let _ = tx.send(Control::Stop);
                }
            } else if ui.button("Save and start gateway").clicked() {
                match self.save() {
                    Err(e) => self.status = e.to_string(),
                    Ok(()) => {
                        let (tx, rx) = mpsc::channel();
                        let (log, events) = mpsc::channel();
                        self.session = Some((tx, events));
                        let c = self.config.clone();
                        let pass = std::mem::take(&mut self.pass);
                        std::thread::spawn(move || {
                            let result = run(c, pass, rx, log.clone());
                            let _ = log.send(match result {
                                Ok(()) => "Gateway stopped".into(),
                                Err(e) => format!("Gateway stopped · {e}"),
                            });
                        });
                    }
                }
            }
        });
        ui.label(format!(
            "{} · {}",
            if running { "Running" } else { "Stopped" },
            self.status
        ));
        if !running && self.tab == 0 {
            ui.collapsing("Import Windows gateway settings", |ui| {
                if path_field(ui, &mut self.import_path, "Gateway settings file (.json)") {
                    self.browse = Some(FileChoice::Settings);
                }
                if ui.button("Load config.json").clicked() {
                    match import(&self.import_path) {
                        Ok(config) => {
                            self.config = config;
                            self.pass.clear();
                            self.status =
                                "Review settings and re-enter the SIP password before starting."
                                    .into();
                        }
                        Err(e) => self.status = e.to_string(),
                    }
                }
            });
        }
        let c = &mut self.config;
        ui.add_enabled_ui(!running||matches!(self.tab,2|3|5),|ui|{
 let field_width=(ui.available_width()-115.).max(185.);
 match self.tab{
 0=>{

 for(label,value)in [("3CX domain",&mut c.domain),("Registrar IPv4",&mut c.pbx),("Local IPv4",&mut c.local),("Trusted PBX IPs (spaces)",&mut c.trust),("Extension",&mut c.ext),("Authentication ID",&mut c.user),("SIP password",&mut self.pass)]{
 connection_field(ui,label,value);}
 if ui.button("Use registrar as trusted PBX").clicked(){c.trust=c.pbx.clone();}
 if ui.button("Detect local address").clicked(){if let Ok(a)=crate::browser::lan_address(){c.local=a.to_string();}}
 ui.horizontal_wrapped(|ui|{
 for(n,v)in [("Registrar port",&mut c.port),("Listen",&mut c.listen),("RTP",&mut c.rtp)]{ui.label(n);ui.add(egui::DragValue::new(v).min_size(egui::vec2(88.,30.)));}
 ui.label("Registration seconds");ui.add(egui::DragValue::new(&mut c.expiry).min_size(egui::vec2(88.,30.)).range(60..=3600));
 });
 ui.horizontal_wrapped(|ui|{
 ui.label("Menu timeout (s)");ui.add(egui::DragValue::new(&mut c.timeout).min_size(egui::vec2(88.,30.)).range(3..=60));ui.label("Page limit (s)");ui.add(egui::DragValue::new(&mut c.max).min_size(egui::vec2(88.,30.)).range(15..=1800));ui.checkbox(&mut c.tone,"Start tone");
 });
 ui.small("The password is held for this session only. Stop the gateway before changing connection settings.");
 },
 1=>{
 ui.label("Zero always means every enabled speaker. Remove a location before reusing its digit.");
 let mut remove=None;
 for(i,z)in c.zones.iter_mut().enumerate(){ui.horizontal_wrapped(|ui|{
 ui.label(z.digit.to_string());ui.add(egui::TextEdit::singleline(&mut z.name).desired_width(field_width));
 ui.add(egui::TextEdit::singleline(&mut z.menu_text).hint_text("Optional spoken instruction").desired_width(field_width));
 if z.digit!=0&&ui.button("Remove").clicked(){remove=Some(i)}
 });}
 if let Some(i)=remove{let n=c.zones.remove(i).digit;for x in &mut c.callers{x.allowed_zones.remove(&n);}for x in &mut c.speakers{x.zones.remove(&n);}}
 ui.horizontal_wrapped(|ui|{for n in 1..=9{if !c.zones.iter().any(|z|z.digit==n)&&ui.button(format!("+ {n}")).clicked(){c.zones.push(Zone{digit:n,..Default::default()});}}});
 },
 2=>{
 ui.label("Only enabled callers with a checked location can page. Save to apply permission changes immediately.");
 if ui.button("+ Caller").clicked(){c.callers.push(Caller{enabled:true,..Default::default()});}
 c.callers.retain_mut(|x|{
 let mut keep=true;
 ui.horizontal_wrapped(|ui|{
 ui.checkbox(&mut x.enabled,"Enabled");ui.add(egui::TextEdit::singleline(&mut x.extension).desired_width(155.).hint_text("Extension"));ui.add(egui::TextEdit::singleline(&mut x.name).desired_width(field_width).hint_text("Name"));
 keep=!ui.button("Remove").clicked();});
 permissions(ui,&c.zones,&mut x.allowed_zones,false);ui.separator();keep});
 },
 3=>{
 ui.add(egui::Slider::new(&mut c.volume,0..=100).text("Global volume %"));
 ui.horizontal_wrapped(|ui|{
 if ui.button("+ Speaker").clicked(){c.speakers.push(Speaker{port:5004,volume:100,enabled:true,..Default::default()});}
 if ui.button("Import unicast addresses").clicked(){for a in existing.iter().filter(|a|a.is_ipv4()&&!a.ip().is_multicast()){
 if !c.speakers.iter().any(|s|s.address==a.ip().to_string()&&s.port==a.port()){c.speakers.push(Speaker{address:a.ip().to_string(),port:a.port(),volume:100,enabled:true,..Default::default()});}
 }}
 });
 let mut remove=None;
 for(i,x)in c.speakers.iter_mut().enumerate(){
 ui.horizontal_wrapped(|ui|{
 ui.checkbox(&mut x.enabled,"Enabled");
 ui.add(egui::TextEdit::singleline(&mut x.name).hint_text("Name").desired_width(field_width));
 ui.add(egui::TextEdit::singleline(&mut x.address).hint_text("IPv4").desired_width(205.));ui.add(egui::DragValue::new(&mut x.port));
 ui.add(egui::Slider::new(&mut x.volume,0..=100).suffix("%"));
 if ui.button("Remove").clicked(){remove=Some(i);}
 if let Some((tx,_))=&self.session{
 if ui.add_enabled(x.enabled,egui::Button::new("Send test chime")).clicked(){if let Ok(bytes)=std::fs::read(file()){if let Ok(saved)=serde_json::from_slice::<Config>(&bytes){if saved.speakers.get(i).is_some_and(|s|s.enabled&&s.address==x.address&&s.port==x.port){let _=tx.send(Control::Test(i));}else{self.status="Save speaker changes before testing".into();}}}}
 }
 });permissions(ui,&c.zones,&mut x.zones,true);ui.separator();}
 if let Some(i)=remove{c.speakers.remove(i);}
 },
 4=>{
 ui.horizontal_wrapped(|ui|{
 for(i,s)in ["Menu","Option","Ready","Invalid","Empty","Timeout","Tone","Ended"].iter().enumerate(){ui.selectable_value(&mut self.which,i,*s);}
 });
 let i=self.which;
 ui.label("Menu inserts {locations}. Location options use {number} and {name}.");
 if i!=6{ui.add(egui::TextEdit::multiline(&mut c.script[i]).desired_width(ui.available_width()).desired_rows(4));}
 ui.horizontal(|ui|{ui.label("Australian voice ID");ui.add(egui::DragValue::new(&mut c.voice).range(0..=9));});
 if i!=1 && path_field(ui,&mut c.wav[i],"Optional WAV file · clear to generate audio"){self.browse=Some(FileChoice::Recording(i));}
 ui.label(c.render(if i==1{0}else{i}));
 if ui.button("Preview locally").clicked(){let config=c.clone();std::thread::spawn(move||{if let Ok(samples)=config.clip(if i==1{0}else{i}){if let Ok(mut child)=crate::helper("preview").stdin(Stdio::piped()).spawn(){let _=child.stdin.take().unwrap().write_all(&samples.iter().flat_map(|x|x.to_le_bytes()).collect::<Vec<_>>());let _=child.wait();}}});}
 },
 _=>{for entry in &self.history{ui.label(entry);}}
 }
 });
    }
}

impl Panel {
    pub fn stop_page(&self) {
        if let Some((tx, _)) = &self.session {
            let _ = tx.send(Control::Hangup);
        }
    }
    pub fn web(&self, mut page: String) -> String {
        if self.session.is_some() {
            if let Some(i) = page.find("<footer") {
                page.insert_str(i,&format!("<section class=card><h2>3CX phone paging</h2><p>{}</p><form method=post action=/phone-end><button>End phone page</button></form></section>",crate::browser::escape(&self.status)));
            }
        }
        page
    }
}
fn import(path: &str) -> io::Result<Config> {
    let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
    let v = raw.get("config").unwrap_or(&raw);
    let s = &v["sip"];
    let p = &v["paging"];
    let mut c = Config::default();
    macro_rules! take {
        ($dst:expr,$val:expr) => {
            if !$val.is_null() {
                $dst = serde_json::from_value($val.clone())?;
            }
        };
    }
    if !s.is_object() {
        return Err(err("Choose a Barix Paging gateway configuration."));
    }
    take!(c.domain, s["domain"]);
    take!(c.pbx, s["registrarAddress"]);
    take!(c.port, s["registrarPort"]);
    take!(c.local, s["localAddress"]);
    take!(c.listen, s["listenPort"]);
    take!(c.ext, s["extension"]);
    take!(c.user, s["authenticationId"]);
    take!(c.expiry, s["registrationSeconds"]);
    take!(c.rtp, s["rtpPort"]);
    let trusted: Vec<String> = serde_json::from_value(s["trustedPbxAddresses"].clone())?;
    c.trust = trusted.join(" ");
    take!(c.volume, p["globalVolume"]);
    take!(c.tone, p["toneEnabled"]);
    take!(c.max, p["maxPageSeconds"]);
    take!(c.timeout, p["menuTimeoutSeconds"]);
    take!(c.zones, v["zones"]);
    take!(c.callers, v["allowedCallers"]);
    take!(c.speakers, v["devices"]);
    for (i, n) in [
        "menu",
        "locationOption",
        "ready",
        "invalid",
        "empty",
        "timeout",
        "tone",
        "ended",
    ]
    .iter()
    .enumerate()
    {
        take!(c.script[i], v["script"][*n]);
    }
    let base = PathBuf::from(path);
    for (i, name) in [(0, "menu.wav"), (6, "tone.wav")] {
        let recording = base.with_file_name(name);
        if i == 0 && v["script"]["menuSource"] == "text" {
            continue;
        }
        if recording.is_file() {
            c.wav[i] = recording.display().to_string();
        } else if i == 0 && v["script"]["menuSource"] == "recording" {
            return Err(err("Place menu.wav beside config.json."));
        }
    }
    Ok(c)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spoken_prompt() {
        let clip = Config::default().clip(3).unwrap();
        assert!(clip.len() > 1600 && clip.iter().any(|v| v.unsigned_abs() > 100));
    }
    #[test]
    fn audio() {
        assert_eq!(mu(0), 255);
        assert_eq!(mu(1000), 206);
        assert_eq!(mu(-1000), 78);
        assert_eq!(pcm(255), 0);
        assert_eq!(pcm(206), 988);
        assert_eq!(chime().len(), 6400);
        assert!(chime()[2561..3200].iter().all(|x| *x == 0));
    }
    #[test]
    fn permissions() {
        let mut c = Config::default();
        c.callers.push(Caller {
            enabled: true,
            extension: "123".into(),
            allowed_zones: BTreeSet::from([2]),
            ..Default::default()
        });
        assert!(c.allowed("123", Some(2)));
        assert!(!c.allowed("123", Some(0)));
        assert!(!c.allowed("999", None));
        c.speakers.push(Speaker {
            enabled: true,
            zones: BTreeSet::from([2]),
            ..Default::default()
        });
        assert_eq!(c.targets(0).count(), 1);
        assert_eq!(c.targets(1).count(), 0);
        assert_eq!(c.targets(2).count(), 1);
        c.callers[0].enabled = false;
        assert!(!c.allowed("123", None));
        assert!(c.render(0).contains("Press 2 for Neighbourhood 2"));
    }
    #[test]
    fn negotiation() {
        let m="INVITE sip:7900@test SIP/2.0\r\nFrom: <sip:103@test>;tag=1\r\n\r\nc=IN IP4 192.0.2.1\r\nm=audio 12340 RTP/AVP 0 101\r\na=rtpmap:101 telephone-event/8000\r\n";
        assert_eq!(sip_user(header(m, "from")), "103");
        assert_eq!(offer(m), Some(("192.0.2.1:12340".parse().unwrap(), 101)));
        assert!(offer(&m.replace("AVP 0", "AVP 8")).is_none());
        assert!(offer("m=audio ").is_none());
    }
}

#[test]
fn gateway_fields_use_the_available_space() {
    egui::__run_test_ui(|ui| {
        for width in [320.0, 440.0, 560.0, 760.0] {
            ui.scope(|ui| {
                ui.set_width(width);
                let mut text = String::new();
                let path = gateway_field(ui, &mut text, "Settings", false);
                assert!(path.rect.width() >= width - 1.0);
                let host = connection_field(ui, "Trusted PBX IPs (spaces)", &mut text);
                assert!(host.rect.width() >= 300.0);
                assert!(host.rect.right() <= path.rect.right() + 1.0);
            });
        }
    });
}
