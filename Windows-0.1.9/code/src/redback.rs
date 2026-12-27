use crate::schedule::{Bell, Sound};
use eframe::egui::{self, Ui};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    io::{self, Write},
    net::Ipv4Addr,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver},
    time::Duration,
};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    enabled: bool,
    address: String,
    timer: String,
    seconds: u8,
    manual: bool,
    scheduled: BTreeSet<String>,
    #[serde(skip)]
    confirm: bool,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            address: String::new(),
            timer: String::new(),
            seconds: 1,
            manual: false,
            scheduled: BTreeSet::new(),
            confirm: false,
        }
    }
}
fn error(s: &str) -> io::Error {
    io::Error::other(format!("Redback · {s}"))
}
fn local(s: &str) -> io::Result<Ipv4Addr> {
    s.trim()
        .parse::<Ipv4Addr>()
        .ok()
        .filter(|a| a.is_private() || a.is_link_local())
        .ok_or_else(|| error("Enter a private LAN IPv4 address."))
}
impl Config {
    pub fn validate(&self) -> io::Result<()> {
        if self.enabled {
            local(&self.address)?;
            if !(1..=10).contains(&self.seconds) {
                return Err(error("Choose a pulse between 1 and 10 seconds."));
            }
        }
        if !self.timer.trim().is_empty() {
            local(&self.timer)?;
        }
        Ok(())
    }
    fn rpc(&self, method: &str) -> io::Result<Value> {
        let addr = local(&self.address)?;
        let mut cmd = Command::new("curl");
        cmd.args([
            "-q",
            "--noproxy",
            "*",
            "-fsS",
            "--max-time",
            "4",
            "--max-filesize",
            "65536",
        ]);
        let password = std::env::var("BELL_REDBACK_PASSWORD").unwrap_or_default();
        if password.chars().any(char::is_control) {
            return Err(error("Invalid relay password."));
        }
        if !password.is_empty() {
            cmd.args(["--digest", "--config", "-"])
                .stdin(Stdio::piped());
        }
        let mut child = cmd
            .env_remove("BELL_REDBACK_PASSWORD")
            .arg(format!("http://{addr}/rpc/{method}"))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            writeln!(
                stdin,
                "user = \"admin:{}\"",
                password.replace('\\', "\\\\").replace('"', "\\\"")
            )?;
        }
        let out = child.wait_with_output()?;
        if !out.status.success() {
            return Err(error(
                "Relay unavailable. Check its address, network and authentication.",
            ));
        }
        let v: Value =
            serde_json::from_slice(&out.stdout).map_err(|_| error("Unexpected relay response."))?;
        if v.get("error").is_some() || v.get("code").is_some() {
            return Err(error("Relay rejected the request."));
        }
        Ok(v)
    }
    fn status(&self) -> io::Result<bool> {
        let v = self.rpc("Switch.GetStatus?id=0")?;
        if v["errors"].as_array().is_some_and(|e| !e.is_empty()) {
            return Err(error("Relay reports a fault."));
        }
        v["output"]
            .as_bool()
            .ok_or_else(|| error("Could not read relay output 0."))
    }
    fn run(&self, ring: bool) -> io::Result<String> {
        let on = self.status()?;
        if !ring {
            return Ok(format!(
                "Relay online · contact {}",
                if on { "closed" } else { "open" }
            ));
        }
        self.validate()?;
        if !self.enabled || on {
            return Err(error("Disabled or contact already closed. No pulse sent."));
        }
        let result = self.rpc(&format!(
            "Switch.Set?id=0&on=true&toggle_after={}",
            self.seconds
        ))?;
        if result["was_on"] != false {
            return Err(error("Pulse not confirmed. Check the relay."));
        }
        std::thread::sleep(Duration::from_secs(self.seconds as u64) + Duration::from_millis(400));
        if self.status()? {
            return Err(error("Contact still closed. Check relay immediately."));
        }
        Ok("Pulse accepted · contact open again".into())
    }
    fn matches(&self, due: &[(String, Sound)]) -> bool {
        self.enabled && due.iter().any(|(key, _)| self.scheduled.contains(key))
    }
}
#[derive(Default)]
pub struct Controller {
    work: Option<Receiver<io::Result<String>>>,
    message: String,
}
impl Controller {
    fn start(&mut self, c: &Config, ring: bool) {
        if self.work.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let cfg = c.clone();
        self.message = if ring {
            "Sending bell pulse…"
        } else {
            "Checking relay…"
        }
        .into();
        self.work = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(cfg.run(ring));
        });
    }
    pub fn manual(&mut self, c: &Config) {
        if c.enabled && c.manual {
            self.start(c, true)
        }
    }
    pub fn due(&mut self, c: &Config, batch: &[(String, Sound)]) {
        if c.matches(batch) {
            self.start(c, true)
        }
    }
    pub fn poll(&mut self) -> Option<String> {
        let r = match self.work.as_ref()?.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(_) => Err(error("Relay task stopped.")),
        };
        self.work = None;
        let failed = r.is_err();
        self.message = r.unwrap_or_else(|e| e.to_string());
        failed.then(|| self.message.clone())
    }
    pub fn ui(&mut self, ui: &mut Ui, c: &mut Config, bells: &[Bell]) {
        ui.label("For Redback timers with a remote Bell contact, such as the A 4500C. Requires a dedicated Shelly Plus 1 dry-contact relay on a trusted LAN.");
        ui.label("Have the installer verify the Bell input and automatic release. Never use an alarm, evacuation or mains output.");
        ui.horizontal_wrapped(|ui| {
            ui.label("Relay IPv4");
            if ui
                .add(
                    egui::TextEdit::singleline(&mut c.address)
                        .desired_width(175.)
                        .hint_text("192.168.1.20"),
                )
                .changed()
            {
                c.enabled = false;
                c.confirm = false;
                self.message.clear();
            }
            if ui
                .add_enabled(self.work.is_none(), egui::Button::new("Check connection"))
                .clicked()
            {
                self.start(c, false);
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.checkbox(&mut c.enabled, "Enable bell relay").changed() {
                c.confirm = false;
            }
            ui.label("Pulse (seconds)");
            if ui
                .add(egui::DragValue::new(&mut c.seconds).range(1..=10))
                .changed()
            {
                c.confirm = false;
            }
            if ui
                .add_enabled(
                    c.enabled && self.work.is_none(),
                    egui::Button::new("Test bell…"),
                )
                .clicked()
            {
                c.confirm = true;
            }
        });
        if c.confirm {
            ui.horizontal_wrapped(|ui| {
                ui.label("This will sound the physical bell.");
                if ui.button("Ring once").clicked() {
                    self.start(c, true);
                    c.confirm = false;
                }
                if ui.button("Cancel test").clicked() {
                    c.confirm = false;
                }
            });
        }
        if !self.message.is_empty() {
            ui.label(&self.message);
        }
        ui.checkbox(&mut c.manual, "Also trigger from Ring bell now");
        ui.strong("Scheduled bells");
        ui.label("Select events to trigger the relay. Choose No sound in the bell editor for relay-only events. Matching names and times share a setting.");
        egui::ScrollArea::vertical()
            .id_salt("redback-bells")
            .max_height(145.)
            .show(ui, |ui| {
                let mut seen = BTreeSet::new();
                for b in bells {
                    let key = crate::qsys::bell(&b.name, b.minute);
                    if !seen.insert(key.clone()) {
                        continue;
                    }
                    let mut active = c.scheduled.contains(&key);
                    if ui.checkbox(&mut active, &key).changed() {
                        if active {
                            c.scheduled.insert(key);
                        } else {
                            c.scheduled.remove(&key);
                        }
                    }
                }
                c.scheduled.retain(|k| seen.contains(k));
            });
        ui.horizontal_wrapped(|ui| {
            ui.label("Timer web interface");
            ui.add(
                egui::TextEdit::singleline(&mut c.timer)
                    .desired_width(160.)
                    .hint_text("Optional timer IPv4"),
            );
            if let Ok(ip) = local(&c.timer) {
                ui.hyperlink_to("Open timer", format!("http://{ip}/"));
            }
        });
        ui.small(
            "Disable duplicate events on the physical timer. Sound previews never ring the relay.",
        );
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opt_in_and_silent_bells() {
        let mut c = Config::default();
        let due = vec![("Start".into(), Sound::Silent)];
        c.scheduled.insert("Start".into());
        assert!(!c.matches(&due));
        c.enabled = true;
        assert!(c.matches(&due));
        assert!(!c.matches(&[("Other".into(), Sound::BuiltIn(0))]));
        assert!(!c.matches(&[]));
    }
    #[test]
    fn local_and_bounded() {
        let mut c = Config {
            enabled: true,
            address: "192.168.1.4".into(),
            ..Default::default()
        };
        assert!(c.validate().is_ok());
        c.seconds = 0;
        assert!(c.validate().is_err());
        for bad in ["127.0.0.1", "239.0.0.1", "8.8.8.8", "192.168.1.1/path"] {
            assert!(local(bad).is_err());
        }
    }
}
