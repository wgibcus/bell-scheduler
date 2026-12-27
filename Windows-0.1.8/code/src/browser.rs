use base64::{engine::general_purpose::STANDARD, Engine};
use ring::{
    pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    io::{self, BufReader, Write},
    net::{IpAddr, Ipv4Addr, TcpListener, UdpSocket},
    num::NonZeroU32,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

const ITERATIONS: NonZeroU32 = NonZeroU32::new(150_000).unwrap();
const MAX_FAILED_ATTEMPTS: u8 = 10;
const SIGN_IN_WAIT: Duration = Duration::from_secs(5 * 60);

#[derive(Default)]
pub(crate) struct LoginAttempts(Mutex<HashMap<IpAddr, FailedLogins>>);

#[derive(Default)]
struct FailedLogins {
    count: u8,
    locked_until: Option<Instant>,
}

impl LoginAttempts {
    fn remaining(&self, client: IpAddr) -> Option<Duration> {
        self.0.lock().unwrap().get(&client)?.locked_until?
            .checked_duration_since(Instant::now())
            .filter(|remaining| !remaining.is_zero())
    }

    fn authenticate(&self, client: IpAddr, verify: impl FnOnce() -> bool) -> Result<bool, Duration> {
        let mut clients = self.0.lock().unwrap();
        let now = Instant::now();
        clients.retain(|_, attempts| attempts.locked_until.is_none_or(|until| until > now));
        let attempts = clients.entry(client).or_default();
        if let Some(until) = attempts.locked_until {
            return Err(until - now);
        }
        if verify() {
            clients.remove(&client);
            return Ok(true);
        }
        attempts.count += 1;
        if attempts.count == MAX_FAILED_ATTEMPTS {
            attempts.locked_until = Some(Instant::now() + SIGN_IN_WAIT);
            Err(SIGN_IN_WAIT)
        } else {
            Ok(false)
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verifier {
    salt: [u8; 16],
    hash: [u8; 32],
}

impl Verifier {
    pub fn new(password: &str) -> io::Result<Self> {
        let mut data = Self {
            salt: [0; 16],
            hash: [0; 32],
        };
        SystemRandom::new()
            .fill(&mut data.salt)
            .map_err(|_| io::Error::other("Could not secure the password."))?;
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            ITERATIONS,
            &data.salt,
            password.as_bytes(),
            &mut data.hash,
        );
        Ok(data)
    }

    fn verify(&self, authorization: &str) -> bool {
        let Ok(bytes) = STANDARD.decode(authorization.strip_prefix("Basic ").unwrap_or_default())
        else {
            return false;
        };
        let Some(password) = bytes.strip_prefix(b"bell:") else {
            return false;
        };
        self.verify_password(password)
    }

    fn verify_password(&self, password: &[u8]) -> bool {
        pbkdf2::verify(
            pbkdf2::PBKDF2_HMAC_SHA256,
            ITERATIONS,
            &self.salt,
            password,
            &self.hash,
        )
        .is_ok()
    }
}

pub type Fields = HashMap<String, Vec<String>>;
const UPLOAD_LIMIT: usize = 24 * 1024 * 1024;

pub enum Action {
    EndPhone,
    Av(String,Vec<u8>),
    Ring,
    StopRing,
    RingStatus,
    StopService,
    FillTermDates(Fields),
    ExportSettings,
    ImportSettings(Vec<u8>),
    SetRingNowSound(Fields),
    Pause,
    Resume,
    ShortDay,
    RegularDay,
    Music,
    Shuffle,
    Alarm,
    Toggle(Fields),
    SaveBell(Fields),
    TestBell(Fields),
    DeleteBell(Fields),
    SetAllBellSounds(Fields),
    Terms(Fields),
    RemoteAudio(Fields),
    RemoveTrack(Fields),
    Announce(Fields),
    InstallKokoro,
    KokoroStatus,
    Announcements(Fields),
    ScheduleDrill(Fields),
    CancelDrill(Fields),
    Upload { name: String, data: Vec<u8> },
    UploadBellSound { name: String, data: Vec<u8> },
    UploadBeforeMusic { name: String, data: Vec<u8> },
    LiveStart(String),
    LiveAudio { owner: String, pcm: Vec<u8> },
    LiveStop(String),
}

pub struct Request {
    pub action: Action,
    pub reply: mpsc::Sender<Result<Option<String>, String>>,
}

pub struct Browser(Arc<AtomicBool>, pub String, Arc<Mutex<Option<TcpListener>>>);
impl Drop for Browser {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
        self.2.lock().unwrap().take();
    }
}

impl Browser {
    pub fn start(
        port: u16,
        password: Verifier,
        actions: mpsc::Sender<Request>,
        page: Arc<Mutex<String>>,
        allow_lan: bool,
        settings: &Path,
        attempts: Arc<LoginAttempts>,
    ) -> io::Result<Self> {
        let address = if allow_lan {
            lan_address().unwrap_or(Ipv4Addr::LOCALHOST)
        } else {
            Ipv4Addr::LOCALHOST
        };
        let scheme = if allow_lan { "https" } else { "http" };
        let endpoint = browser_origin(scheme, std::net::SocketAddr::from((address, port)));
        let mut interfaces = if allow_lan { network_addresses()? } else { Vec::new() };
        interfaces.extend([address, Ipv4Addr::LOCALHOST]);
        interfaces.sort_unstable();
        interfaces.dedup();
        let tls = if allow_lan {
            Some(Arc::new(crate::browser_tls::config(&interfaces, settings)?))
        } else {
            None
        };
        let mut secret = [0; 32];
        SystemRandom::new()
            .fill(&mut secret)
            .map_err(|_| io::Error::other("Could not create a browser session."))?;
        let token = STANDARD.encode(secret);
        let bind = if allow_lan { Ipv4Addr::UNSPECIFIED } else { Ipv4Addr::LOCALHOST };
        let listener = TcpListener::bind((bind, port))?;
        listener.set_nonblocking(true)?;
        let listener = Arc::new(Mutex::new(Some(listener)));
        let worker_listener = listener.clone();
        let active = Arc::new(AtomicBool::new(true));
        let running = active.clone();
        std::thread::spawn(move || {
            while running.load(Ordering::Relaxed) {
                let accepted = match worker_listener.lock().unwrap().as_ref() {
                    Some(listener) => listener.accept(),
                    None => break,
                };
                match accepted {
                    Ok((stream, peer)) => {
                        let Ok(local) = stream.local_addr() else { continue };
                        let std::net::IpAddr::V4(ip) = local.ip() else { continue };
                        if !interfaces.contains(&ip) {
                            continue;
                        }
                        let origin = browser_origin(scheme, local);
                        let host = origin.split_once("://").unwrap().1;
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(700)));
                        let _ = stream.set_write_timeout(Some(Duration::from_millis(700)));
                        let _ = if let Some(tls) = &tls {
                            rustls::ServerConnection::new(tls.clone())
                                .map_err(io::Error::other)
                                .and_then(|session| {
                                    request(
                                        rustls::StreamOwned::new(session, stream),
                                        host,
                                        &origin,
                                        &password,
                                        &token,
                                        &actions,
                                        &page,
                                        &running,
                                        (peer.ip(), &attempts),
                                    )
                                })
                        } else {
                            request(
                                stream, host, &origin, &password, &token, &actions, &page,
                                &running, (peer.ip(), &attempts),
                            )
                        };
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(40))
                    }
                    Err(_) => break,
                }
            }
        });
        Ok(Self(active, endpoint, listener))
    }
}

