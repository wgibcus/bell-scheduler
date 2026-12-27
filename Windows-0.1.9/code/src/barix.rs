use eframe::egui::{self, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    devices: Vec<Device>,
    routes: BTreeMap<String, BTreeSet<SocketAddr>>,
    labels: BTreeMap<SocketAddr, String>,
    ttl: u8,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Device {
    name: String,
    ip: String,
    https: bool,
    legacy: bool,
}
impl Device {
    fn url(&self) -> Result<String, String> {
        let addr = self.ip.trim();
        let ip = addr
            .parse::<Ipv4Addr>()
            .or_else(|_| addr.parse::<SocketAddrV4>().map(|a| *a.ip()))
            .map_err(|_| "Enter the receiver IPv4 address, optionally with its web port.")?;
        if ip.is_multicast() || ip.is_unspecified() || ip.is_broadcast() || addr.ends_with(":0") {
            return Err("Use a device IP, not a multicast group.".into());
        }
        Ok(format!(
            "{}://{}",
            if self.https { "https" } else { "http" },
            addr
        ))
    }
}
impl Config {
    pub fn outputs(&self, key: &str, addresses: &[SocketAddr]) -> Vec<SocketAddr> {
        addresses
            .iter()
            .copied()
            .filter(|a| self.routes.get(key).is_none_or(|r| r.contains(a)))
            .collect()
    }
    pub fn ttl(&self) -> u32 {
        self.ttl.max(1).into()
    }
    pub fn prune(&mut self, addresses: &[SocketAddr]) {
        self.labels.retain(|k, _| addresses.contains(k));
        for r in self.routes.values_mut() {
            r.retain(|k| addresses.contains(k));
        }
    }
}
#[derive(Clone)]
struct Action {
    method: &'static str,
    path: String,
    body: Value,
}
impl Action {
    fn get(path: &str) -> Self {
        Self {
            method: "GET",
            path: path.into(),
            body: Value::Null,
        }
    }
    fn put(path: &str, body: Value) -> Self {
        Self {
            method: "PUT",
            path: path.into(),
            body,
        }
    }
    fn legacy(cmd: String) -> Self {
        Self::get(&format!("rc.cgi?{cmd}"))
    }
}
fn request(d: &Device, key: &str, a: &Action) -> Result<String, String> {
    let base = d.url()?;
    let url = if d.legacy {
        format!("{base}/{}", a.path)
    } else {
        format!("{base}/api/v1/{}", a.path)
    };
    if key.chars().any(char::is_control) {
        return Err("Invalid API key".into());
    }
    let mut cmd = Command::new("curl");
    cmd.args([
        "-q",
        "--noproxy",
        "*",
        "--silent",
        "--show-error",
        "--fail-with-body",
        "--max-time",
        "25",
        "--connect-timeout",
        "4",
        "--max-filesize",
        "4194304",
        "--request",
        a.method,
        "--header",
        "@-",
    ]);

    if a.method == "POST" {
        let path = std::path::Path::new(a.body.as_str().unwrap_or(""));
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        if !file.metadata().is_ok_and(|m| m.is_file()) {
            return Err("Choose an audio file".into());
        }
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("Invalid filename")?;
        if name.contains(['"', ',', ';', '\\', '\n', '\r']) {
            return Err("Rename the file without separators".into());
        }
        let absolute = path.canonicalize().map_err(|e| e.to_string())?;
        let source = absolute.to_str().ok_or("Use a UTF-8 file path")?;
        if source.contains(['"', '\\', '\r', '\n']) {
            return Err("Choose a simpler file path".into());
        }
        cmd.arg("-F")
            .arg(format!("file=@\"{source}\";filename=\"{name}\""));
    } else if !a.body.is_null() {
        let mut file = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
        serde_json::to_writer(&mut file, &a.body).map_err(|e| e.to_string())?;
        return execute(
            cmd.args(["-H", "Content-Type: application/json", "--data-binary"])
                .arg(format!("@{}", file.path().display())),
            &url,
            key,
        );
    }
    let result = execute(&mut cmd, &url, key);

    result
}
fn execute(cmd: &mut Command, url: &str, key: &str) -> Result<String, String> {
    let mut child = cmd
        .arg(url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    if !key.is_empty() {
        writeln!(child.stdin.take().unwrap(), "X-API-Key: {key}").map_err(|e| e.to_string())?
    }
    let o = child.wait_with_output().map_err(|e| e.to_string())?;
    let raw = String::from_utf8_lossy(&o.stdout);
    if !o.status.success() {
        return Err(format!(
            "{} {}",
            String::from_utf8_lossy(&o.stderr),
            raw.chars().take(350).collect::<String>()
        ));
    }
    if let Ok(v) = serde_json::from_slice::<Value>(&o.stdout) {
        if let Some(result) = v["result"].as_str().filter(|r| *r != "OK") {
            return Err(result.into());
        }
        return Ok(serde_json::to_string_pretty(&v).unwrap());
    }
    Ok(if raw.trim().is_empty() {
        "Request delivered. Verify the receiver state.".into()
    } else {
        raw.into_owned()
    })
}
#[derive(Default)]
pub struct Panel {
    tab: usize,
    index: usize,
    key: String,
    route: String,
    volume: u8,
    id: u8,
    relay: u8,
    announcement: u8,
    sonic: bool,
    file: String,
    path: String,
    source: String,
    track: i32,
    pending: Option<Action>,
    rx: Option<Receiver<Result<String, String>>>,
    output: String,
    last: String,
    watch: bool,
    next: Option<Instant>,
    reset: String,
}
impl Panel {
    fn clear(&mut self) {
        let tab = self.tab;
        let index = self.index;
        *self = Self {
            tab,
            index,
            ..Default::default()
        };
    }
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        c: &mut Config,
        raw: &mut String,
        desk: &mut crate::Desk,
    ) {
        ui.horizontal_wrapped(|ui| {
            for (i, name) in [
                "Destinations",
                "Zones",
                "Devices",
                "Audio",
                "Sources",
                "Files",
                "I/O",
                "System",
                "Phone paging",
            ]
            .iter()
            .enumerate()
            {
                if ui.selectable_value(&mut self.tab, i, *name).clicked() {
                    self.pending = None;
                    self.watch = false;
                }
            }
        });
        if self.tab == 8 {desk.phone.ui(ui,&crate::console::barix_clients(raw).unwrap_or_default());return;}
        if self.tab == 0 {
            ui.label("RTP stereo · 44.1 kHz · 16-bit PCM. One device or multicast group per line.");
            ui.add(
                egui::TextEdit::multiline(raw)
                    .hint_text("239.10.10.1:5004")
                    .desired_rows(6)
                    .desired_width(ui.available_width())
                    .char_limit(3000),
            );
            ui.horizontal(|ui| {
                ui.label("Multicast TTL");
                c.ttl = c.ttl.max(1);
                ui.add(egui::DragValue::new(&mut c.ttl).range(1..=255));
                ui.label("Clear the list to disable Barix streaming.");
            });
            return;
        }
        if self.tab == 1 {
            let Ok(addresses) = crate::console::barix_clients(raw) else {
                ui.label("Correct the addresses in Destinations first.");
                return;
            };
            if addresses.is_empty() {
                ui.label("Add receivers or groups in Destinations first.");
                return;
            }
            let mut routes: Vec<String> = ["Manual bell", "Music", "Emergency", "Microphone"]
                .map(String::from)
                .into();
            routes.extend(desk.schedule.bells.iter().map(|b| crate::qsys::bell(&b.name, b.minute)));
            if self.route.is_empty() {
                self.route = routes[0].clone();
            }
            egui::ComboBox::from_id_salt("barix-route")
                .selected_text(&self.route)
                .show_ui(ui, |ui| {
                    for r in routes {
                        ui.selectable_value(&mut self.route, r.clone(), r);
                    }
                });
            ui.horizontal(|ui| {
                if ui.button("All, including future devices").clicked() {
                    c.routes.remove(&self.route);
                }
                if ui.button("None").clicked() {
                    c.routes.insert(self.route.clone(), BTreeSet::new());
                }
            });
            ui.label("Checked destinations receive this sound. A multicast address includes every subscribed receiver.");
            egui::Grid::new("barix-zones").striped(true).show(ui, |ui| {
                for a in &addresses {
                    let mut on = c.routes.get(&self.route).is_none_or(|r| r.contains(a));
                    if ui.checkbox(&mut on, a.to_string()).changed() {
                        let r = c
                            .routes
                            .entry(self.route.clone())
                            .or_insert_with(|| addresses.iter().copied().collect());
                        if on {
                            r.insert(*a);
                        } else {
                            r.remove(a);
                        }
                    }
                    ui.add(
                        egui::TextEdit::singleline(c.labels.entry(*a).or_default())
                            .hint_text("Zone name"),
                    );
                    ui.end_row();
                }
            });
            return;
        }
        ui.horizontal_wrapped(|ui| {
            self.index = self.index.min(c.devices.len().saturating_sub(1));
            for (i, d) in c.devices.iter().enumerate() {
                let label = if d.name.is_empty() {
                    format!("Unit {}", i + 1)
                } else {
                    d.name.clone()
                };
                if ui.selectable_value(&mut self.index, i, label).clicked() {
                    self.clear();
                }
            }
            if ui.button("+ Receiver").clicked() {
                self.index = c.devices.len();
                c.devices.push(Device {
                    https: true,
                    ..Default::default()
                });
                self.tab = 2;
                self.clear();
            }
        });
        if c.devices.is_empty() {
            ui.label("Add a receiver to manage its settings. Management uses its individual address, separate from RTP destinations.");
            return;
        }
        if self.tab == 2 && ui.button("Remove selected profile").clicked() {
            c.devices.remove(self.index);
            self.clear();
            return;
        }
        let d = &mut c.devices[self.index];
        if self.tab == 2 {
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut d.name)
                        .desired_width(130.)
                        .hint_text("Room name"),
                );
                let changed = ui
                    .add(
                        egui::TextEdit::singleline(&mut d.ip)
                            .desired_width(150.)
                            .hint_text("IP or IP:port"),
                    )
                    .changed();
                let tls = ui.checkbox(&mut d.https, "HTTPS").changed();
                if changed || tls {
                    self.clear();
                }
            });
            ui.horizontal(|ui| {
                if ui
                    .selectable_value(&mut d.legacy, false, "IP Audio Client")
                    .changed()
                    || ui
                        .selectable_value(&mut d.legacy, true, "Streaming Client")
                        .changed()
                {
                    self.clear();
                }
            });
            if !d.legacy {
                ui.add(
                    egui::TextEdit::singleline(&mut self.key)
                        .password(true)
                        .hint_text("API key · current device session only"),
                );
            }
            if !d.https {
                ui.label("HTTP is unencrypted. Use only on a trusted isolated network.");
            }
        }
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            if let Ok(url) = d.url() {
                ui.hyperlink_to("Open device web interface", url);
            }
            if ui.button("Refresh status").clicked() {
                action = Some(Action::get("status"))
            }
            ui.checkbox(&mut self.watch, "Monitor every 10 s");
        });
        if d.legacy {
            ui.label("Streaming Client CGI · use the device web interface for password-protected commands and firmware settings.");
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::Slider::new(&mut self.volume, 0..=100).suffix("%"));
                if ui.button("Set volume").clicked() {
                    action = Some(Action::legacy(format!("V={}", self.volume)));
                }
                for (label, n) in [
                    ("Toggle mute", 8),
                    ("Restart stream", 1),
                    ("Previous", 5),
                    ("Next", 4),
                    ("Shuffle on", 6),
                    ("Shuffle off", 7),
                    ("Standby", 101),
                    ("Wake", 102),
                ] {
                    if ui.button(label).clicked() {
                        action = Some(Action::legacy(format!("c={n}")));
                    }
                }
                ui.add(egui::DragValue::new(&mut self.track).range(-1..=9999));
                if ui.button("Play priority track").clicked() {
                    action = Some(Action::legacy(format!("S={}", self.track)));
                }
            });
        } else {
            self.id = self.id.clamp(1, 5);
            let id = self.id;
            ui.horizontal_wrapped(|ui| {
                let reads: &[(&str, &str)] = match self.tab {
                    2 => &[("Version", "version"), ("Network", "network")],
                    3 => &[("Read volume", "volume"), ("Read SonicIP", "sonicip")],
                    4 => &[
                        ("Read sources", "sources"),
                        ("Source status", "sources/status"),
                    ],
                    5 => &[
                        ("List files", "audio-files"),
                        ("Playback status", "file/status"),
                    ],
                    6 => &[("Inputs", "inputs"), ("Relays", "relays")],
                    _ => &[("Version", "version"), ("Network", "network")],
                };
                for (name, path) in reads {
                    if ui.button(*name).clicked() {
                        action = Some(Action::get(path));
                    }
                }
            });
            if matches!(self.tab, 4 | 5) {
                ui.horizontal(|ui| {
                    ui.label("Source ID");
                    ui.add(egui::DragValue::new(&mut self.id).range(1..=5));
                });
            }
            let volume = self.volume;
            ui.horizontal_wrapped(|ui|{
 if matches!(self.tab,3|4){ui.add(egui::Slider::new(&mut self.volume,0..=100).suffix("%"));}
 match self.tab{
 3=>{
 for (label,path,v) in [("Set volume","volume",json!({"volume":volume})),("Mute","mute",json!({"mute":true})),("Unmute","mute",json!({"mute":false}))]{
 if ui.button(label).clicked(){action=Some(Action::put(path,v));}}
 ui.checkbox(&mut self.sonic,"SonicIP");
 if ui.button("Apply SonicIP & volume").clicked(){action=Some(Action::put("sonicip",json!({"enabled":self.sonic,"volume":volume})));}
 },
 4=>{
 for (label,path,v) in [("Set source volume","source/volume",json!({"id":id,"volume":volume})),("Enable","source/enable",json!({"id":id,"enable":true})),("Disable","source/enable",json!({"id":id,"enable":false}))]{
 if ui.button(label).clicked(){action=Some(Action::put(path,v));}}
 ui.add(egui::Slider::new(&mut self.announcement,0..=100).text("Announcements"));
 if ui.button("Apply scheduler levels").clicked(){action=Some(Action::put("source/volume",json!({"id":id,"vol_announcement":self.announcement,"vol_playlist":volume})));}
 },
 5=>{
 ui.add(egui::TextEdit::singleline(&mut self.file).hint_text("Receiver filename"));
 if !self.file.trim().is_empty(){
 if ui.button("Play").clicked(){action=Some(Action::put("file/play",json!({"id":id,"filename":self.file})));}
 if ui.button("Delete file").clicked(){action=Some(Action{method:"DELETE",path:"file/delete".into(),body:json!({"filename":self.file})});}}
 if ui.button("Stop").clicked(){action=Some(Action::put("file/stop",json!({"id":id})));}
 egui::ComboBox::from_id_salt("barix-library").selected_text("Choose local audio").show_ui(ui,|ui|{
 let mut paths=desk.bell_sounds();
 paths.extend(desk.console.prefs.tracks.iter().cloned());
 paths.sort();paths.dedup();
 for path in paths{
 if let Some(name)=path.file_name(){
 if ui.selectable_label(false,name.to_string_lossy()).clicked(){
 self.path=path.display().to_string();self.file=name.to_string_lossy().into_owned();
 }
 }
 }
 });
 ui.add(egui::TextEdit::singleline(&mut self.path).hint_text("Local audio file path"));
 if ui.button("Upload").clicked(){action=Some(Action{method:"POST",path:"file/upload".into(),body:json!(self.path)});}
 },
 6=>{self.relay=self.relay.max(1);ui.label("Relay");ui.add(egui::DragValue::new(&mut self.relay).range(1..=255));
 for(label,value)in [("Activate","1"),("Deactivate","0")]{if ui.button(label).clicked(){action=Some(Action::put("relay",json!({format!("relay{}",self.relay):value})));}}},
 7=>{
 if ui.button("Reboot receiver").clicked(){action=Some(Action::put("reboot",Value::Null));}
 ui.label("Factory reset erases device settings. Type RESET to unlock.");
 ui.add(egui::TextEdit::singleline(&mut self.reset).desired_width(80.));
 if ui.add_enabled(self.reset=="RESET",egui::Button::new("Factory reset")).clicked(){action=Some(Action::put("reset",Value::Null));self.reset.clear();}
 },_=>()
 }});
            if self.tab == 4 {
                ui.small("Enabling or disabling a source may restart the receiver. The first slider sets playlist volume for scheduler sources.");
            }
            if self.tab == 4 {
                ui.collapsing("Advanced · replace all source settings",|ui|{
 ui.label("Read sources first. Save a copy before editing. Changes may restart the receiver.");
 if ui.button("Copy configuration").clicked(){ui.ctx().copy_text(self.source.clone());}
 ui.add(egui::TextEdit::multiline(&mut self.source).desired_rows(5).desired_width(ui.available_width()));
 if ui.button("Review replacement").clicked(){match serde_json::from_str::<Value>(&self.source){Ok(v) if v["sources"].is_object()=>action=Some(Action::put("sources",v)),_=>self.output="Expected source configuration JSON with a sources object".into()}}
 });
            }
        }
        if let Some(Ok(result)) = self.rx.as_ref().map(|rx| rx.try_recv()) {
            self.rx = None;
            if self.last == "volume" {
                if let Some(v) = result
                    .as_ref()
                    .ok()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .and_then(|v| v["volume"].as_u64())
                {
                    self.volume = v.min(100) as u8;
                }
            }
            if self.last == "sources" && self.source.is_empty() {
                if let Ok(s) = &result {
                    self.source = s.clone();
                }
            }
            self.output = format!(
                "{} · {}\n{}",
                chrono::Local::now().format("%H:%M:%S"),
                self.last,
                result.unwrap_or_else(|e| format!("Failed: {e}"))
            );
        }
        let mut send = None;
        if let Some(a) = action {
            self.watch = false;
            self.pending = None;
            if a.method == "GET" && !a.path.starts_with("rc.cgi") {
                send = Some(a)
            } else {
                self.pending = Some(a);
            }
        }
        if let Some(a) = &self.pending {
            ui.label(format!(
                "Confirm {} on {} · {}",
                a.path,
                d.ip,
                if a.path == "sources" {
                    "Replace every source configuration".into()
                } else {
                    a.body.to_string()
                }
            ));
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(self.rx.is_none(), egui::Button::new("Send to receiver"))
                    .clicked()
                {
                    send = self.pending.take();
                }
                if ui.button("Discard").clicked() {
                    self.pending = None;
                }
            });
        }
        if self.watch
            && self.next.is_none_or(|t| Instant::now() >= t)
            && self.rx.is_none()
            && self.pending.is_none()
        {
            send = Some(Action::get("status"));
        }
        if let Some(a) = send {
            self.next = Some(Instant::now() + Duration::from_secs(10));
            self.last = a.path.clone();
            let (tx, rx) = mpsc::channel();
            self.rx = Some(rx);
            let device = d.clone();
            let key = self.key.clone();
            std::thread::spawn(move || {
                let _ = tx.send(request(&device, &key, &a));
            });
        }
        if self.rx.is_some() {
            ui.label("Contacting receiver…");
        }
        egui::ScrollArea::vertical()
            .id_salt("barix-output")
            .max_height(175.)
            .show(ui, |ui| {
                ui.monospace(&self.output);
            });
        ui.small("Receiver commands take effect immediately after confirmation. Save remote audio stores profiles and routing only.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn routing() {
        let mut c = Config::default();
        let a = [
            "239.1.2.3:5004".parse().unwrap(),
            "192.0.2.9:5004".parse().unwrap(),
        ];
        c.routes.insert("Music".into(), BTreeSet::from([a[0]]));
        c.routes.insert("Manual bell".into(), BTreeSet::new());
        c.labels.insert(a[0], "Library".into());
        let mut c: Config = serde_json::from_slice(&serde_json::to_vec(&c).unwrap()).unwrap();
        assert_eq!(c.outputs("Music", &a), vec![a[0]]);
        assert!(c.outputs("Manual bell", &a).is_empty());
        assert_eq!(c.outputs("Emergency", &a), a);
        c.prune(&a[1..]);
        assert!(c.outputs("Music", &a).is_empty());
    }
    #[test]
    fn separate_management() {
        let mut d = Device {
            ip: "239.2.3.4".into(),
            ..Default::default()
        };
        assert!(d.url().is_err());
        d.ip = "192.0.2.1:8080".into();
        assert_eq!(d.url().unwrap(), "http://192.0.2.1:8080");
        d.ip = "192.0.2.1/other".into();
        assert!(d.url().is_err());
    }
}
