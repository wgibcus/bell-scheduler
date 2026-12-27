use crate::av_driver::{self as driver, Link, Profile, Request};
use eframe::egui::{self, Color32, Ui};
use serde_json::{json, Value as V};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    io,
    path::PathBuf,
    sync::mpsc::Receiver,
    time::Duration,
};
const TABS: [&str; 10] = [
    "Dashboard",
    "Audio & DSP",
    "Paging",
    "Video",
    "Automation",
    "Inventory",
    "Monitoring",
    "Scheduling",
    "Administration",
    "Diagnostics",
];
const METHODS:&str="Control.Get Control.Set Component.Get Component.Set Component.GetControls Component.GetComponents ChangeGroup.AddControl ChangeGroup.AddComponentControl ChangeGroup.Remove ChangeGroup.Poll ChangeGroup.Destroy ChangeGroup.Invalidate ChangeGroup.Clear ChangeGroup.AutoPoll Mixer.SetCrossPointGain Mixer.SetCrossPointDelay Mixer.SetCrossPointMute Mixer.SetCrossPointSolo Mixer.SetInputGain Mixer.SetInputMute Mixer.SetInputSolo Mixer.SetOutputGain Mixer.SetOutputMute Mixer.SetCueMute Mixer.SetCueGain Mixer.SetInputCueEnable Mixer.SetInputCueAfl LoopPlayer.Start LoopPlayer.Stop LoopPlayer.Cancel Snapshot.Load Snapshot.Save StatusGet NoOp";
#[derive(Default)]
struct Unit {
    p: Profile,
    link: Option<Link>,
    status: V,
    inventory: V,
    controls: BTreeMap<(String, String), V>,
    log: VecDeque<String>,
    latency: V,
    online: bool,
    live: bool,
    pending: Option<Request>,
    zones: BTreeMap<u64, bool>,
    selected: BTreeSet<u64>,
    message: String,
    station: u32,
    voice: bool,
    page: Option<u64>,
    drafts: BTreeMap<String, String>,
    method: String,
    params: String,
    reply: String,
}
#[derive(Default)]
pub struct Manager {
    pub open: bool,
    units: Vec<Unit>,
    idx: usize,
    tab: usize,
    search: String,
    notice: String,
    token: String,
    cloud: Option<Receiver<String>>,
    result: String,
    path: String,
    dark: bool,
    sessions: Vec<(String, usize, [u8; 32], std::time::Instant)>,
    account: String,
    role: usize,
    issued: String,
}
fn folder() -> PathBuf {
    crate::service::schedule_path().with_extension("av")
}
fn save(name: &str, bytes: &[u8]) -> io::Result<()> {
    use io::Write;
    let dir = folder();
    std::fs::create_dir_all(&dir)?;
    let mut f = tempfile::NamedTempFile::new_in(&dir)?;
    f.write_all(bytes)?;
    f.persist(dir.join(name))?;
    Ok(())
}
fn load(name: &str) -> io::Result<Vec<Unit>> {
    let profiles: Vec<Profile> = serde_json::from_slice(&std::fs::read(folder().join(name))?)?;
    if profiles.is_empty() {
        return Err(io::Error::other("No profiles"));
    }
    Ok(profiles
        .into_iter()
        .map(|p| Unit {
            p,
            ..Default::default()
        })
        .collect())
}
fn strval(v: &V) -> String {
    v.as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| v.to_string())
}
fn matches(s: &str, search: &str) -> bool {
    s.to_lowercase().contains(&search.to_lowercase())
}
pub(crate) fn route(
    zones: &BTreeSet<u64>,
    priority: u32,
    station: Option<u32>,
    message: &str,
) -> Option<V> {
    if zones.is_empty() || zones.contains(&0) || priority == 0 {
        return None;
    }
    let mut p =
        json!({"Zones":zones,"Priority":priority,"Start":true,"Description":"Bell Scheduler"});
    match station {
        Some(0) => return None,
        Some(id) => {
            p["Station"] = json!(id);
            p["Mode"] = json!("live");
        }
        None => {
            if message.trim().is_empty() {
                return None;
            }
            p["Mode"] = json!("message");
            p["Message"] = json!(message.trim());
        }
    }
    Some(p)
}
impl Unit {
    fn record(&mut self, s: String) {
        self.log.push_front(format!(
            "{}  {}",
            chrono::Local::now().format("%F %T"),
            s.chars().take(800).collect::<String>()
        ));
        self.log.truncate(300);
    }
    fn reset(&mut self) {
        self.online = false;
        self.live = false;
        self.pending = None;
        self.controls.clear();
        self.inventory = V::Null;
        self.status = V::Null;
        self.zones.clear();
        self.selected.clear();
        self.page = None;
        self.drafts.clear();
        self.latency = V::Null;
    }
    fn update(&mut self) {
        for _ in 0..512 {
            let Some(Ok((kind, v))) = self.link.as_ref().map(|l| l.rx.try_recv()) else {
                break;
            };
            match kind.as_str() {
                "connecting" | "offline" => {
                    self.reset();
                    self.record(format!("{kind} {v}"));
                }
                "status" => {
                    if !self.online {
                        self.record("Connected".into());
                    }
                    self.online = true;
                    if v["State"] != "Active" {
                        self.live = false;
                        self.pending = None;
                    }
                    self.status = v;
                }
                "latency" => self.latency = v,
                "inventory" => self.inventory = v,
                "controls" => {
                    for ctrl in v["Controls"].as_array().into_iter().flatten() {
                        self.controls
                            .insert((strval(&v["Name"]), strval(&ctrl["Name"])), ctrl.clone());
                    }
                }
                "changes" => {
                    for change in v["Changes"].as_array().into_iter().flatten() {
                        let k = (
                            change["Component"].as_str().unwrap_or("").to_owned(),
                            strval(&change["Name"]),
                        );
                        if let Some(ctrl) = self.controls.get_mut(&k) {
                            for field in ["Value", "String", "Position"] {
                                if !change[field].is_null() {
                                    ctrl[field] = change[field].clone();
                                }
                            }
                        }
                    }
                }
                "event" if v["method"] == "PA.ZoneStatus" => {
                    let p = &v["params"];
                    if let Some(n) = p["Zone"].as_u64() {
                        self.zones.insert(n, p["Active"] == true);
                    }
                }
                "event" => {
                    if v["params"]["State"] == "done" && v["params"]["PageID"].as_u64() == self.page
                    {
                        self.page = None;
                    }
                    self.record(v.to_string())
                }
                _ => {
                    if let Some(n) = v["result"]["PageID"].as_u64() {
                        self.page = Some(n)
                    }
                    self.reply = serde_json::to_string_pretty(&v).unwrap_or_default();
                    self.record(format!("{kind} {v}"))
                }
            }
        }
    }
    fn send(&mut self, r: Request) {
        if !self.online || !self.live || (!self.p.legacy && self.status["State"] != "Active") {
            return;
        }
        if let Some(l) = &self.link {
            let msg = format!("{} {}", r.0, r.1);
            if l.tx.try_send(r).is_ok() {
                self.record(format!("Requested {msg}"))
            } else {
                self.record("Queue unavailable".into())
            }
        }
    }
    fn paging(&mut self, ui: &mut Ui) {
        ui.heading("PA Router");
        if self.p.legacy {
            ui.label("Paging requires a QRC connection.");
            return;
        }
        ui.label("Use commissioned PA Router destinations and priority. Core messages must already be in the Messages directory.");
        let mut zones: BTreeMap<u64, String> = self
            .zones
            .keys()
            .map(|n| (*n, format!("Zone {n}")))
            .collect();
        for line in self.p.zones.lines() {
            if let Some((id, label)) = line.split_once('=') {
                if let Ok(n) = id.trim().parse::<u64>() {
                    if n > 0 {
                        zones.insert(n, label.trim().into());
                    }
                }
            }
        }
        if zones.is_empty() {
            ui.label("No zones reported. Map numbered destinations in Administration.");
        }
        ui.horizontal(|ui| {
            if ui.button("All listed").clicked() {
                self.selected = zones.keys().copied().collect();
            }
            if ui.button("Clear").clicked() {
                self.selected.clear();
            }
            ui.label(format!("{} selected", self.selected.len()));
        });
        ui.horizontal_wrapped(|ui| {
            for (id, name) in zones {
                let mut on = self.selected.contains(&id);
                let state = match self.zones.get(&id) {
                    Some(true) => "busy",
                    Some(false) => "idle",
                    None => "unknown",
                };
                if ui
                    .toggle_value(&mut on, format!("{name}  ·  {state}"))
                    .changed()
                {
                    if on {
                        self.selected.insert(id);
                    } else {
                        self.selected.remove(&id);
                    }
                }
            }
        });
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.voice, false, "Recorded message");
            ui.selectable_value(&mut self.voice, true, "Live station");
        });
        if self.voice {
            ui.horizontal(|ui| {
                ui.label("Page station input");
                ui.add(egui::DragValue::new(&mut self.station));
            });
        } else {
            ui.add(egui::TextEdit::singleline(&mut self.message).hint_text("Message file on Core"));
        }
        ui.label(format!(
            "Configured priority {} · 0 disables submission",
            self.p.priority
        ));
        let page = route(
            &self.selected,
            self.p.priority,
            self.voice.then_some(self.station),
            &self.message,
        );
        if ui
            .add_enabled(
                self.live && page.is_some() && self.page.is_none(),
                egui::Button::new("Review page"),
            )
            .clicked()
        {
            self.pending = Some(("PA.PageSubmit".into(), page.unwrap()));
        }
        if let Some(id) = self.page {
            ui.horizontal(|ui| {
                ui.label(format!("Page {id}"));
                for m in ["PA.PageStop", "PA.PageCancel"] {
                    if ui.button(m).clicked() {
                        self.send((m.into(), json!({"PageID":id})));
                    }
                }
            });
        }
        for line in self.log.iter().filter(|s| s.contains("PA.")).take(6) {
            ui.small(line);
        }
    }
    fn controls(&mut self, ui: &mut Ui, tab: usize, search: &str) {
        let mut action = None;

        let mut shown = Vec::new();
        for ((comp, name), c) in &self.controls {
            let id = format!("{comp} / {name}");
            let alias = self.p.aliases.get(&id).cloned().unwrap_or_default();
            let full = format!("{alias} {id} {}", c["Type"]);
            if !matches(&full, search) {
                continue;
            }
            let video = ["camera", "hdmi", "video", "usb", "ptz", "display"]
                .iter()
                .any(|s| matches(&full, s));
            if (tab == 0 && alias.is_empty()) || (tab == 3 && !video) || (tab == 1 && video) {
                continue;
            }
            shown.push((comp, name, c, id, alias));
        }
        if shown.is_empty() {
            ui.label(if tab==0{"Assign friendly names in Inventory to pin controls here."}else{"No matching exposed controls. Check the design and Named Controls in Administration."});
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt("av-controls")
            .max_height(420.)
            .show_rows(ui, 56., shown.len(), |ui, range| {
                for (comp, name, c, id, alias) in &shown[range] {
                    ui.push_id(id, |ui| {
                        ui.horizontal(|ui| {
                            ui.allocate_ui(egui::vec2(235., 52.), |ui| {
                                ui.vertical(|ui| {
                                    ui.strong(if alias.is_empty() { id } else { alias });
                                    ui.small(format!(
                                        "{} · {}",
                                        c["Type"].as_str().unwrap_or("Named"),
                                        c["Direction"].as_str().unwrap_or("unknown")
                                    ));
                                });
                            });
                            if tab == 5 {
                                ui.add(
                                    egui::TextEdit::singleline(
                                        self.p.aliases.entry(id.clone()).or_default(),
                                    )
                                    .hint_text("Dashboard name")
                                    .desired_width(140.),
                                );
                            }
                            let display = c["String"]
                                .as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| strval(&c["Value"]));
                            ui.label(display.chars().take(25).collect::<String>())
                                .on_hover_text(&display);
                            let writable = matches!(
                                c["Direction"].as_str(),
                                Some("Read/Write" | "Write" | "Write Only" | "Manual")
                            );
                            if !writable || tab == 5 {
                                if let Some(x) = c["Position"].as_f64() {
                                    ui.add(egui::ProgressBar::new(x as f32).desired_width(100.));
                                }
                                return;
                            }
                            ui.add_enabled_ui(self.live, |ui| {
                                let draft = self
                                    .drafts
                                    .entry(id.clone())
                                    .or_insert_with(|| strval(&c["Value"]));
                                if c["Type"] == "Boolean" || c["Value"].is_boolean() {
                                    if ui.button("Toggle").clicked() {
                                        action = Some(driver::set(
                                            comp,
                                            name,
                                            json!(
                                                !(c["Value"] == true
                                                    || c["Value"].as_f64() == Some(1.))
                                            ),
                                        ));
                                    }
                                } else {
                                    if let (Some(min), Some(max)) =
                                        (c["ValueMin"].as_f64(), c["ValueMax"].as_f64())
                                    {
                                        let mut x = draft.parse().unwrap_or(min);
                                        if ui.add(egui::Slider::new(&mut x, min..=max)).changed() {
                                            *draft = x.to_string();
                                        }
                                    } else {
                                        ui.add(
                                            egui::TextEdit::singleline(draft).desired_width(95.),
                                        );
                                    }
                                    if ui.button("Set").clicked() {
                                        let v = if c["Type"] == "String" {
                                            json!(draft)
                                        } else {
                                            serde_json::from_str(draft)
                                                .unwrap_or_else(|_| json!(draft))
                                        };
                                        action = Some(driver::set(comp, name, v));
                                    }
                                    if self.p.legacy && ui.button("Trigger").clicked() {
                                        action = Some(("trigger".into(), json!({"Name":name})));
                                    }
                                }
                            });
                        });
                    });
                }
            });

        if action.is_some() {
            self.pending = action;
        }
    }
}
impl Manager {
    fn save(&mut self, name: &str) {
        let data = serde_json::to_vec_pretty(&self.units.iter().map(|u| &u.p).collect::<Vec<_>>())
            .unwrap();
        self.notice = save(name, &data)
            .map(|_| format!("Saved {}", folder().join(name).display()))
            .unwrap_or_else(|e| e.to_string());
    }
    pub fn ui(&mut self, ui: &mut Ui, existing: &crate::qsys::Config) {
        if self.units.is_empty() {
            self.units = load("cores.json").unwrap_or_else(|_| {
                vec![Unit {
                    p: Profile {
                        site: "School".into(),
                        address: existing.address.clone(),
                        user: existing.user.clone(),
                        interval: 3,
                        ..Default::default()
                    },
                    ..Default::default()
                }]
            });
            self.tab = 8;
        }
        for u in &mut self.units {
            u.update();
        }
        ui.ctx().request_repaint_after(Duration::from_millis(250));
        let mut close = false;
        ui.scope(|ui|{
 if self.dark{ui.visuals_mut().clone_from(&egui::Visuals::dark());}
 egui::Frame::new().inner_margin(14).corner_radius(10).fill(if self.dark{Color32::from_rgb(21,37,45)}else{Color32::WHITE}).show(ui,|ui|{
 ui.set_width(ui.available_width());
 ui.horizontal_wrapped(|ui|{
 if ui.button("Back to bells").clicked(){close=true}
 ui.heading("Q-SYS");
 for (i,u) in self.units.iter().enumerate(){
 let name=if u.p.site.is_empty(){"New Core"}else{&u.p.site};
 if ui.selectable_label(self.idx==i,format!("{}  {name}",if u.online{"●"}else{"○"})).clicked(){self.idx=i;self.search.clear();}
 }
 if ui.button("+ Core").clicked(){self.idx=self.units.len();self.units.push(Unit::default());self.tab=8;}
 ui.checkbox(&mut self.dark,"Dark");
 if ui.button("Save profiles").clicked(){self.save("cores.json");}
 });
 ui.horizontal_wrapped(|ui|{
 for (i,title) in TABS.iter().enumerate(){if ui.selectable_label(self.tab==i,*title).clicked(){self.tab=i;self.search.clear();}}
 });
 ui.separator();
 if self.tab==8{
 ui.collapsing("HTTPS API access",|ui|{
 ui.label("One-hour sessions on the desktop browser service. All changes need local confirmation.");
 ui.horizontal_wrapped(|ui|{
 ui.add(egui::TextEdit::singleline(&mut self.account).hint_text("Account name").desired_width(115.));
 for(i,n) in ["Monitor","Operator","Administrator"].iter().enumerate(){ui.selectable_value(&mut self.role,i,*n);}
 if ui.add_enabled(!self.account.trim().is_empty(),egui::Button::new("Issue token")).clicked(){self.issue();}
 if ui.button("Revoke all").clicked(){self.sessions.clear();self.issued.clear();}
 });
 if !self.issued.is_empty(){ui.horizontal(|ui|{ui.label("Copy now");ui.text_edit_singleline(&mut self.issued);if ui.button("Hide").clicked(){self.issued.clear();}});}
 let mut revoke=None;
 for (i,(name,role,_,_)) in self.sessions.iter().enumerate(){ui.horizontal(|ui|{ui.label(format!("{} · {}",name,["Monitor","Operator","Administrator"][*role]));if ui.button("Revoke").clicked(){revoke=Some(i);}});}
 if let Some(i)=revoke{self.sessions.remove(i);}
 });

 ui.horizontal_wrapped(|ui|{
 if ui.button("Export profiles").clicked(){self.save("exchange.json");}
 if ui.button("Load exchange.json").clicked(){match load("exchange.json"){Ok(u)=>{self.units=u;self.idx=0;self.notice="Imported. Save profiles to keep changes.".into()},Err(e)=>self.notice=e.to_string()}}
 if ui.add_enabled(self.units.len()>1&&self.units[self.idx].link.is_none(),egui::Button::new("Remove disconnected Core")).clicked(){self.units.remove(self.idx);self.idx=0;}
 });
 }
 if !self.notice.is_empty(){ui.small(&self.notice);}
 let u=&mut self.units[self.idx];
 ui.horizontal_wrapped(|ui|{
 ui.strong(&u.p.site);
 if u.link.is_some(){
 if ui.button("Disconnect").clicked(){u.link=None;u.reset();}
 }else if ui.button("Connect & discover").clicked(){u.reset();u.link=Some(driver::start(u.p.clone()));}
 ui.colored_label(if u.online{Color32::from_rgb(20,157,120)}else{Color32::from_rgb(200,115,40)},if u.online{"Connected"}else if u.link.is_some(){"Connecting / retrying"}else{"Offline"});
 ui.label(format!("{} controls",u.controls.len()));
 if !u.latency.is_null(){ui.label(format!("{} ms",u.latency));}
 ui.add_enabled(u.online&&(u.status["State"]=="Active"),egui::Checkbox::new(&mut u.live,"Allow live commands"));
 if !u.live{u.pending=None;ui.label("Read only");}
 });
 if let Some(s)=u.log.front(){ui.small(s);}
 if let Some((m,p))=&u.pending{
 ui.group(|ui|{ui.strong("Review live command");ui.label(format!("{m}  {p}"));});
 ui.horizontal(|ui|{
 if ui.button("Confirm and send").clicked(){if let Some(req)=u.pending.take(){u.send(req);}}
 if ui.button("Discard").clicked(){u.pending=None;}
 });}
 if matches!(self.tab,0|1|3|5|6){ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search components, controls and labels"));}
 match self.tab{
 0|1|3|5=>{
 if self.tab==0{ui.heading(u.status["DesignName"].as_str().unwrap_or("Control dashboard"));ui.label(format!("{}   {}   {}",u.status["Platform"].as_str().unwrap_or(""),u.status["State"].as_str().unwrap_or(""),u.status["Status"]["String"].as_str().unwrap_or("")));}
 if self.tab==5{ui.collapsing("Component properties",|ui|{for c in u.inventory.as_array().into_iter().flatten(){if matches(&c.to_string(),&self.search){ui.label(c.to_string());}}});}
 if self.tab==1&&!u.p.legacy{ui.collapsing("Matrix mixer",|ui|{
 let mut args=json!({});
 for key in ["Name","Inputs","Outputs"]{
 let s=u.drafts.entry(format!("matrix:{key}")).or_default();ui.horizontal(|ui|{ui.label(key);ui.text_edit_singleline(s);});args[key]=json!(s);}
 let gain=u.drafts.entry("matrix:gain".into()).or_default();
 ui.horizontal(|ui|{ui.label("Gain (dB)");ui.text_edit_singleline(gain);});
 ui.horizontal(|ui|{for (title,m,val) in [("Mute","Mute",json!(true)),("Unmute","Mute",json!(false)),("Set gain","Gain",json!(gain.parse::<f64>().ok()))]{
 if ui.add_enabled(u.live&&!val.is_null()&&["Name","Inputs","Outputs"].iter().all(|k|args[*k]!=""),egui::Button::new(title)).clicked(){args["Value"]=val;u.pending=Some((format!("Mixer.SetCrossPoint{m}"),args.clone()));}
 }});
 });}
 u.controls(ui,self.tab,&self.search);
 }
 2=>u.paging(ui),
 4=>{
 if u.p.legacy{ui.label("ECP uses manual Named Controls in Audio & DSP.");}else{
 ui.heading("QRC command editor");
 ui.label("For administrators. Use parameters supported by the running design and firmware. Changes require confirmation.");
 ui.hyperlink_to("Official command reference","https://help.qsys.com/Content/External_Control_APIs/QRC/QRC_Commands.htm");
 egui::ComboBox::from_id_salt("methods").selected_text(if u.method.is_empty(){"Select method"}else{&u.method}).show_ui(ui,|ui|{for m in METHODS.split_whitespace(){ui.selectable_value(&mut u.method,m.into(),m);}});
 ui.add(egui::TextEdit::multiline(&mut u.params).desired_rows(4).hint_text("JSON parameters"));
 if ui.add_enabled(u.live&&!u.method.is_empty(),egui::Button::new("Review request")).clicked(){match serde_json::from_str(&u.params){Ok(v)=>u.pending=Some((u.method.clone(),v)),Err(e)=>u.reply=e.to_string()}}
 ui.monospace(&u.reply);
 }}
 6=>{
 ui.heading("Local Core");
 ui.monospace(u.status.to_string());
 ui.collapsing("Reflect · cloud monitoring",|ui|{
 ui.label("Read-only API. Enter a token and a supported resource under public/v0.");
 ui.add(egui::TextEdit::singleline(&mut self.token).password(true).hint_text("Reflect bearer token"));
 ui.horizontal(|ui|{
 if ui.button("Core inventory").clicked(){self.path="cores".into();}
 if ui.button("Audit events").clicked(){self.path="users/audit-events".into();}
 ui.text_edit_singleline(&mut self.path);
 if ui.button("Fetch").clicked(){self.cloud=Some(driver::reflect(self.token.clone(),&self.path));self.result="Loading…".into();}
 });
 if let Some(Ok(s))=self.cloud.as_ref().map(|r|r.try_recv()){self.result=s;self.cloud=None;}
 ui.monospace(&self.result);
 });
 for ((comp,name),v) in &u.controls{let s=format!("{comp} / {name}   {}",strval(&v["String"]));if matches(&s,&self.search){ui.label(s);}}
 }
 7=>{ui.heading("School scheduling");ui.label("The bell timetable, term exceptions, playlist and drills use the scheduler. Assign bell destinations under Remote audio → Q-SYS. Select a scheduled bell there to replace its sound with a Core message and specify PA zone numbers. Scheduled pages use the scheduler Core, independent of the management connection.");if ui.button("Open scheduler").clicked(){close=true;}}
 8=>{
 ui.heading("Core connection");
 ui.label("Use a trusted local network. Disconnect before editing. Credentials remain in this session only.");
 ui.add_enabled_ui(u.link.is_none(),|ui|{
 ui.horizontal_wrapped(|ui|{ui.selectable_value(&mut u.p.legacy,false,"QRC · 1710");ui.selectable_value(&mut u.p.legacy,true,"ECP · 1702");ui.label("Poll seconds");u.p.interval=u.p.interval.clamp(1,20);ui.add(egui::DragValue::new(&mut u.p.interval).range(1..=20));});
 egui::Grid::new("profile").show(ui,|ui|{
 for (label,s) in [("Site / building",&mut u.p.site),("Core IP or IP:port",&mut u.p.address),("Username",&mut u.p.user),("Password / PIN",&mut u.p.secret)]{ui.label(label);ui.add(egui::TextEdit::singleline(s).password(label.starts_with("Password")));ui.end_row();}
 ui.label("PA priority · 0 disables paging");ui.add(egui::DragValue::new(&mut u.p.priority));ui.end_row();
 });
 ui.columns(2,|cols|{
 cols[0].label("Named Controls · one ID per line");
 cols[0].add(egui::TextEdit::multiline(&mut u.p.named).desired_rows(4).hint_text("Gym_Mute"));
 cols[1].label("PA destinations · number = name");
 cols[1].add(egui::TextEdit::multiline(&mut u.p.zones).desired_rows(4).hint_text("1 = Gym"));
 });
 });
 ui.label("Designer must expose named components and controls. ECP requires manual IDs. Only map approved controls. PA priority must match the commissioned design.");
 ui.small(format!("Profile and report folder  {}",folder().display()));
 }
 _=>{
 ui.heading("Session diagnostics");
 ui.label("Connect in read-only mode to check authentication, discovery and status. Unsupported methods appear in the log.");
 if ui.button("Export report").clicked(){self.notice=save("diagnostics.json",&serde_json::to_vec_pretty(&json!({"core":u.p.site,"status":u.status,"latency_ms":u.latency,"components":u.inventory,"controls":u.controls.len(),"events":u.log})).unwrap()).map(|_|"Report exported".into()).unwrap_or_else(|e|e.to_string());}
 for s in &u.log{ui.label(s);}
 }
 }
 });
 });
        if close {
            self.issued.clear();
            self.open = false;
            for u in &mut self.units {
                u.live = false;
                u.pending = None;
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn page_rules() {
        let z = BTreeSet::from([1, 4]);
        assert!(route(&z, 0, None, "a.wav").is_none());
        assert!(route(&BTreeSet::new(), 2, Some(1), "").is_none());
        assert_eq!(route(&z, 3, None, "a.wav").unwrap()["Zones"], json!([1, 4]));
    }
    #[test]
    fn private_profile() {
        let p = Profile {
            secret: "secret-value".into(),
            ..Default::default()
        };
        assert!(!serde_json::to_string(&p).unwrap().contains("secret-value"));
    }
}

impl Manager {
    pub fn tick(&mut self) {
        self.sessions
            .retain(|s| s.3.elapsed() < Duration::from_secs(3600));
        for u in &mut self.units {
            u.update();
        }
    }
    fn issue(&mut self) {
        use rand::RngCore;
        let mut b = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut b);
        self.issued = b.iter().map(|n| format!("{n:02x}")).collect();
        let hash = ring::digest::digest(&ring::digest::SHA256, self.issued.as_bytes());
        self.sessions.push((
            self.account.trim().into(),
            self.role,
            hash.as_ref().try_into().unwrap(),
            std::time::Instant::now(),
        ));
    }
    pub fn api(
        &mut self,
        key: &str,
        body: &[u8],
        schedule: &crate::schedule::Schedule,
    ) -> io::Result<String> {
        use subtle::ConstantTimeEq;
        let deny = || io::Error::other("Access denied");
        let hash = ring::digest::digest(&ring::digest::SHA256, key.as_bytes());
        let (user, role, _, _) = self
            .sessions
            .iter()
            .find(|s| {
                s.3.elapsed() < Duration::from_secs(3600)
                    && bool::from(s.2.as_slice().ct_eq(hash.as_ref()))
            })
            .ok_or_else(deny)?;
        let r: V = serde_json::from_slice(body)?;
        let action = r["action"].as_str().ok_or_else(deny)?;
        if action == "devices" {
            return Ok(json!(self
                .units
                .iter()
                .enumerate()
                .map(|(id, u)| json!({"id":id,"site":u.p.site,"online":u.online}))
                .collect::<Vec<_>>())
            .to_string());
        }
        if action == "schedule" {
            return Ok(json!(schedule
                .bells
                .iter()
                .map(|b| json!({"name":b.name,"minute":b.minute,"days":b.days,"enabled":b.enabled}))
                .collect::<Vec<_>>())
            .to_string());
        }
        let u = self
            .units
            .get_mut(r["device"].as_u64().ok_or_else(deny)? as usize)
            .ok_or_else(deny)?;
        let result = match action {
            "status" => {
                json!({"online":u.online,"status":u.status,"zones":u.zones,"latency":u.latency})
            }
            "controls" => json!(u
                .controls
                .iter()
                .map(|((c, n), v)| json!({"component":c,"name":n,"control":v}))
                .collect::<Vec<_>>()),
            "inventory" => u.inventory.clone(),
            "events" if *role == 2 => json!(u.log),
            _ => {
                if *role == 0 || !u.online || !u.live || u.pending.is_some() {
                    return Err(deny());
                }
                let request = match action {
                    "set" | "set_volume" | "route" => {
                        let c = r["component"].as_str().unwrap_or("");
                        let n = r["name"].as_str().ok_or_else(deny)?;
                        let ctrl = u.controls.get(&(c.into(), n.into())).ok_or_else(deny)?;
                        if !matches!(
                            ctrl["Direction"].as_str(),
                            Some("Read/Write" | "Write" | "Write Only" | "Manual")
                        ) || (*role < 2
                            && !u
                                .p
                                .aliases
                                .get(&format!("{c} / {n}"))
                                .is_some_and(|s| !s.is_empty()))
                        {
                            return Err(deny());
                        }
                        let v = &r["value"];
                        if let Some(x) = v.as_f64() {
                            if ctrl["ValueMin"].as_f64().is_some_and(|m| x < m)
                                || ctrl["ValueMax"].as_f64().is_some_and(|m| x > m)
                            {
                                return Err(deny());
                            }
                        } else if !v.is_boolean() && !v.is_string() {
                            return Err(deny());
                        }
                        driver::set(c, n, v.clone())
                    }
                    "page" if *role == 2 && !u.p.legacy && u.page.is_none() => {
                        let zones: BTreeSet<u64> = serde_json::from_value(r["zones"].clone())?;
                        if !zones.iter().all(|n| u.zones.contains_key(n)) {
                            return Err(deny());
                        }
                        (
                            "PA.PageSubmit".into(),
                            route(
                                &zones,
                                u.p.priority,
                                None,
                                r["message"].as_str().ok_or_else(deny)?,
                            )
                            .ok_or_else(deny)?,
                        )
                    }
                    _ => return Err(deny()),
                };
                u.record(format!("Review requested by {user} · {action}"));
                u.pending = Some(request);
                json!({"state":"awaiting desktop confirmation"})
            }
        };
        Ok(result.to_string())
    }
}
#[test]
fn api_scope() {
    let mut m = Manager::default();
    m.units.push(Unit {
        online: true,
        live: true,
        ..Default::default()
    });
    m.issue();
    let key = m.issued.clone();
    let s = crate::schedule::Schedule::initial();
    assert!(m.api(&key, br#"{"action":"devices"}"#, &s).is_ok());
    assert!(m.api(&key, br#"{"action":"set","device":0}"#, &s).is_err());
    m.sessions.clear();
    assert!(m.api(&key, br#"{"action":"devices"}"#, &s).is_err());
}