pub(crate) fn lan_address() -> io::Result<Ipv4Addr> {
    if let Some(address) = routed_address() {
        return Ok(address);
    }

    network_addresses()?.into_iter()
        .min_by_key(Ipv4Addr::is_link_local)
        .ok_or_else(|| io::Error::other("Could not find a local network address."))
}

pub(crate) fn local_address_label(ip: Option<Ipv4Addr>, port: u16) -> String {
    match ip {
        Some(ip) => format!("Local IP {ip}:{port}"),
        None => format!("Local IP unavailable · Port {port}"),
    }
}

pub(crate) fn network_addresses() -> io::Result<Vec<Ipv4Addr>> {
    let output=crate::helper("addresses").output()?;
    if !output.status.success(){return Err(io::Error::other("Could not read Windows network adapters"))}
    let mut addresses:Vec<Ipv4Addr>=String::from_utf8_lossy(&output.stdout).lines().filter_map(|x|x.parse().ok()).filter(|x|usable_address(*x)).collect();
    addresses.sort_unstable();
    addresses.dedup();
    Ok(addresses)
}

pub(crate) fn browser_origin(scheme: &str, address: std::net::SocketAddr) -> String {
    let default_port = if scheme == "https" { 443 } else { 80 };
    if address.port() == default_port {
        format!("{scheme}://{}", address.ip())
    } else {
        format!("{scheme}://{address}")
    }
}

