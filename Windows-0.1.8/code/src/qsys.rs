use eframe::egui;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    time::Duration,
};

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Zone {
    label: String,
    control: String,
    selected: bool,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub enabled: bool,
    pub(crate) address: String,
    pub(crate) user: String,
    pub password: String,
    zones: Vec<Zone>,
    pages: BTreeMap<String, ScheduledPage>,
    overrides: BTreeMap<String, BTreeSet<String>>,
    #[serde(skip)]
    route: String,
    #[serde(skip)]
    status: String,
}
fn err(s: &str) -> io::Error {
    io::Error::other(format!("Q-SYS: {s}"))
}
pub fn bell(name: &str, minute: u16) -> String {
    format!("Bell · {:02}:{:02} · {name}", minute / 60, minute % 60)
}
#[derive(Clone, Default, Serialize, Deserialize)]
struct ScheduledPage {
    message: String,
    zones: String,
    priority: u32,
    approved: bool,
}
impl ScheduledPage {
    fn request(&self) -> io::Result<Value> {
        let ids = self
            .zones
            .split(',')
            .map(|s| s.trim().parse::<u64>())
            .collect::<Result<BTreeSet<_>, _>>()
            .map_err(|_| err("Enter comma-separated PA zone numbers."))?;
        crate::av::route(&ids, self.priority, None, &self.message)
            .ok_or_else(|| err("Specify message, positive priority and PA destinations."))
    }
}
impl Config {
    pub fn scheduled_page(&self, key: &str) -> io::Result<bool> {
        let Some(page) = self
            .pages
            .get(key)
            .filter(|p| p.approved && key.starts_with("Bell · "))
        else {
            return Ok(false);
        };
        let request = page.request()?;
        let mut c = self.connect()?;
        if c.call("StatusGet", json!(0))?["State"] != "Active" {
            return Err(err("PA Core is not active"));
        }
        let response = c.call("PA.PageSubmit", request)?;
        if !response["PageID"].is_number() {
            return Err(err("Core did not acknowledge page"));
        }
        Ok(true)
    }
    fn addr(&self) -> io::Result<SocketAddr> {
        let a = self.address.trim();
        a.parse::<SocketAddr>()
            .or_else(|_| format!("{a}:1710").parse())
            .map_err(|_| err("Enter the Core IP address."))
    }
    pub fn validate(&self) -> io::Result<()> {
        for page in self.pages.values().filter(|p| p.approved) {
            self.addr()?;
            page.request()?;
        }
        if !self.enabled {
            return Ok(());
        }
        self.addr()?;
        let mut names = BTreeSet::new();
        let mut ids = BTreeSet::new();
        if self.zones.is_empty()
            || self.zones.iter().any(|z| {
                z.label.trim().is_empty()
                    || z.control.trim().is_empty()
                    || z.control.trim() != z.control
                    || !names.insert(z.label.trim().to_lowercase())
                    || !ids.insert(z.control.to_lowercase())
            })
        {
            return Err(err("Give each zone a unique name and named mute control."));
        }
        Ok(())
    }
    fn plan(&self, key: &str) -> Vec<(String, bool)> {
        let mut p: Vec<_> = self
            .zones
            .iter()
            .map(|z| {
                let active = self
                    .overrides
                    .get(key)
                    .map_or(z.selected, |set| set.contains(&z.control));
                (z.control.clone(), !active)
            })
            .collect();
        p.sort_by_key(|(_, mute)| !*mute);
        p
    }
    pub(crate) fn connect(&self) -> io::Result<Core> {
        let wait = Duration::from_secs(2);
        let stream = TcpStream::connect_timeout(&self.addr()?, wait)
            .map_err(|e| err(&format!("Core unavailable. {e}")))?;
        stream.set_read_timeout(Some(wait))?;
        stream.set_write_timeout(Some(wait))?;
        let mut c = Core(BufReader::new(stream), 0, Vec::new());
        if !self.user.is_empty() {
            c.call("Logon", json!({"User":self.user,"Password":self.password}))?;
        }
        Ok(c)
    }
    pub fn open(&self, key: &str) -> io::Result<Option<Guard>> {
        if !self.enabled {
            return Ok(None);
        }
        self.validate()?;
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(crate::service::schedule_path().with_extension("qsys-lock"))?;
        file.try_lock()
            .map_err(|_| err("Another announcement is using the zones."))?;
        let mut c = self.connect()?;
        let plan = self.plan(key);
        let mut guard = Guard(self.clone(), file);
        if let Err(e) = apply(&plan, |method, params| c.call(method, params)) {
            guard.close();
            return Err(e);
        }
        Ok(Some(guard))
    }
    pub fn ui(&mut self, ui: &mut egui::Ui, bells: &[crate::schedule::Bell]) {
        ui.horizontal(|ui| {
            ui.heading("Q-SYS zones");
            ui.checkbox(&mut self.enabled, "Enable Core routing");
        });
        ui.label("Connect Windows audio out to a dedicated Core input. Map every destination to its own named mute on that input. Use a trusted network (plain TCP).");
        ui.horizontal_wrapped(|ui| {
            ui.label("Core IP");
            ui.add(
                egui::TextEdit::singleline(&mut self.address)
                    .hint_text("192.0.2.10:1710")
                    .desired_width(145.),
            );
            ui.label("User");
            ui.add(egui::TextEdit::singleline(&mut self.user).desired_width(90.));
            ui.label("Password");
            ui.add(
                egui::TextEdit::singleline(&mut self.password)
                    .password(true)
                    .desired_width(100.),
            );
        });
        ui.label("Optional credentials are saved locally. Check controls reads the Core without playing audio.");
        let mut routes = vec![
            "Manual bell".to_owned(),
            "Music".into(),
            "Emergency".into(),
            "Microphone".into(),
        ];
        routes.extend(bells.iter().map(|b| bell(&b.name, b.minute)));
        ui.horizontal_wrapped(|ui| {
            ui.label("Route");
            egui::ComboBox::from_id_salt("q-route")
                .selected_text(if self.route.is_empty() {
                    "Default zones"
                } else {
                    &self.route
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.route, String::new(), "Default zones");
                    for key in routes {
                        ui.selectable_value(&mut self.route, key.clone(), key);
                    }
                });
            if !self.route.is_empty() {
                let mut custom = self.overrides.contains_key(&self.route);
                if ui.checkbox(&mut custom, "Custom zones").changed() {
                    if custom {
                        self.overrides.insert(
                            self.route.clone(),
                            self.zones
                                .iter()
                                .filter(|z| z.selected)
                                .map(|z| z.control.clone())
                                .collect(),
                        );
                    } else {
                        self.overrides.remove(&self.route);
                    }
                }
            }
        });
        if self.route.starts_with("Bell · ") {
            let page = self.pages.entry(self.route.clone()).or_default();
            ui.group(|ui|{
                ui.strong("Scheduled PA Router message");
                ui.label("Replaces this bell’s sound on all outputs. Uses this Core even when named mute routing is off. Use only commissioned priorities.");
                ui.horizontal_wrapped(|ui|{
                    let a=ui.add(egui::TextEdit::singleline(&mut page.message).hint_text("Core message file").desired_width(150.));
                    let b=ui.add(egui::TextEdit::singleline(&mut page.zones).hint_text("Zone IDs e.g. 1,3").desired_width(110.));
                    ui.label("Priority");
                    let d=ui.add(egui::DragValue::new(&mut page.priority));
                    if a.changed()||b.changed()||d.changed(){page.approved=false;}
                });
                ui.add_enabled(page.approved||page.request().is_ok(),egui::Checkbox::new(&mut page.approved,"Confirm automatic paging for this bell"));
            });
        }
        let editable = self.route.is_empty() || self.overrides.contains_key(&self.route);
        let mut selection = self.overrides.get_mut(&self.route);
        ui.horizontal(|ui| {
            if ui.button("+ Zone").clicked() {
                self.zones.push(Zone::default());
            }
            for (title, on) in [("All", true), ("None", false)] {
                if ui.add_enabled(editable, egui::Button::new(title)).clicked() {
                    if let Some(s) = selection.as_deref_mut() {
                        s.clear();
                        if on {
                            s.extend(self.zones.iter().map(|z| z.control.clone()));
                        }
                    } else {
                        for z in &mut self.zones {
                            z.selected = on;
                        }
                    }
                }
            }
            ui.label("Checked zones receive audio. None mutes every mapped zone.");
        });
        let mut remove = None;
        let mut rename = None;
        egui::ScrollArea::vertical()
            .id_salt("q-list")
            .max_height(176.)
            .show(ui, |ui| {
                egui::Grid::new("q-zones").striped(true).show(ui, |ui| {
                    ui.strong("Send");
                    ui.strong("Zone name");
                    ui.strong("Named mute control");
                    ui.end_row();
                    for (i, z) in self.zones.iter_mut().enumerate() {
                        let mut on = selection
                            .as_ref()
                            .map_or(z.selected, |s| s.contains(&z.control));
                        if ui
                            .add_enabled(editable, egui::Checkbox::without_text(&mut on))
                            .changed()
                        {
                            if let Some(s) = selection.as_deref_mut() {
                                if on {
                                    s.insert(z.control.clone());
                                } else {
                                    s.remove(&z.control);
                                }
                            } else {
                                z.selected = on;
                            }
                        }
                        ui.add(
                            egui::TextEdit::singleline(&mut z.label)
                                .hint_text("Hall")
                                .desired_width(135.),
                        );
                        let old = z.control.clone();
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut z.control)
                                    .hint_text("Bell_Hall_Mute")
                                    .desired_width(160.),
                            )
                            .changed()
                        {
                            rename = Some((old, z.control.clone()));
                        }
                        if ui.button("Remove").clicked() {
                            remove = Some(i);
                        }
                        ui.end_row();
                    }
                });
            });
        if let Some((old, new)) = rename {
            for set in self.overrides.values_mut() {
                if set.remove(&old) {
                    set.insert(new.clone());
                }
            }
        }
        if let Some(i) = remove {
            let old = self.zones.remove(i);
            for set in self.overrides.values_mut() {
                set.remove(&old.control);
            }
        }
        if ui.button("Check controls").clicked() {
            self.status = (|| -> io::Result<String> {
                let mut cfg = self.clone();
                cfg.enabled = true;
                cfg.validate()?;
                let mut c = cfg.connect()?;
                let plan = cfg.plan(&cfg.route);
                let v = c.call("Control.Get", names(&plan))?;
                for (name, _) in &plan {
                    read(&v, name)?;
                }
                Ok(format!("Core replied · {} controls found", plan.len()))
            })()
            .unwrap_or_else(|e| e.to_string());
        }
        ui.label(&self.status);
    }
}
pub(crate) struct Core<T = TcpStream>(BufReader<T>, u64, pub(crate) Vec<Value>);
impl<T: Read + Write> Core<T> {
    pub(crate) fn call(&mut self, method: &str, params: Value) -> io::Result<Value> {
        self.1 += 1;
        let mut bytes = serde_json::to_vec(
            &json!({"jsonrpc":"2.0","id":self.1,"method":method,"params":params}),
        )?;
        bytes.push(0);
        self.0.get_mut().write_all(&bytes)?;
        let deadline = std::time::Instant::now() + Duration::from_secs(6);
        for _ in 0..4096 {
            if std::time::Instant::now() > deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Core response deadline exceeded",
                ));
            }
            let mut reply = vec![];
            (&mut self.0).take(8388608).read_until(0, &mut reply)?;
            if reply.pop() != Some(0) {
                return Err(err("Incomplete Core reply."));
            }
            let v: Value = serde_json::from_slice(&reply)?;
            if v["id"] != self.1 {
                if v.get("method").is_some() && self.2.len() < 4096 {
                    self.2.push(v);
                }
                continue;
            }
            if let Some(e) = v.get("error").filter(|e| !e.is_null()) {
                return Err(err(e["message"].as_str().unwrap_or("Command rejected.")));
            }
            return Ok(v.get("result").unwrap_or(&v["response"]).clone());
        }
        Err(err("No matching Core reply."))
    }
}
type Plan = [(String, bool)];
fn names(p: &Plan) -> Value {
    json!(p.iter().map(|x| &x.0).collect::<Vec<_>>())
}
fn read(v: &Value, name: &str) -> io::Result<bool> {
    let value = &v
        .as_array()
        .and_then(|a| a.iter().find(|a| a["Name"] == name))
        .ok_or_else(|| err(&format!("Missing control {name}")))?["Value"];
    value
        .as_bool()
        .or_else(|| match value.as_f64()? {
            0. => Some(false),
            1. => Some(true),
            _ => None,
        })
        .ok_or_else(|| err("Expected a binary mute control."))
}
fn apply(p: &Plan, mut call: impl FnMut(&str, Value) -> io::Result<Value>) -> io::Result<()> {
    let initial = call("Control.Get", names(p))?;
    for (name, _) in p {
        read(&initial, name)?;
    }
    for (name, mute) in p {
        if read(&initial, name)? != *mute {
            call("Control.Set", json!({"Name":name,"Value":u8::from(*mute)}))?;
        }
    }
    let after = call("Control.Get", names(p))?;
    for (name, mute) in p {
        if read(&after, name)? != *mute {
            return Err(err(&format!("Mute verification failed for {name}")));
        }
    }
    Ok(())
}
pub struct Guard(Config, std::fs::File);
impl Guard {
    fn close(&mut self) {
        if self.0.enabled {
            self.0.enabled = false;
            if let Ok(mut c) = self.0.connect() {
                for z in &self.0.zones {
                    if let Err(e) = c.call("Control.Set", json!({"Name":z.control,"Value":1})) {
                        eprintln!("Q-SYS mute failed: {e}");
                    }
                }
            } else {
                eprintln!("Q-SYS unavailable during mute reset");
            }
        }
        let _ = self.1.unlock();
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        self.close()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config() -> Config {
        Config {
            enabled: true,
            address: "192.0.2.1".into(),
            zones: ["Hall", "Office", "Yard"]
                .into_iter()
                .map(|name| Zone {
                    label: name.into(),
                    control: name.into(),
                    selected: name == "Hall",
                })
                .collect(),
            ..Default::default()
        }
    }
    #[test]
    fn zone_overrides_are_independent() {
        let mut c = config();
        let key = bell("Start", 540);
        c.overrides.insert(
            key.clone(),
            BTreeSet::from(["Office".into(), "Yard".into()]),
        );
        c.overrides.insert("Music".into(), BTreeSet::new());
        let c: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert!(c.validate().is_ok());
        assert_eq!(c.addr().unwrap().port(), 1710);
        assert!(c.plan("Music").iter().all(|z| z.1));
        assert_eq!(
            c.plan(&bell("Start", 541)).last().unwrap(),
            &("Hall".to_string(), false)
        );
        let mut state = json!([{"Name":"Office","Value":1},{"Name":"Hall","Value":0},{"Name":"Yard","Value":1}]);
        let mut commands = Vec::new();
        apply(&c.plan(&key), |m, p| {
            if m == "Control.Get" {
                return Ok(state.clone());
            }
            commands.push(p.clone());
            for item in state.as_array_mut().unwrap() {
                if item["Name"] == p["Name"] {
                    item["Value"] = p["Value"].clone();
                }
            }
            Ok(Value::Null)
        })
        .unwrap();
        assert_eq!(commands[0], json!({"Name":"Hall","Value":1}));
        assert_eq!(commands.len(), 3);
        assert!(!read(&state, "Office").unwrap() && !read(&state, "Yard").unwrap());
    }
    #[test]
    fn reject_missing_duplicate_and_unconfirmed_routes() {
        let mut c = config();
        assert!(apply(&c.plan("Music"), |_, _| Ok(json!([]))).is_err());
        assert!(apply(&c.plan("Music"), |_, _| Ok(
            json!([{"Name":"Hall","Value":1},{"Name":"Office","Value":0},{"Name":"Yard","Value":0}])
        ))
        .is_err());
        c.zones[1].control = "Hall".into();
        assert!(c.validate().is_err());
    }
}

impl Config {
    fn keys(bells: &[crate::schedule::Bell]) -> Vec<String> {
        let mut keys = vec![
            String::new(),
            "Manual bell".into(),
            "Music".into(),
            "Emergency".into(),
            "Microphone".into(),
        ];
        for b in bells {
            let k = bell(&b.name, b.minute);
            if !keys.contains(&k) {
                keys.push(k);
            }
        }
        keys
    }
    pub fn web(&self, bells: &[crate::schedule::Bell], html: &mut String) {
        use crate::browser::escape;
        use std::fmt::Write;
        if !self.enabled {
            return;
        }
        html.push_str("<section class=card><details><summary>Q-SYS zones</summary><p>Check the rooms to receive audio. Changes apply on the next playback.</p>");
        for key in Self::keys(bells) {
            let title = if key.is_empty() {
                "Default zones".into()
            } else {
                escape(&key)
            };
            let _=write!(html,"<details><summary>{title}</summary><form method=post action=/remote-audio class=editor><input type=hidden name=qroute value=\"{}\">",escape(&key));
            if !key.is_empty() {
                let _ = write!(
                    html,
                    "<label><input type=checkbox name=custom {}> Use custom zones</label>",
                    if self.overrides.contains_key(&key) {
                        "checked"
                    } else {
                        ""
                    }
                );
            }
            for z in &self.zones {
                let active = self
                    .overrides
                    .get(&key)
                    .map_or(z.selected, |set| set.contains(&z.control));
                let _ = write!(
                    html,
                    "<label><input type=checkbox name=zone value=\"{}\" {}> {}</label>",
                    escape(&z.control),
                    if active { "checked" } else { "" },
                    escape(&z.label)
                );
            }
            html.push_str("<button class=primary>Save zones</button></form></details>");
        }
        html.push_str("</details></section>");
    }
    pub fn update_web(
        &mut self,
        key: &str,
        fields: &crate::browser::Fields,
        bells: &[crate::schedule::Bell],
    ) -> io::Result<()> {
        if !self.enabled || !Self::keys(bells).iter().any(|k| k == key) {
            return Err(err("Reload the zone list."));
        }
        let selected: BTreeSet<_> = fields.get("zone").into_iter().flatten().cloned().collect();
        if selected
            .iter()
            .any(|id| !self.zones.iter().any(|z| z.control == *id))
        {
            return Err(err("The controls have changed. Reload the zone list."));
        }
        if key.is_empty() {
            for z in &mut self.zones {
                z.selected = selected.contains(&z.control);
            }
        } else if fields.contains_key("custom") {
            self.overrides.insert(key.into(), selected);
        } else {
            self.overrides.remove(key);
        }
        Ok(())
    }
}

#[cfg(test)]
mod wire_tests {
    use super::*;
    struct Mock(io::Cursor<Vec<u8>>, Vec<u8>);
    impl Read for Mock {
        fn read(&mut self, d: &mut [u8]) -> io::Result<usize> {
            self.0.read(d)
        }
    }
    impl Write for Mock {
        fn write(&mut self, d: &[u8]) -> io::Result<usize> {
            self.1.extend_from_slice(d);
            Ok(d.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    #[test]
    fn notification_and_response() {
        let mut bytes = vec![];
        for v in [
            json!({"method":"PA.ZoneStatus","params":{"Zone":1,"Active":false}}),
            json!({"id":1,"result":{"Platform":"Example"}}),
            json!({"id":2,"error":{"message":"Unknown component"}}),
        ] {
            bytes.extend(serde_json::to_vec(&v).unwrap());
            bytes.push(0);
        }
        let mut c = Core(
            BufReader::new(Mock(io::Cursor::new(bytes), vec![])),
            0,
            vec![],
        );
        assert_eq!(
            c.call("StatusGet", json!(0)).unwrap()["Platform"],
            "Example"
        );
        assert_eq!(c.2[0]["params"]["Zone"], 1);
        let sent = &c.0.get_ref().1;
        assert_eq!(sent.last(), Some(&0));
        let message: Value = serde_json::from_slice(&sent[..sent.len() - 1]).unwrap();
        assert_eq!(message["jsonrpc"], "2.0");
        assert_eq!(message["id"], 1);
        assert!(c
            .call("Component.GetControls", json!({"Name":"Unknown"}))
            .is_err());
    }
    #[test]
    fn scheduled_destinations() {
        let mut page = ScheduledPage {
            message: "bell.wav".into(),
            priority: 4,
            zones: "2,1,2".into(),
            approved: false,
        };
        assert_eq!(page.request().unwrap()["Zones"], json!([1, 2]));
        page.zones = "0".into();
        assert!(page.request().is_err());
    }
}
