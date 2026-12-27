use crate::qsys::Config;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as V};
use std::{
    collections::BTreeMap,
    io::{self, BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    process::{Command, Stdio},
    sync::mpsc::*,
    time::{Duration, Instant},
};
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub site: String,
    pub address: String,
    pub user: String,
    #[serde(skip)]
    pub secret: String,
    pub named: String,
    pub interval: u64,
    pub legacy: bool,
    pub aliases: BTreeMap<String, String>,
    pub zones: String,
    pub priority: u32,
}
pub type Request = (String, V);
pub struct Link {
    pub tx: SyncSender<Request>,
    pub rx: Receiver<Request>,
}
pub fn set(component: &str, control: &str, value: V) -> Request {
    let v = json!({"Name":control,"Value":value});
    if component.is_empty() {
        ("Control.Set".into(), v)
    } else {
        (
            "Component.Set".into(),
            json!({"Name":component,"Controls":[v]}),
        )
    }
}
fn quote(s: &str) -> io::Result<String> {
    if !s.is_ascii() || s.chars().any(|c| c.is_control() || matches!(c, '"' | '\\')) {
        return Err(io::Error::other("Invalid ECP field"));
    }
    Ok(format!("\"{s}\""))
}
struct Legacy(BufReader<TcpStream>);
impl Legacy {
    fn ask(&mut self, line: String) -> io::Result<String> {
        writeln!(self.0.get_mut(), "{line}")?;
        let mut s = String::new();
        if (&mut self.0).take(65536).read_line(&mut s)? == 0 {
            return Err(io::Error::other("ECP disconnected"));
        }
        if !matches!(
            s.split_whitespace().next(),
            Some("sr" | "cv" | "cvv" | "login_success")
        ) {
            return Err(io::Error::other(s));
        }
        Ok(s.trim().into())
    }
    fn connect(p: &Profile) -> io::Result<Self> {
        let addr: SocketAddr = p
            .address
            .parse()
            .or_else(|_| format!("{}:1702", p.address).parse())
            .map_err(|_| io::Error::other("Invalid ECP IP"))?;
        let d = Duration::from_secs(3);
        let t = TcpStream::connect_timeout(&addr, d)?;
        t.set_read_timeout(Some(d))?;
        t.set_write_timeout(Some(d))?;
        let mut c = Self(BufReader::new(t));
        if !p.user.is_empty() {
            c.ask(format!("login {} {}", quote(&p.user)?, quote(&p.secret)?))?;
        }
        Ok(c)
    }
    fn run(
        &mut self,
        p: &Profile,
        rx: &Receiver<Request>,
        out: &dyn Fn(&str, V),
    ) -> io::Result<()> {
        let mut previous = BTreeMap::new();
        loop {
            let start = Instant::now();
            let status = self.ask("sg".into())?;
            if !status.starts_with("sr ") {
                return Err(io::Error::other("Expected ECP status response"));
            }
            out("latency", json!(start.elapsed().as_millis()));
            out(
                "status",
                json!({"ECP":status,"State":if status.split_whitespace().last()==Some("1"){"Active"}else{"Standby"}}),
            );
            for name in names(p) {
                let reply = self.ask(format!("cg {}", quote(name)?))?;
                if previous
                    .insert(name, reply.clone())
                    .is_some_and(|old| old != reply)
                {
                    out("event", json!({"change":reply}));
                }
                out(
                    "controls",
                    json!({"Name":"","Controls":[{"Name":name,"String":reply,"Direction":"Manual","Type":"ECP"}]}),
                );
            }
            match rx.recv_timeout(period(p)) {
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
                Err(_) => (),
                Ok((m, v)) => {
                    let id = quote(v["Name"].as_str().unwrap_or(""))?;
                    if m == "Control.Set" {
                        let cmd = if let Some(s) = v["Value"].as_str() {
                            format!("css {id} {}", quote(s)?)
                        } else if v["Value"].is_number() {
                            format!("csv {id} {}", v["Value"])
                        } else {
                            continue;
                        };
                        out("reply", json!(self.ask(cmd)?));
                    } else if m == "trigger" {
                        writeln!(self.0.get_mut(), "ct {id}")?;
                    }
                }
            }
        }
    }
}
fn period(p: &Profile) -> Duration {
    Duration::from_secs(p.interval.clamp(1, 20))
}
fn names(p: &Profile) -> Vec<&str> {
    p.named
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect()
}
fn qrc(p: &Profile, rx: &Receiver<Request>, out: &dyn Fn(&str, V)) -> io::Result<()> {
    let mut cfg = Config::default();
    cfg.address = p.address.clone();
    cfg.user = p.user.clone();
    cfg.password = p.secret.clone();
    let mut c = cfg.connect()?;
    let mut sub = false;
    let mut call = |m: &str, v: V| -> io::Result<V> {
        let result = c.call(m, v);
        for event in c.2.drain(..) {
            out("event", event);
        }
        match result {
            Err(e) if e.to_string().starts_with("Q-SYS:") => {
                out("warning", json!(format!("{m}: {e}")));
                Ok(V::Null)
            }
            other => other,
        }
    };
    let status = call("StatusGet", json!(0))?;
    if status.is_null() {
        return Err(io::Error::other("Status unavailable"));
    }
    out("status", status.clone());
    let components = call("Component.GetComponents", json!("test"))?;
    out("inventory", components.clone());
    let _ = call("PA.ZoneStatusConfigure", json!({"Enabled":true}))?;
    for item in components.as_array().into_iter().flatten() {
        let Some(n) = item["Name"].as_str() else {
            continue;
        };
        let controls = call("Component.GetControls", json!({"Name":n}))?;
        if controls.is_null() {
            continue;
        }
        out("controls", controls.clone());
        let list: Vec<_> = controls["Controls"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| v["Direction"].as_str().unwrap_or("").contains("Read"))
            .map(|v| json!({"Name":v["Name"]}))
            .collect();
        if !list.is_empty() {
            call(
                "ChangeGroup.AddComponentControl",
                json!({"Id":"bells","Component":{"Name":n,"Controls":list}}),
            )?;
            sub = true;
        }
    }
    for name in names(p) {
        let mut values = call("Control.Get", json!([name]))?;
        if let Some(v) = values.as_array_mut() {
            for item in v {
                item["Direction"] = json!("Manual");
            }
            out("controls", json!({"Name":"","Controls":values}));
            call(
                "ChangeGroup.AddControl",
                json!({"Id":"bells","Controls":[name]}),
            )?;
            sub = true;
        }
    }
    loop {
        match rx.recv_timeout(period(p)) {
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Err(_) => (),
            Ok((m, v)) => {
                let check = call("StatusGet", json!(0))?;
                if check["State"] != "Active" || check["DesignCode"] != status["DesignCode"] {
                    return Err(io::Error::other("Command blocked. Core or design changed"));
                }
                let result = call(&m, v)?;
                out("reply", json!({"method":m,"result":result}));
            }
        }
        let start = Instant::now();
        let now = call("StatusGet", json!(0))?;
        if now.is_null() || now["DesignCode"] != status["DesignCode"] {
            return Err(io::Error::other("Design changed or unavailable"));
        }
        out("latency", json!(start.elapsed().as_millis()));
        out("status", now);
        if sub {
            let changes = call("ChangeGroup.Poll", json!({"Id":"bells"}))?;
            out("changes", changes);
        }
    }
}
pub fn start(p: Profile) -> Link {
    let (tx, rx) = sync_channel(8);
    let (send, recv) = sync_channel(4096);
    std::thread::spawn(move || {
        let out = |s: &str, v: V| {
            let _ = send.send((s.into(), v));
        };
        loop {
            out("connecting", V::Null);
            let r = if p.legacy {
                Legacy::connect(&p).and_then(|mut c| c.run(&p, &rx, &out))
            } else {
                qrc(&p, &rx, &out)
            };
            match r {
                Ok(()) => break,
                Err(e) => out("offline", json!(e.to_string())),
            }
            loop {
                match rx.recv_timeout(Duration::from_secs(4)) {
                    Err(RecvTimeoutError::Disconnected) => return,
                    Err(_) => break,
                    Ok(_) => out("warning", json!("Dropped offline request")),
                }
            }
        }
    });
    Link { tx, rx: recv }
}
pub fn reflect(token: String, resource: &str) -> Receiver<String> {
    let (tx, rx) = channel();
    let path = resource.to_owned();
    std::thread::spawn(move || {
        let data = (|| -> io::Result<String> {
            if token.is_empty()
                || token.chars().any(char::is_control)
                || path.is_empty()
                || path.contains("..")
                || !path
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"/_-?=&,".contains(&b))
            {
                return Err(io::Error::other("Check token or resource"));
            }
            let mut c = Command::new("curl")
                .args(["-q", "-fsS", "--max-time", "12", "-H", "@-"])
                .arg(format!("https://reflect.qsc.com/api/public/v0/{path}"))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()?;
            writeln!(c.stdin.take().unwrap(), "Authorization: Bearer {token}")?;
            let o = c.wait_with_output()?;
            if !o.status.success() {
                return Err(io::Error::other(
                    "Reflect request failed. Check network, token and API access.",
                ));
            }
            Ok(serde_json::to_string_pretty(&serde_json::from_slice::<V>(
                &o.stdout,
            )?)?)
        })();
        let _ = tx.send(data.unwrap_or_else(|e| e.to_string()));
    });
    rx
}