fn routed_address() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    // A UDP connect selects the interface without sending a packet.
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) if usable_address(ip) => Some(ip),
        _ => None,
    }
}

fn usable_address(address: Ipv4Addr) -> bool {
    !address.is_loopback() && !address.is_unspecified()
}

fn request(
    mut stream: impl Read + Write,
    host: &str,
    origin: &str,
    password: &Verifier,
    token: &str,
    actions: &mpsc::Sender<Request>,
    page: &Mutex<String>,
    running: &AtomicBool,
    (client, attempts): (IpAddr, &LoginAttempts),
) -> io::Result<()> {
    let mut data = Vec::new();
    let mut reader = BufReader::new(&mut stream);
    let started = Instant::now();
    for byte in reader.by_ref().take(8192).bytes() {
        if started.elapsed() > Duration::from_secs(2) {
            return Ok(());
        }
        data.push(byte?);
        if data.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let Ok(data) = std::str::from_utf8(&data) else {
        return Ok(());
    };
    if !data.ends_with("\r\n\r\n") {
        return Ok(());
    }
    let mut lines = data.split("\r\n");
    let mut input = lines.next().unwrap_or("").split_whitespace();
    let (method, target) = (input.next().unwrap_or(""), input.next().unwrap_or(""));
    let mut received_host = "";
    let mut received_origin = "";
    let mut authorization = "";
    let mut cookie = "";
    let mut length = None;
    let mut filename = "";
    let mut content_type = "";
    let mut mic_owner = "";
    let mut seen = std::collections::HashSet::new();
    for line in lines {
        if let Some((name,value)) = line.split_once(':') {
            let key = name.to_ascii_lowercase();
            if name.trim()!=name || key=="transfer-encoding"
                || (matches!(key.as_str(),"host"|"origin"|"content-length"|"authorization"|"x-bell-filename"|"content-type"|"x-bell-live") && !seen.insert(key))
                || (name.eq_ignore_ascii_case("content-length") && (value.trim().parse::<usize>().is_err() || !value.trim().bytes().all(|b|b.is_ascii_digit()))) {
                return stream.write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
            }
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("host") {
                received_host = value.trim();
            }
            if name.eq_ignore_ascii_case("origin") {
                received_origin = value.trim();
            }
            if name.eq_ignore_ascii_case("cookie") {
                cookie = value;
            }
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse::<usize>().ok();
            }
            if name.eq_ignore_ascii_case("x-bell-filename") {
                filename = value.trim();
            }
            if name.eq_ignore_ascii_case("content-type") {
                content_type = value.trim();
            }
            if name.eq_ignore_ascii_case("x-bell-live") {
                mic_owner = value.trim();
            }
            if name.eq_ignore_ascii_case("authorization") {
                authorization = value.trim();
            }
        }
    }
    let signed_in = cookie
        .split(';')
        .filter_map(|piece| piece.trim().strip_prefix("bell_session="))
        .any(|value| bool::from(value.as_bytes().ct_eq(token.as_bytes())));
    let live = matches!(target, "/live/start" | "/live/audio" | "/live/stop");
    let upload = matches!(target, "/upload" | "/upload-bell-sound" | "/upload-before-music");
    let import = target == "/import-settings";
    let export = target == "/export-settings";
    let login = method == "POST" && target == "/login";
    let mut response_type = "text/html; charset=utf-8";
    let (status, extra, body): (&str, String, Vec<u8>) = if received_host != host {
        (
            "400 Bad Request",
            String::new(),
            b"Open the address shown in Bell Scheduler.".to_vec(),
        )
    } else if target == "/api/av" && method=="POST" && origin.starts_with("https:") && running.load(Ordering::Relaxed) && (received_origin.is_empty() || received_origin==origin) {
        response_type="application/json";
        if let Some(key)=authorization.strip_prefix("Bearer ").filter(|s|s.len()==64){
            let body=read_body(&mut reader,length,32768,started)?;
            let (reply,rx)=mpsc::channel();
            let _=actions.send(Request{action:Action::Av(key.to_owned(),body),reply});
            match rx.recv_timeout(Duration::from_secs(3)){
                Ok(Ok(Some(s)))=>("200 OK",String::new(),s.into_bytes()),
                Ok(Err(_))=>("403 Forbidden",String::new(),b"{}".to_vec()),
                _=>("503 Service Unavailable",String::new(),b"{}".to_vec())
            }
        }else{("401 Unauthorized",String::new(),b"{}".to_vec())}
    } else if method == "GET" && target == "/icon.png" {
        response_type = "image/png";
        ("200 OK", String::new(), crate::branding::PNG.to_vec())
    } else if method == "GET" && matches!(target, "/dashboard.js" | "/live-worklet.js") {
        response_type = "text/javascript; charset=utf-8";
        (
            "200 OK",
            String::new(),
            if target == "/dashboard.js" {
                include_bytes!("../assets/web/dashboard.js").to_vec()
            } else {
                include_bytes!("../assets/web/live-worklet.js").to_vec()
            },
        )
    } else if let Some(remaining) = (!signed_in || login).then(|| attempts.remaining(client)).flatten() {
        wait_response(remaining)
    } else if login && received_origin == origin && running.load(Ordering::Relaxed) {
        let form = read_body(&mut reader, length, 2048, started)?;
        match attempts.authenticate(client, || {
            form_urlencoded::parse(&form)
                .find(|(key, _)| key == "password")
                .is_some_and(|(_, value)| password.verify_password(value.as_bytes()))
        }) {
            Ok(true) => {
                let secure = if origin.starts_with("https:") { "; Secure" } else { "" };
                ("303 See Other", format!("Location: /\r\nSet-Cookie: bell_session={token}; Path=/; HttpOnly; SameSite=Strict{secure}\r\n"), Vec::new())
            }
            Ok(false) => unauthorized(true),
            Err(remaining) => wait_response(remaining),
        }
    } else if let Some(rejected) = (!signed_in).then(|| {
        if authorization.is_empty() {
            return Some(unauthorized(false));
        }
        match attempts.authenticate(client, || password.verify(authorization)) {
            Ok(true) => None,
            Ok(false) => Some(unauthorized(true)),
            Err(remaining) => Some(wait_response(remaining)),
        }
    }).flatten() {
        rejected
    } else if method == "GET" && target == "/" {
        (
            "200 OK",
            String::new(),
            page.lock().unwrap().as_bytes().to_vec(),
        )
    } else if method == "GET" && target == "/about" {
        ("200 OK", String::new(), crate::browser_view::about_page().into_bytes())
    } else if method == "POST" && received_origin == origin && running.load(Ordering::Relaxed) {
        let location = if target == "/upload" || target == "/remove-track" || target == "/shuffle" {
            "Location: /#playlist\r\n"
        } else if target == "/remote-audio" {
            "Location: /#remote-audio\r\n"
        } else if matches!(target, "/schedule-drill" | "/cancel-drill") {
            "Location: /#drills\r\n"
        } else if target == "/ring-now-sound" {
            "Location: /#bell-settings\r\n"
        } else if matches!(target, "/announcements" | "/install-kokoro") {
            "Location: /#emergency-settings\r\n"
        } else if target == "/terms" {
            "Location: /#terms\r\n"
        } else {
            "Location: /\r\n"
        };
        if target == "/logout" {
            let secure = if origin.starts_with("https:") {
                "; Secure"
            } else {
                ""
            };
            ("303 See Other", format!("Location: /\r\nSet-Cookie: bell_session=; Max-Age=0; Path=/; HttpOnly; SameSite=Strict{secure}\r\n"), Vec::new())
        } else if live
            && (mic_owner.len() != 32
                || !mic_owner.bytes().all(|byte| byte.is_ascii_hexdigit())
                || if target == "/live/audio" {
                    length != Some(crate::web_microphone::CHUNK_BYTES)
                        || content_type != "application/octet-stream"
                } else {
                    length.unwrap_or(0) != 0
                })
        {
            response_type = "text/plain; charset=utf-8";
            ("400 Bad Request", String::new(), b"Invalid microphone request.".to_vec())
        } else if import && (content_type != "application/octet-stream"
            || length.is_none_or(|n| n == 0 || n > crate::backup::JSON_LIMIT))
        {
            response_type = "text/plain; charset=utf-8";
            ("400 Bad Request", String::new(), b"Choose a Bell Scheduler JSON backup under 360 MB.".to_vec())
        } else if upload
            && (content_type != "application/octet-stream"
                || filename.is_empty()
                || length.is_none_or(|n| n == 0 || n > UPLOAD_LIMIT))
        {
            response_type = "text/plain; charset=utf-8";
            (
                "400 Bad Request",
                String::new(),
                b"Choose an audio file up to 24 MB.".to_vec(),
            )
        } else {
            let action = if import {
                Some(Action::ImportSettings(read_body_until(&mut reader, length,
                    crate::backup::JSON_LIMIT, started + Duration::from_secs(120))?))
            } else if live {
                let owner = mic_owner.to_owned();
                Some(match target {
                    "/live/start" => Action::LiveStart(owner),
                    "/live/stop" => Action::LiveStop(owner),
                    _ => Action::LiveAudio {
                        owner,
                        pcm: read_body(&mut reader, length, crate::web_microphone::CHUNK_BYTES, started)?,
                    },
                })
            } else if upload {
                let decoded = form_urlencoded::parse(filename.as_bytes())
                    .next()
                    .map(|(name, _)| name.into_owned())
                    .unwrap_or_default();
                let data = read_body(&mut reader, length, UPLOAD_LIMIT, started)?;
                Some(match target {
                    "/upload-bell-sound" => Action::UploadBellSound { name: decoded, data },
                    "/upload-before-music" => Action::UploadBeforeMusic { name: decoded, data },
                    _ => Action::Upload { name: decoded, data },
                })
            } else {
                let limit = if target == "/announcements" {
                    // Names and messages may each use four-byte UTF-8 with percent encoding.
                    crate::preferences::MAX_ANNOUNCEMENTS * 14_000
                } else {
                    65_536
                };
                let form = read_body(&mut reader, length, limit, started)?;
                parse_action(target, &form)
            };
            if let Some(action) = action {
                let (reply, result) = mpsc::channel();
                let outcome = actions.send(Request { action, reply }).map_err(|_| "Bell Scheduler is unavailable.".to_owned())
                    .and_then(|_| result.recv_timeout(Duration::from_secs(if import || export { 120 } else if matches!(target, "/fill-term-dates" | "/stop-service") { 20 } else { 2 })).unwrap_or_else(|_| Err("Bell Scheduler is still processing the request. Refresh before trying again.".into())));
                match outcome {
                    Ok(None) if target == "/stop-service" => ("200 OK", String::new(),
                        crate::browser_view::page("Bell Scheduler", "<body><main class=shell><p role=status>Bell Scheduler background service stopped.</p></main></body>").into_bytes()),
                    Ok(Some(json)) if target == "/fill-term-dates" => {
                        response_type = "application/json";
                        ("200 OK", String::new(), json.into_bytes())
                    }
                    Ok(Some(json)) if export => {
                        response_type = "application/json";
                        ("200 OK", "Content-Disposition: attachment; filename=bell-scheduler-settings.json\r\n".into(), json.into_bytes())
                    }
                    Ok(Some(value)) => {
                        response_type = "text/plain; charset=utf-8";
                        ("200 OK", String::new(), value.into_bytes())
                    }
                    Ok(None) if upload || live || import => ("204 No Content", String::new(), Vec::new()),
                    Ok(None) => ("303 See Other", location.into(), Vec::new()),
                    Err(message) if upload || live || import || target == "/fill-term-dates" => {
                        response_type = "text/plain; charset=utf-8";
                        ("400 Bad Request", String::new(), message.into_bytes())
                    }
                    Err(message) => {
                        let message = escape(&message);
                        ("400 Bad Request", String::new(), crate::browser_view::page("Bell Scheduler", &format!("<body><main class='shell signin'><section class='card notice error'><h1>Bell Scheduler</h1><p role=alert>{message}</p><a class=refresh href=/>Return to the schedule</a></section></main></body>")).into_bytes())
                    }
                }
            } else {
                ("404 Not Found", String::new(), Vec::new())
            }
        }
    } else {
        ("404 Not Found", String::new(), Vec::new())
    };
    drop(reader);
    write!(stream, "HTTP/1.1 {status}\r\n{extra}Content-Type: {response_type}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Frame-Options: DENY\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; script-src 'self'; style-src 'unsafe-inline'; img-src 'self'; connect-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'\r\n\r\n", body.len())?;
    stream.write_all(&body)?;
    stream.flush()
}

fn read_body(
    reader: &mut impl Read,
    length: Option<usize>,
    limit: usize,
    started: Instant,
) -> io::Result<Vec<u8>> {
    read_body_until(reader, length, limit, started + Duration::from_secs(8))
}

fn read_body_until(
    reader: &mut impl Read,
    length: Option<usize>,
    limit: usize,
    deadline: Instant,
) -> io::Result<Vec<u8>> {
    let length = length.unwrap_or(0);
    if length > limit {
        return Err(io::Error::other("Request is too large."));
    }
    let mut data = Vec::with_capacity(length);
    let mut buffer = [0u8; 8192];
    while data.len() < length {
        if Instant::now() > deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let remaining = (length - data.len()).min(buffer.len());
        let bytes = reader.read(&mut buffer[..remaining])?;
        if bytes == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        data.extend_from_slice(&buffer[..bytes]);
    }
    Ok(data)
}

fn parse_action(target: &str, form: &[u8]) -> Option<Action> {
    let fields = || {
        let mut fields = Fields::new();
        for (key, value) in form_urlencoded::parse(form) {
            fields
                .entry(key.into_owned())
                .or_default()
                .push(value.into_owned());
        }
        fields
    };
    Some(match target {
        "/ring" => Action::Ring,
        "/phone-end" => Action::EndPhone,
        "/stop-ring" => Action::StopRing,
        "/ring-status" => Action::RingStatus,
        "/stop-service" => Action::StopService,
        "/fill-term-dates" => Action::FillTermDates(fields()),
        "/export-settings" => Action::ExportSettings,
        "/ring-now-sound" => Action::SetRingNowSound(fields()),
        "/pause" => Action::Pause,
        "/resume" => Action::Resume,
        "/short" => Action::ShortDay,
        "/regular" => Action::RegularDay,
        "/music" => Action::Music,
        "/shuffle" => Action::Shuffle,
        "/alarm" => Action::Alarm,
        "/toggle" => Action::Toggle(fields()),
        "/save-bell" => Action::SaveBell(fields()),
        "/test-bell" => Action::TestBell(fields()),
        "/delete-bell" => Action::DeleteBell(fields()),
        "/set-all-bell-sounds" => Action::SetAllBellSounds(fields()),
        "/terms" => Action::Terms(fields()),
        "/remote-audio" => Action::RemoteAudio(fields()),
        "/remove-track" => Action::RemoveTrack(fields()),
        "/announce" => Action::Announce(fields()),
        "/install-kokoro" => Action::InstallKokoro,
        "/kokoro-status" => Action::KokoroStatus,
        "/announcements" => Action::Announcements(fields()),
        "/schedule-drill" => Action::ScheduleDrill(fields()),
        "/cancel-drill" => Action::CancelDrill(fields()),
        _ => return None,
    })
}

fn sign_in_page(content: &str) -> Vec<u8> {
    crate::browser_view::page("Bell Scheduler sign-in", &format!("<body><main class='shell signin'><header class=hero><div class=identity><img src=/icon.png alt=''><h1>Bell Scheduler</h1></div></header><section class=card>{content}</section></main></body>")).into_bytes()
}

fn unauthorized(failed: bool) -> (&'static str, String, Vec<u8>) {
    let message = if failed { "<p role=alert>That password did not work.</p>" } else { "" };
    ("401 Unauthorized", String::new(), sign_in_page(&format!("{message}<form class=editor method=post action=/login><label class=field>Browser password<input name=password type=password autocomplete=current-password required></label><button class=primary>Sign in</button></form>")))
}

fn wait_response(remaining: Duration) -> (&'static str, String, Vec<u8>) {
    let seconds = remaining.as_secs() + u64::from(remaining.subsec_nanos() != 0);
    (
        "429 Too Many Requests",
        format!("Retry-After: {seconds}\r\n"),
        sign_in_page(&format!("<p role=alert>Too many incorrect passwords. Try signing in again in {seconds} seconds.</p><a class=refresh href=/>Check again</a>")),
    )
}

use std::io::Read;
pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct Wire {
        input: Cursor<Vec<u8>>,
        output: Vec<u8>,
    }

    impl Read for Wire {
        fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
            self.input.read(data)
        }
    }

    impl Write for &mut Wire {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.output.write(data)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn browser_accepts_commands_only_with_password_and_matching_origin() {
        let attempts = LoginAttempts::default();
        let password = Verifier::new("sample password").unwrap();
        let token = STANDARD.encode("bell:sample password");
        let page = Mutex::new(String::new());
        let running = AtomicBool::new(true);
        let (send, receive) = mpsc::channel::<Request>();
        let dispatched = std::thread::spawn(move || {
            let request = receive.recv_timeout(Duration::from_secs(3)).unwrap();
            assert!(matches!(request.action, Action::Ring));
            request.reply.send(Ok(None)).unwrap();
        });
        let host = "127.0.0.1:8214";
        let origin = "http://127.0.0.1:8214";
        for (auth, source, expected) in [
            ("wrong", origin, "401 Unauthorized"),
            (token.as_str(), "https://example.invalid", "404 Not Found"),
            (token.as_str(), origin, "303 See Other"),
        ] {
            let input = format!("POST /ring HTTP/1.1\r\nHost: {host}\r\nOrigin: {source}\r\nAuthorization: Basic {auth}\r\n\r\n");
            let mut stream = Wire {
                input: Cursor::new(input.into_bytes()),
                output: Vec::new(),
            };
            request(
                &mut stream,
                host,
                origin,
                &password,
                "sample-token",
                &send,
                &page,
                &running,
                (Ipv4Addr::LOCALHOST.into(), &attempts),
            )
            .unwrap();
            assert!(String::from_utf8(stream.output)
                .unwrap()
                .starts_with(&format!("HTTP/1.1 {expected}")));
        }
        dispatched.join().unwrap();
    }
    #[test]
    fn microphone_upload_requires_sign_in_origin_and_one_complete_pcm_chunk() {
        let attempts = LoginAttempts::default();
        let verifier = Verifier::new("sample password").unwrap();
        let host = "127.0.0.1:8214";
        let origin = "http://127.0.0.1:8214";
        let page = Mutex::new(String::new());
        let running = AtomicBool::new(true);
        let (send, receive) = mpsc::channel::<Request>();
        let owner = "0123456789abcdef0123456789abcdef";
        let size = crate::web_microphone::CHUNK_BYTES;
        let desktop = std::thread::spawn(move || {
            let request = receive.recv_timeout(Duration::from_secs(3)).unwrap();
            let Action::LiveAudio { owner: received, pcm } = request.action else {
                panic!("expected microphone audio");
            };
            assert_eq!(received, owner);
            assert_eq!(pcm, vec![7; size]);
            request.reply.send(Ok(None)).unwrap();
        });
        for (cookie, source, length, expected) in [
            ("anonymous", origin, size, "401 Unauthorized"),
            ("test", "https://example.invalid", size, "404 Not Found"),
            ("test", origin, size + 1, "400 Bad Request"),
            ("test", origin, size, "204 No Content"),
        ] {
            let mut input = format!("POST /live/audio HTTP/1.1\r\nHost: {host}\r\nOrigin: {source}\r\nCookie: bell_session={cookie}\r\nX-Bell-Live: {owner}\r\nContent-Type: application/octet-stream\r\nContent-Length: {length}\r\n\r\n").into_bytes();
            input.extend(vec![7; length]);
            let mut stream = Wire { input: Cursor::new(input), output: Vec::new() };
            request(
                &mut stream, host, origin, &verifier, "test", &send, &page, &running,
                (Ipv4Addr::LOCALHOST.into(), &attempts),
            ).unwrap();
            assert!(String::from_utf8(stream.output).unwrap()
                .starts_with(&format!("HTTP/1.1 {expected}")));
        }
        desktop.join().unwrap();
    }

    #[test]
    fn browser_sign_in_uses_an_inline_form_and_session_cookie() {
        let attempts = LoginAttempts::default();
        let verifier = Verifier::new("test & password").unwrap();
        let host = "127.0.0.1:8214";
        let origin = "http://127.0.0.1:8214";
        let token = "session-token";
        let running = AtomicBool::new(true);
        let page = Mutex::new("The schedule".into());
        let (send, _receive) = mpsc::channel();
        let run = |input: String| {
            let mut stream = Wire {
                input: Cursor::new(input.into_bytes()),
                output: Vec::new(),
            };
            request(
                &mut stream,
                host,
                origin,
                &verifier,
                token,
                &send,
                &page,
                &running,
                (Ipv4Addr::LOCALHOST.into(), &attempts),
            )
            .unwrap();
            String::from_utf8(stream.output).unwrap()
        };
        let anonymous = run(format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n"));
        assert!(anonymous.contains("action=/login"));
        assert!(!anonymous.contains("WWW-Authenticate"));
        let body = "password=test+%26+password";
        let signed_in = run(format!("POST /login HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\nContent-Length: {}\r\n\r\n{body}", body.len()));
        assert!(signed_in
            .contains("Set-Cookie: bell_session=session-token; Path=/; HttpOnly; SameSite=Strict"));
        let authorized = run(format!(
            "GET / HTTP/1.1\r\nHost: {host}\r\nCookie: bell_session={token}\r\n\r\n"
        ));
        assert!(authorized.ends_with("The schedule"));
    }

    #[test]
    fn ten_wrong_passwords_block_sign_in_for_five_minutes_per_address() {
        let password = Verifier::new("correct password").unwrap();
        let attempts = LoginAttempts::default();
        let host = "127.0.0.1:8214";
        let origin = "http://127.0.0.1:8214";
        let (send, _) = mpsc::channel();
        let page = Mutex::new("The schedule".into());
        let running = AtomicBool::new(true);
        let client = Ipv4Addr::LOCALHOST.into();
        let other_client = Ipv4Addr::new(127, 0, 0, 2).into();
        let run = |client, input: String| {
            let mut stream = Wire { input: Cursor::new(input.into_bytes()), output: Vec::new() };
            request(&mut stream, host, origin, &password, "session", &send, &page, &running,
                (client, &attempts)).unwrap();
            String::from_utf8(stream.output).unwrap()
        };
        let login = |body: &str| format!("POST /login HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        let browse = format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n");
        for _ in 0..9 {
            assert!(run(client, login("password=wrong")).starts_with("HTTP/1.1 401"));
            assert!(run(client, browse.clone()).starts_with("HTTP/1.1 401"));
        }
        let basic = STANDARD.encode("bell:wrong");
        let blocked = run(client, format!("GET / HTTP/1.1\r\nHost: {host}\r\nAuthorization: Basic {basic}\r\n\r\n"));
        assert!(blocked.starts_with("HTTP/1.1 429"));
        assert!(blocked.contains("Retry-After: 300\r\n"));
        assert!(blocked.contains("Too many incorrect passwords."));
        assert!(run(client, login("password=correct+password")).starts_with("HTTP/1.1 429"));
        assert!(run(other_client, login("password=correct+password")).starts_with("HTTP/1.1 303"));

        attempts.0.lock().unwrap().get_mut(&client).unwrap().locked_until =
            Some(Instant::now() - Duration::from_secs(1));
        assert!(run(client, login("password=correct+password")).starts_with("HTTP/1.1 303"));
        assert!(run(client, login("password=wrong")).starts_with("HTTP/1.1 401"));
    }

    #[test]
    fn authenticated_bell_edits_keep_all_selected_days_and_wait_for_the_desktop() {
        let attempts = LoginAttempts::default();
        let verifier = Verifier::new("sample password").unwrap();
        let host = "127.0.0.1:8214";
        let origin = "http://127.0.0.1:8214";
        let page = Mutex::new(String::new());
        let running = AtomicBool::new(true);
        let (send, receive) = mpsc::channel::<Request>();
        let desktop = std::thread::spawn(move || {
            let request = receive.recv_timeout(Duration::from_secs(3)).unwrap();
            let Action::SaveBell(fields) = request.action else {
                panic!("expected bell edit")
            };
            assert_eq!(fields["day"], ["1", "4", "7"]);
            assert_eq!(fields["name"], ["Assembly & rehearsal"]);
            request.reply.send(Ok(None)).unwrap();
        });
        let form = "name=Assembly+%26+rehearsal&time=09%3A05&day=1&day=4&day=7&enabled=1";
        let input = format!("POST /save-bell HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\nCookie: bell_session=test\r\nContent-Length: {}\r\n\r\n{form}", form.len());
        let mut stream = Wire {
            input: Cursor::new(input.into_bytes()),
            output: Vec::new(),
        };
        request(
            &mut stream,
            host,
            origin,
            &verifier,
            "test",
            &send,
            &page,
            &running,
            (Ipv4Addr::LOCALHOST.into(), &attempts),
        )
        .unwrap();
        assert!(String::from_utf8(stream.output)
            .unwrap()
            .starts_with("HTTP/1.1 303 See Other"));
        desktop.join().unwrap();
    }
}
