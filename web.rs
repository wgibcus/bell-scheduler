#[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
use crate::music::{self, Source};
#[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
use crate::storage;
use crate::{schedule, web_password, Bell, Desk, Slot, Sound, DAYS, SOUNDS};
#[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
use std::path::PathBuf;
#[cfg(not(feature = "egui-desktop"))]
use std::path::Path;
use std::{
    cell::Cell,
    fmt::Write as _,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use web_password::Verifier;

type Fields = Vec<(
    std::borrow::Cow<'static, str>,
    std::borrow::Cow<'static, str>,
)>;
type Reply = Result<String, (&'static str, &'static str)>;
enum Edit {
    Settings(Fields),
    #[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
    Upload(Upload),
    #[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
    BellForm(BellForm),
}

type Request = (Option<Edit>, mpsc::SyncSender<Reply>);

#[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
struct Upload {
    revision: u64,
    name: String,
    body: Vec<u8>,
    audio: std::ops::Range<usize>,
}

#[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
struct BellForm {
    fields: Fields,
    body: Vec<u8>,
    audio: Option<(String, std::ops::Range<usize>)>,
}

#[derive(Default)]
pub struct Browser {
    server: Option<Server>,
    #[cfg(feature = "egui-desktop")]
    open: bool,
    #[cfg(feature = "egui-desktop")]
    password: String,
    #[cfg(feature = "egui-desktop")]
    repeat: String,
    #[cfg(feature = "egui-desktop")]
    error: Option<String>,
    revision: u64,
}

struct Server {
    address: String,
    #[cfg(not(feature = "egui-desktop"))]
    port: u16,
    password_required: bool,
    requests: Receiver<Request>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Browser {
    pub fn changed(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

impl Desk {
    #[cfg(feature = "egui-desktop")]
    pub fn browser_button(&mut self, ui: &mut eframe::egui::Ui) {
        if ui.button("Browser settings").clicked() && self.capture.is_none() {
            self.browser.open = true;
        }
    }

    #[cfg(feature = "egui-desktop")]
    pub fn browser_dialog(&mut self, ctx: &eframe::egui::Context) {
        if !self.browser.open {
            return;
        }
        let path = self.data.with_file_name("browser.password");
        let mut open = true;
        eframe::egui::Window::new("Browser settings")
            .open(&mut open)
            .resizable(false)
            .show(ctx, |ui| {
                ui.label("Edit this schedule in a browser on this computer.");
                if let Some(server) = &self.browser.server {
                    let address = server.address.clone();
                    ui.label(&address);
                    ui.horizontal(|ui| {
                        if ui.button("Open browser").clicked() {
                            self.browser.error =
                                webbrowser::open(&address).err().map(|e| e.to_string());
                        }
                        if ui.button("Turn off browser access").clicked() {
                            self.browser.server = None;
                            self.browser.error = None;
                        }
                    });
                } else {
                    if path.exists() && ui.button("Open browser settings").clicked() {
                        self.open_browser(Verifier::load(&path));
                    }
                    ui.separator();
                    ui.label("Set or replace the browser password");
                    ui.add(
                        eframe::egui::TextEdit::singleline(&mut self.browser.password)
                            .password(true)
                            .hint_text("At least 12 characters"),
                    );
                    ui.add(
                        eframe::egui::TextEdit::singleline(&mut self.browser.repeat)
                            .password(true)
                            .hint_text("Repeat password"),
                    );
                    if ui.button("Save password and open browser").clicked() {
                        if self.browser.password != self.browser.repeat {
                            self.browser.error = Some("The passwords do not match.".into());
                        } else {
                            let result = Verifier::set(&path, &self.browser.password);
                            self.browser.password.clear();
                            self.browser.repeat.clear();
                            self.open_browser(result);
                        }
                    }
                }
                if let Some(error) = &self.browser.error {
                    ui.label(error);
                }
            });
        self.browser.open = open;
        if !open {
            self.browser.password.clear();
            self.browser.repeat.clear();
            self.browser.error = None;
        }
    }

    #[cfg(feature = "egui-desktop")]
    fn open_browser(&mut self, verifier: io::Result<Verifier>) {
        self.browser.error = match verifier.and_then(Server::start) {
            Ok(server) => {
                let result = webbrowser::open(&server.address);
                self.browser.server = Some(server);
                result.err().map(|e| e.to_string())
            }
            Err(e) => Some(e.to_string()),
        };
    }

    pub fn poll_browser(&mut self) {
        while let Some((edit, reply)) = self
            .browser
            .server
            .as_ref()
            .and_then(|server| server.requests.try_recv().ok())
        {
            let result = match edit {
                Some(Edit::Settings(fields)) => {
                    self.apply_browser_edit(&fields, None).map(|()| String::new())
                }
                #[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
                Some(Edit::Upload(upload)) => self.apply_upload(upload).map(|()| String::new()),
                #[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
                Some(Edit::BellForm(form)) => self.apply_bell_form(form).map(|()| String::new()),
                None => Ok(self.browser_settings()),
            };
            let _ = reply.send(result);
        }
    }

    fn check_edit(&self, revision: Option<u64>) -> Result<(), (&'static str, &'static str)> {
        #[cfg(feature = "egui-desktop")]
        let is_editing = self.editor.is_some() || self.delete.is_some();
        #[cfg(not(feature = "egui-desktop"))]
        let is_editing = self.is_editing();
        if is_editing {
            return Err((
                "409 Conflict",
                "Close the bell editor on the desktop and try again.",
            ));
        }
        if revision != Some(self.browser.revision) {
            return Err((
                "409 Conflict",
                "Settings changed. Reopen settings and try again.",
            ));
        }
        Ok(())
    }

    fn apply_browser_edit(
        &mut self,
        fields: &Fields,
        audio: Option<PathBuf>,
    ) -> Result<(), (&'static str, &'static str)> {
        self.check_edit(field(fields, "revision").parse().ok())?;
        let invalid = ("400 Bad Request", "Check the name, time, days and sound.");
        let action = field(fields, "action");
        #[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
        if matches!(
            action,
            "track-up" | "track-down" | "track-remove" | "playlist-order"
        ) {
            return self.apply_playlist_edit(fields, action);
        }
        let mut bells = self.bells.clone();
        let mut armed = self.armed;
        let mut short_day = self.settings.short_day_date;
        if action == "schedule" {
            armed = field(fields, "armed") == "on";
            short_day = if field(fields, "short_day") == "on" {
                Some(schedule::local_clock().date)
            } else {
                None
            };
        } else {
            let index = if action == "add" {
                None
            } else {
                Some(
                    field(fields, "index")
                        .parse::<usize>()
                        .ok()
                        .filter(|&i| i < bells.len())
                        .ok_or(invalid)?,
                )
            };
            if action == "delete" {
                bells.remove(index.ok_or(invalid)?);
            } else if action == "edit" || action == "add" {
                let existing = index.map(|i| &bells[i]);
                let name = field(fields, "name").trim();
                let minute = schedule::parse_time(field(fields, "time"))
                    .ok_or(("400 Bad Request", schedule::TIME_ERROR))?;
                let days = (0..DAYS.len())
                    .filter(|i| field(fields, &format!("day{i}")) == "on")
                    .fold(0u8, |mask, i| mask | (1 << i));
                if name.is_empty() || days == 0 {
                    return Err(invalid);
                }
                let sound = match (audio, field(fields, "sound")) {
                    (Some(path), _) => Sound::File(path),
                    (None, "none") => Sound::Silent,
                    (None, "file") => existing
                        .map(|bell| &bell.sound)
                        .filter(|s| matches!(s, Sound::File(_)))
                        .cloned()
                        .ok_or(invalid)?,
                    (None, value) => Sound::BuiltIn(
                        value
                            .parse::<usize>()
                            .ok()
                            .filter(|&i| i < SOUNDS.len())
                            .ok_or(invalid)?,
                    ),
                };
                let before = existing.map_or_else(Slot::default, |bell| bell.before.clone());
                #[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
                let before = music_slot(fields, before)?;
                let bell = Bell {
                    name: name.into(),
                    minute,
                    days,
                    sound,
                    enabled: field(fields, "enabled") == "on",
                    before,
                };
                if let Some(i) = index {
                    bells[i] = bell;
                } else {
                    bells.push(bell);
                }
                bells.sort_by_key(|bell| bell.minute);
            } else {
                return Err(invalid);
            }
        }

        let previous_short_day = self.settings.short_day_date;
        self.settings.short_day_date = short_day;
        if schedule::save(&self.data, armed, &bells, &self.settings).is_err() {
            self.settings.short_day_date = previous_short_day;
            return Err((
                "500 Internal Server Error",
                "The app could not save the schedule.",
            ));
        }
        self.bells = bells;
        #[cfg(target_os = "macos")]
        if self.armed && !armed {
            self.playback.pause();
        }
        self.armed = armed;
        self.browser.changed();
        #[cfg(feature = "egui-desktop")]
        {
            self.notice = Some(("Schedule saved from the browser.".into(), false));
        }
        #[cfg(not(feature = "egui-desktop"))]
        self.refresh_from_browser();
        Ok(())
    }

    #[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
    fn apply_playlist_edit(
        &mut self,
        fields: &Fields,
        action: &str,
    ) -> Result<(), (&'static str, &'static str)> {
        let mut settings = self.settings.clone();
        let playlist = &mut settings.playlist;
        if action == "playlist-order" {
            let shuffle = field(fields, "shuffle") == "on";
            if shuffle {
                settings.position = None;
            }
            settings.playlist_shuffle = shuffle;
        } else {
            let index = field(fields, "index")
                .parse::<usize>()
                .ok()
                .filter(|&i| i < playlist.len())
                .ok_or(("400 Bad Request", "Choose a track from the playlist."))?;
            match action {
                "track-up" if index > 0 => playlist.swap(index, index - 1),
                "track-down" if index + 1 < playlist.len() => playlist.swap(index, index + 1),
                "track-remove" => {
                    playlist.remove(index);
                }
                _ => {
                    return Err((
                        "400 Bad Request",
                        "The track cannot move in that direction.",
                    ))
                }
            }
        }

        self.save_playlist(settings)
    }

    #[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
    fn apply_bell_form(&mut self, form: BellForm) -> Result<(), (&'static str, &'static str)> {
        if !matches!(field(&form.fields, "action"), "add" | "edit") {
            return self.apply_browser_edit(&form.fields, None);
        }
        let Some((name, audio)) = form.audio else {
            return self.apply_browser_edit(&form.fields, None);
        };
        self.check_edit(field(&form.fields, "revision").parse().ok())?;
        let folder = storage::bells_folder(&self.data);
        let path = store_upload(&folder, name.as_ref(), &form.body[audio], "Bell Scheduler could not store the bell sound.")?;
        self.apply_browser_edit(&form.fields, Some(path))
    }

    #[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
    fn apply_upload(&mut self, upload: Upload) -> Result<(), (&'static str, &'static str)> {
        self.check_edit(Some(upload.revision))?;
        let mut settings = self.settings.clone();
        let audio = &upload.body[upload.audio];
        if settings.playlist.iter().any(|path| storage::same_audio(path, &mut io::Cursor::new(audio))) {
            return Err(("400 Bad Request", "This track is already in the playlist."));
        }
        let folder = storage::music_folder(&self.data);
        let path = store_upload(&folder, upload.name.as_ref(), audio, "Bell Scheduler could not store the audio file.")?;
        settings.playlist.push(path);
        self.save_playlist(settings)
    }

    #[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
    fn save_playlist(
        &mut self,
        settings: music::Settings,
    ) -> Result<(), (&'static str, &'static str)> {
        if schedule::save(&self.data, self.armed, &self.bells, &settings).is_err() {
            return Err((
                "500 Internal Server Error",
                "The app could not save the playlist.",
            ));
        }
        self.settings = settings;
        self.browser.changed();
        #[cfg(feature = "egui-desktop")]
        {
            self.notice = Some(("Music playlist saved from the browser.".into(), false));
        }
        #[cfg(not(feature = "egui-desktop"))]
        self.refresh_playlist_from_browser();
        Ok(())
    }

    fn browser_settings(&self) -> String {
        let revision = self.browser.revision;
        let active = checked(self.armed);
        let short_day = checked(self.settings.short_day_date == Some(schedule::local_clock().date));
        let sign_out = if self
            .browser
            .server
            .as_ref()
            .is_some_and(|server| server.password_required)
        {
            r#"<form method="post" action="/logout"><button class="secondary">Sign out</button></form>"#
        } else {
            ""
        };
        let mut content = format!(
            r#"<header><h1>Bell schedule</h1>{sign_out}</header>"#,
        );
        browser_help(&mut content);
        let _ = write!(
            content,
            r#"<section><h2>Schedule controls</h2><form method="post" action="/settings">
            <input type="hidden" name="revision" value="{revision}">
            <div class="checks"><label><input type="checkbox" name="armed"{active}> Ring scheduled bells</label>
            <label><input type="checkbox" name="short_day"{short_day}> Use Short Day today</label></div>
            <button name="action" value="schedule">Save settings</button></form></section><h2>Scheduled bells</h2>"#,
        );
        if self.bells.is_empty() {
            content.push_str("<p>No bells scheduled.</p>");
        }
        for (index, bell) in self.bells.iter().enumerate() {
            bell_form(&mut content, revision, Some(index), bell);
        }
        let new = Bell {
            name: String::new(),
            minute: 540,
            days: 31,
            sound: Sound::BuiltIn(0),
            enabled: true,
            before: Slot::default(),
        };
        bell_form(&mut content, revision, None, &new);
        #[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
        playlist_form(&mut content, revision, &self.settings);
        page("Bell schedule", &content)
    }
}

fn browser_help(out: &mut String) {
    out.push_str(
        r#"<details class="user-guide"><summary>Help with the bell schedule</summary>
        <div>
        <h2>Add or edit a bell</h2>
        <p>Expand <strong>Add a bell</strong> or select an existing bell to open its form. Enter a name,
        set the time on the computer running Bell Scheduler, select the days, and choose a sound.
        Select <strong>Add bell</strong> or <strong>Save bell</strong>.</p>
        <p>Clear <strong>Enabled</strong> and save to skip a bell while keeping it in the schedule.
        Select <strong>Delete bell</strong> to remove it.</p>
        <h2>Pause bells or use the Short Day schedule</h2>
        <p>Under <strong>Schedule controls</strong>, clear <strong>Ring scheduled bells</strong>
        and select <strong>Save settings</strong> to pause. Check it and save again to resume.</p>
        <p>To set up a shortened day, assign bells to <strong>Short Day</strong> in their forms.
        Check <strong>Use Short Day today</strong> and save settings to use those bells in place
        of today's regular bells until midnight.</p>"#,
    );
    #[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
    out.push_str(
        r#"<h2>Custom sounds and music</h2>
        <p>In a bell form, use <strong>Or choose an audio file</strong> to upload a custom bell sound.
        Under <strong>Music playlist</strong>, choose a file and select <strong>Add track</strong>.
        Use the track buttons to reorder or remove tracks. Set <strong>Shuffle playlist</strong>
        and save the playback order to play tracks in a shuffled order.</p>"#,
    );
    #[cfg(all(windows, not(feature = "egui-desktop")))]
    out.push_str(
        r#"<p>In a bell form, choose <strong>Play music playlist</strong> under <strong>Music before bell</strong>,
        enter the number of minutes, and save the bell. Use the Windows app to preview sounds, play music or ring
        a bell manually, and use the emergency controls.</p>"#,
    );
    #[cfg(target_os = "macos")]
    out.push_str(
        r#"<p>In a bell form, choose a <strong>Music before bell</strong> source, fill in any required
        path or link, set the number of minutes, and save the bell. Use <strong>Audio settings</strong>
        in the desktop app to set up Apple Music.</p>"#,
    );
    out.push_str(
        r#"<h2>Where bells play</h2>
        <p>Leave Bell Scheduler running on the computer that plays the bells. You can close the
        browser tab after saving. If a save reports that the schedule changed, reopen the schedule
        and reapply your edits.</p>
        <h2>About Bell Scheduler</h2>
        <p>Bell Scheduler is released under the <a href="https://www.gnu.org/licenses/gpl-3.0.html">GNU General Public License version 3.0 (GPL 3.0)</a>.</p>
        <p>Project credit goes to Wayne Gibcus (<a href="mailto:wayne@gibcus.net">wayne@gibcus.net</a>).</p>
        </div></details>"#,
    );
}

fn checked(value: bool) -> &'static str {
    if value {
        " checked"
    } else {
        ""
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn bell_form(out: &mut String, revision: u64, index: Option<usize>, bell: &Bell) {
    let name = escape(&bell.name);
    let time = schedule::time_text(bell.minute);
    let enabled = checked(bell.enabled);
    let title = index.map_or_else(|| "Add a bell".into(), |_| format!("{time} · {name}"));
    #[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
    let form = r#"action="/bells" enctype="multipart/form-data""#;
    #[cfg(not(any(target_os = "macos", not(feature = "egui-desktop"))))]
    let form = r#"action="/settings""#;
    let _ = write!(
        out,
        r#"<details><summary>{title}</summary><form method="post" {form}>
        <input type="hidden" name="revision" value="{revision}">
        <div class="fields"><label>Name<input name="name" value="{name}" required></label>
        <label>Time<input type="time" name="time" value="{time}" required></label>
        <label>Bell sound<select name="sound">"#
    );
    for (i, sound) in SOUNDS.iter().enumerate() {
        let selected = if bell.sound == Sound::BuiltIn(i) {
            " selected"
        } else {
            ""
        };
        let _ = write!(out, r#"<option value="{i}"{selected}>{sound}</option>"#);
    }
    let selected = if bell.sound == Sound::Silent {
        " selected"
    } else {
        ""
    };
    let _ = write!(out, r#"<option value="none"{selected}>No sound</option>"#);
    if matches!(bell.sound, Sound::File(_)) {
        let _ = write!(
            out,
            r#"<option value="file" selected>{}</option>"#,
            escape(&bell.sound.name())
        );
    }
    out.push_str("</select></label>");
    #[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
    let _ = write!(out, r#"<label>Or choose an audio file<input type="file" name="bell_audio" accept="{AUDIO_ACCEPT}"><small>Up to 64 MB</small></label>"#);
    out.push_str("</div><fieldset><legend>Days</legend><div class=\"checks\">");
    for (i, day) in DAYS.iter().enumerate() {
        let selected = checked(bell.days & (1 << i) != 0);
        let _ = write!(
            out,
            r#"<label><input type="checkbox" name="day{i}"{selected}> {day}</label>"#
        );
    }
    let _ = write!(
        out,
        r#"</div></fieldset><div class="checks"><label><input type="checkbox" name="enabled"{enabled}> Enabled</label></div>"#
    );
    #[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
    music_fields(out, &bell.before);
    if let Some(i) = index {
        let _ = write!(
            out,
            r#"<input type="hidden" name="index" value="{i}">
            <button name="action" value="edit">Save bell</button>
            <button class="secondary" name="action" value="delete" formnovalidate>Delete bell</button>"#
        );
    } else {
        out.push_str(r#"<button name="action" value="add">Add bell</button>"#);
    }
    out.push_str("</form></details>");
}

#[cfg(target_os = "macos")]
fn music_path(
    value: &str,
    folder: bool,
    previous: Option<&PathBuf>,
) -> Result<PathBuf, (&'static str, &'static str)> {
    if let Some(previous) = previous {
        if previous.to_string_lossy() == value {
            return Ok(previous.clone());
        }
    }
    let path = PathBuf::from(value.trim());
    if path.is_absolute()
        && if folder {
            path.is_dir()
        } else {
            path.is_file()
        }
    {
        Ok(path)
    } else {
        Err((
            "400 Bad Request",
            if folder {
                "Enter the full path to an existing music folder on the computer running Bell Scheduler."
            } else {
                "Enter the full path to an existing audio file on the computer running Bell Scheduler."
            },
        ))
    }
}

#[cfg(all(windows, not(feature = "egui-desktop")))]
fn music_slot(fields: &Fields, mut previous: Slot) -> Result<Slot, (&'static str, &'static str)> {
    match field(fields, "music_source") {
        "" if !fields.iter().any(|(key, _)| key == "music_source") => Ok(previous),
        "off" => {
            if previous.source == Source::Playlist {
                previous.source = Source::Off;
            }
            Ok(previous)
        }
        "playlist" => {
            let minutes = music::parse_duration(field(fields, "music_minutes"))
                .ok_or(("400 Bad Request", music::DURATION_ERROR))?;
            Ok(Slot {
                minutes,
                source: Source::Playlist,
            })
        }
        _ => Err(("400 Bad Request", "Choose a music option.")),
    }
}

#[cfg(target_os = "macos")]
fn music_slot(fields: &Fields, previous: Slot) -> Result<Slot, (&'static str, &'static str)> {
    let kind = field(fields, "music_source");
    if kind.is_empty() && !fields.iter().any(|(key, _)| key == "music_source") {
        return Ok(previous);
    }
    let minutes = music::parse_duration(field(fields, "music_minutes"))
        .ok_or(("400 Bad Request", music::DURATION_ERROR))?;
    let value = field(fields, "music_path");
    let source = match kind {
        "off" => Source::Off,
        "playlist" => Source::Playlist,
        "apple-music" => Source::AppleMusic,
        "file" => {
            let previous = match &previous.source {
                Source::File(path) => Some(path),
                _ => None,
            };
            Source::File(music_path(value, false, previous)?)
        }
        "folder" | "ordered-folder" => {
            let previous = match &previous.source {
                Source::Folder(path) | Source::OrderedFolder(path) => Some(path),
                _ => None,
            };
            let path = music_path(value, true, previous)?;
            if kind == "folder" {
                Source::Folder(path)
            } else {
                Source::OrderedFolder(path)
            }
        }
        _ => {
            let service = music::StreamingService::from_key(kind)
                .ok_or(("400 Bad Request", "Choose a music source."))?;
            let url = service
                .link(value)
                .ok_or(("400 Bad Request", music::StreamingService::LINK_ERROR))?;
            Source::Streaming(service, url.into())
        }
    };
    Ok(Slot { minutes, source })
}

#[cfg(all(windows, not(feature = "egui-desktop")))]
fn music_fields(out: &mut String, slot: &Slot) {
    let (off, playlist) = if slot.source == Source::Playlist {
        ("", " selected")
    } else {
        (" selected", "")
    };
    let minutes = slot.minutes;
    let _ = write!(
        out,
        r##"<fieldset><legend>Music before bell</legend><div class="fields">
        <label>Music<select name="music_source"><option value="off"{off}>Off</option>
        <option value="playlist"{playlist}>Play music playlist</option></select></label>
        <label>Minutes before the bell<input type="number" name="music_minutes" min="1" max="120" value="{minutes}" required></label></div>
        <small>Add tracks in the <a href="#music-playlist">music playlist</a> below.</small></fieldset>"##
    );
}

#[cfg(target_os = "macos")]
fn music_fields(out: &mut String, slot: &Slot) {
    let (kind, path) = match &slot.source {
        Source::Off => ("off", String::new()),
        Source::Playlist => ("playlist", String::new()),
        Source::AppleMusic => ("apple-music", String::new()),
        Source::Streaming(service, link) => (service.key(), escape(link)),
        Source::File(path) => ("file", escape(&path.to_string_lossy())),
        Source::Folder(path) => ("folder", escape(&path.to_string_lossy())),
        Source::OrderedFolder(path) => ("ordered-folder", escape(&path.to_string_lossy())),
    };
    out.push_str(
        r#"<fieldset><legend>Music before bell</legend><div class="fields">
        <label>Source<select name="music_source">"#,
    );
    for (value, label) in [
        ("off", "Off"),
        ("playlist", "Playlist"),
        ("apple-music", "Apple Music playlist"),
        ("file", "Audio file"),
        ("folder", "Folder (random order)"),
        ("ordered-folder", "Folder (in order)"),
    ]
    .into_iter()
    .chain(music::StreamingService::ALL.map(|service| (service.key(), service.name())))
    {
        let selected = if kind == value { " selected" } else { "" };
        let _ = write!(out, r#"<option value="{value}"{selected}>{label}</option>"#);
    }
    let minutes = slot.minutes;
    let playback_help = music::StreamingService::PLAYBACK_HELP;
    let _ = write!(
        out,
        r#"</select></label>
        <label>Minutes before the bell<input type="number" name="music_minutes" min="1" max="120" value="{minutes}" required></label></div>
        <label>File path, folder path or streaming link<input name="music_path" value="{path}"></label>
        <small>Choose the Apple Music playlist in Audio settings on the Mac. For an audio file or folder, enter its full path on the computer running Bell Scheduler. {playback_help}</small></fieldset>"#
    );
}

#[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
fn playlist_form(out: &mut String, revision: u64, settings: &music::Settings) {
    let shuffle = checked(settings.playlist_shuffle);
    let playlist = &settings.playlist;
    let _ = write!(
        out,
        r#"<section id="music-playlist"><h2>Music playlist</h2>
        <form method="post" action="/settings">
        <input type="hidden" name="revision" value="{revision}">
        <div class="checks"><label><input type="checkbox" name="shuffle"{shuffle}> Shuffle playlist</label></div>
        <button name="action" value="playlist-order">Save playback order</button></form>"#
    );
    if playlist.is_empty() {
        out.push_str("<p>No tracks in the playlist.</p>");
    } else {
        out.push_str(r#"<ol class="playlist">"#);
        for (index, path) in playlist.iter().enumerate() {
            let name = escape(
                &path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy(),
            );
            let _ = write!(
                out,
                r#"<li><form method="post" action="/settings">
                <input type="hidden" name="revision" value="{revision}">
                <input type="hidden" name="index" value="{index}">
                <div>{name}</div>"#
            );
            if index > 0 {
                out.push_str(
                    r#"<button class="secondary" name="action" value="track-up">Move up</button>"#,
                );
            }
            if index + 1 < playlist.len() {
                out.push_str(r#"<button class="secondary" name="action" value="track-down">Move down</button>"#);
            }
            out.push_str(r#"<button class="secondary" name="action" value="track-remove">Remove</button></form></li>"#);
        }
        out.push_str("</ol>");
    }
    let _ = write!(
        out,
        r#"<form method="post" action="/tracks?revision={revision}" enctype="multipart/form-data">
        <label>Audio file<input type="file" name="track" accept="{AUDIO_ACCEPT}" required></label>
        <small>Files up to 64 MB are copied to Bell Scheduler.</small><br>
        <button>Add track</button></form></section>"#
    );
}

#[cfg(all(windows, not(feature = "egui-desktop")))]
const AUDIO_ACCEPT: &str = ".mp3,.wav,.wma,.mid,.midi";
#[cfg(target_os = "macos")]
const AUDIO_ACCEPT: &str = "audio/*";

#[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
fn validate_audio(path: &std::path::Path) -> Result<(), String> {
    #[cfg(windows)]
    return crate::windows_ui::audio::validate_track(path);
    #[cfg(target_os = "macos")]
    crate::native_audio::Player::open(path).map(drop)
}

#[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
fn store_upload(
    folder: &std::path::Path,
    name: &std::ffi::OsStr,
    audio: &[u8],
    storage_error: &'static str,
) -> Result<PathBuf, (&'static str, &'static str)> {
    storage::store_audio(folder, name, io::Cursor::new(audio), validate_audio).map_err(|error| {
        match error {
            storage::AudioImportError::Storage(_) => ("500 Internal Server Error", storage_error),
            storage::AudioImportError::Invalid(_) => (
                "400 Bad Request",
                "Bell Scheduler could not play the selected audio file.",
            ),
        }
    })
}

#[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
fn multipart_boundary(content_type: &str) -> Option<&str> {
    let boundary = content_type.strip_prefix("multipart/form-data; boundary=")?;
    let boundary = boundary
        .strip_prefix('"')
        .and_then(|b| b.strip_suffix('"'))
        .unwrap_or(boundary);
    ((1..=70).contains(&boundary.len())
        && boundary.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
        .then_some(boundary)
}

#[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
impl Upload {
    fn parse(revision: u64, content_type: &str, body: Vec<u8>) -> Option<Self> {
        let boundary = multipart_boundary(content_type)?;
        let first = format!("--{boundary}\r\n");
        let last = format!("\r\n--{boundary}--");
        let part = body.strip_prefix(first.as_bytes())?;
        let part = part
            .strip_suffix(b"\r\n")
            .unwrap_or(part)
            .strip_suffix(last.as_bytes())?;
        let end_header = part[..part.len().min(8192)]
            .windows(4)
            .position(|bytes| bytes == b"\r\n\r\n")?;
        let header = std::str::from_utf8(&part[..end_header]).ok()?;
        let filename = header.split("\r\n").find_map(|line| {
            line.strip_prefix("Content-Disposition: form-data; name=\"track\"; filename=\"")?
                .strip_suffix('"')
        })?;
        let name = audio_name(filename)?;
        let audio = first.len() + end_header + 4..first.len() + part.len();
        if audio.is_empty() || audio.len() > MAX_AUDIO {
            return None;
        }
        Some(Self {
            revision,
            name,
            body,
            audio,
        })
    }
}

#[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
fn audio_name(filename: &str) -> Option<String> {
    let ext = std::path::Path::new(filename).extension()?.to_str()?;
    if ext.is_empty() || ext.len() > 8 || !ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    #[cfg(windows)]
    if !["mp3", "wav", "wma", "mid", "midi"]
        .iter()
        .any(|e| ext.eq_ignore_ascii_case(e))
    {
        return None;
    }
    let stem = filename[..filename.len() - ext.len() - 1]
        .chars()
        .take(70)
        .map(|ch| {
            if ch.is_control() || "<>:\"/\\|?*".contains(ch) {
                '_'
            } else {
                ch
            }
        })
        .collect::<String>();
    let stem = stem.trim().trim_matches('.');
    let stem = if stem.is_empty() { "Audio" } else { stem };
    let device = stem.split('.').next()?.trim_end().to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&device.as_str())
        || ["COM", "LPT"].iter().any(|prefix| {
            device
                .strip_prefix(prefix)
                .is_some_and(|number| "123456789¹²³".contains(number) && !number.is_empty())
        });
    Some(if reserved {
        format!("Audio - {stem}.{ext}")
    } else {
        format!("{stem}.{ext}")
    })
}

#[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
impl BellForm {
    fn parse(content_type: &str, body: Vec<u8>) -> Option<Self> {
        let boundary = multipart_boundary(content_type)?;
        let start = format!("--{boundary}\r\n");
        let delimiter = format!("\r\n--{boundary}");
        let mut rest = body.strip_prefix(start.as_bytes())?;
        let mut fields = Fields::new();
        let mut audio = None;
        loop {
            let header_end = rest[..rest.len().min(8192)]
                .windows(4)
                .position(|bytes| bytes == b"\r\n\r\n")?;
            let header = std::str::from_utf8(&rest[..header_end]).ok()?;
            let disposition = header.split("\r\n").find_map(|line| {
                line.strip_prefix("Content-Disposition: form-data; name=\"")
            })?;
            let (name, attributes) = disposition.split_once('"')?;
            let value = &rest[header_end + 4..];
            let end = value
                .windows(delimiter.len())
                .position(|bytes| bytes == delimiter.as_bytes())?;
            if name == "bell_audio" {
                let filename = attributes.strip_prefix("; filename=\"")?.strip_suffix('"')?;
                if !filename.is_empty() {
                    if audio.is_some() || end == 0 || end > MAX_AUDIO {
                        return None;
                    }
                    let offset = body.len() - value.len();
                    audio = Some((audio_name(filename)?, offset..offset + end));
                }
            } else if attributes.is_empty() && end <= 8192 && fields.len() < 32 {
                let value = std::str::from_utf8(&value[..end]).ok()?;
                fields.push((name.to_owned().into(), value.to_owned().into()));
            } else {
                return None;
            }
            let next = &value[end + delimiter.len()..];
            if matches!(next, b"--\r\n" | b"--") {
                return Some(Self {
                    fields,
                    body,
                    audio,
                });
            }
            rest = next.strip_prefix(b"\r\n")?;
        }
    }
}

#[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
const MAX_AUDIO: usize = 64 * 1024 * 1024;

fn page(title: &str, content: &str) -> String {
    format!(
        r#"<!doctype html><html lang="en"><meta charset="utf-8">
        <meta name="viewport" content="width=device-width,initial-scale=1"><title>{title} · Bell Scheduler</title>
        <style>{}</style><main>{content}</main></html>"#,
        include_str!("web.css")
    )
}

fn login(error: &str) -> String {
    page(
        "Sign in",
        &format!(
            r#"<h1>Bell Scheduler</h1><section><h2>Sign in</h2>
        <p>Use the browser password set in the desktop app.</p>{error}
        <form method="post" action="/login"><label>Password
        <input type="password" name="password" autocomplete="current-password" required autofocus></label>
        <button>Sign in</button></form></section>"#
        ),
    )
}

fn field<'a>(fields: &'a Fields, name: &str) -> &'a str {
    fields
        .iter()
        .find(|(key, _)| key == name)
        .map_or("", |(_, value)| value)
}

#[cfg(all(windows, not(feature = "egui-desktop")))]
pub const DEFAULT_PORT: u16 = 8214;

impl Server {
    #[cfg(feature = "egui-desktop")]
    fn start(verifier: Verifier) -> io::Result<Self> {
        Self::serve(Some(verifier), TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?)
    }

    #[cfg(all(windows, not(feature = "egui-desktop")))]
    fn listen_on_network(verifier: Verifier, port: u16) -> io::Result<Self> {
        Self::serve(
            Some(verifier),
            TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))?,
        )
    }

    fn serve(verifier: Option<Verifier>, listener: TcpListener) -> io::Result<Self> {
        listener.set_nonblocking(true)?;
        let local = listener.local_addr()?;
        let password_required = verifier.is_some();
        if !password_required && !local.ip().is_loopback() {
            return Err(io::Error::other(
                "Network access requires a browser password.",
            ));
        }
        let port = local.port();
        let address = format!("http://127.0.0.1:{port}");
        let (tx, requests) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let worker = thread::Builder::new()
            .name("browser-settings".into())
            .spawn(move || {
                let mut browser = ConnectionHandler {
                    cookie: format!("bell_{port}"),
                    verifier,
                    sessions: Default::default(),
                    retry_after: Instant::now(),
                    tx,
                };
                while !stopped.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            if let Ok(local) = stream.local_addr() {
                                // Windows accepted sockets inherit the listener's nonblocking mode.
                                if stream.set_nonblocking(false).is_ok()
                                    && stream
                                        .set_write_timeout(Some(Duration::from_secs(2)))
                                        .is_ok()
                                {
                                    let deadline =
                                        Cell::new(Instant::now() + Duration::from_secs(2));
                                    let _ = browser.handle(
                                        &local.to_string(),
                                        &mut DeadlineStream {
                                            stream: &mut stream,
                                            deadline: &deadline,
                                            stop: &stopped,
                                        },
                                        &deadline,
                                    );
                                }
                            }
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(25));
                        }
                        Err(_) => break,
                    }
                }
            })?;
        Ok(Self {
            address,
            #[cfg(not(feature = "egui-desktop"))]
            port,
            password_required,
            requests,
            stop,
            worker: Some(worker),
        })
    }
}

struct ConnectionHandler {
    cookie: String,
    verifier: Option<Verifier>,
    sessions: std::collections::VecDeque<(String, Instant)>,
    retry_after: Instant,
    tx: Sender<Request>,
}

impl ConnectionHandler {
    fn handle(
        &mut self,
        host: &str,
        stream: &mut (impl Read + Write),
        _deadline: &Cell<Instant>,
    ) -> io::Result<()> {
        let mut reader = BufReader::new(&mut *stream);
        let mut budget = 16_384;
        let request_line = read_line(&mut reader, &mut budget)?;
        let mut parts = request_line.split_whitespace();
        let (Some(method), Some(route), Some("HTTP/1.1"), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return respond(stream, "400 Bad Request", "", "Invalid request.");
        };
        let mut headers = std::collections::HashMap::new();
        loop {
            let line = read_line(&mut reader, &mut budget)?;
            if line.is_empty() {
                break;
            }
            let (name, value) = line.split_once(':').ok_or_else(invalid_request)?;
            if headers
                .insert(name.to_ascii_lowercase(), value.trim().to_owned())
                .is_some()
            {
                return Err(invalid_request());
            }
        }
        let header = |name: &str| headers.get(name).map(String::as_str).unwrap_or("");
        if header("host") != host || headers.contains_key("transfer-encoding") {
            return respond(
                stream,
                "403 Forbidden",
                "",
                "Open the link from Bell Scheduler.",
            );
        }

        let session = self.sessions.iter().position(|(token, expires)| {
            Instant::now() < *expires
                && header("cookie").split(';').any(|entry| {
                    entry.trim().split_once('=').is_some_and(|(name, value)| {
                        name == self.cookie
                            && web_password::matches(value.as_bytes(), token.as_bytes())
                    })
                })
        });
        let signed_in = self.verifier.is_none() || session.is_some();
        if method == "GET" {
            return match route {
                "/" if signed_in => redirect(stream, "/settings", ""),
                "/" => respond(stream, "200 OK", "", &login("")),
                "/settings" if signed_in => self.exchange(stream, None),
                "/settings" => redirect(stream, "/", ""),
                _ => respond(stream, "404 Not Found", "", "Page not found."),
            };
        }
        if method != "POST" || header("origin").strip_prefix("http://") != Some(host) {
            return respond(
                stream,
                "403 Forbidden",
                "",
                "Open the link from Bell Scheduler.",
            );
        }

        #[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
        if route == "/bells" || route.starts_with("/tracks?revision=") {
            if !signed_in {
                return redirect(stream, "/", "");
            }
            let Ok(length) = header("content-length").parse::<usize>() else {
                return edit_error(
                    stream,
                    "400 Bad Request",
                    "Choose an audio file and try again.",
                );
            };
            if length > MAX_AUDIO + 8192 {
                return edit_error(
                    stream,
                    "413 Payload Too Large",
                    "Choose an audio file up to 64 MB.",
                );
            }
            let content_type = header("content-type");
            if !content_type.starts_with("multipart/form-data; boundary=") {
                return edit_error(
                    stream,
                    "400 Bad Request",
                    "Choose an audio file and try again.",
                );
            }
            _deadline.set(Instant::now() + Duration::from_secs(120));
            let mut body = vec![0; length];
            if let Err(error) = reader.read_exact(&mut body) {
                return match error.kind() {
                    io::ErrorKind::TimedOut => edit_error(
                        stream,
                        "408 Request Timeout",
                        "The audio upload timed out. Try uploading the file again.",
                    ),
                    io::ErrorKind::UnexpectedEof => edit_error(
                        stream,
                        "400 Bad Request",
                        "The audio upload did not finish. Try uploading the file again.",
                    ),
                    _ => Err(error),
                };
            }
            let edit = if route == "/bells" {
                BellForm::parse(content_type, body).map(Edit::BellForm)
            } else {
                route.strip_prefix("/tracks?revision=")
                    .and_then(|revision| revision.parse::<u64>().ok())
                    .and_then(|revision| Upload::parse(revision, content_type, body))
                    .map(Edit::Upload)
            };
            let Some(edit) = edit else {
                return edit_error(
                    stream,
                    "400 Bad Request",
                    "Choose a supported audio file up to 64 MB.",
                );
            };
            return self.exchange(stream, Some(edit));
        }

        if header("content-type") != "application/x-www-form-urlencoded" {
            return respond(
                stream,
                "403 Forbidden",
                "",
                "Open the link from Bell Scheduler.",
            );
        }
        let length = header("content-length")
            .parse::<usize>()
            .ok()
            .filter(|&n| n <= 16_384)
            .ok_or_else(invalid_request)?;
        let mut body = vec![0; length];
        reader.read_exact(&mut body)?;
        #[cfg(feature = "egui-desktop")]
        let fields: Fields = form_urlencoded::parse(&body)
            .into_owned()
            .map(|(key, value)| (key.into(), value.into()))
            .collect();
        #[cfg(not(feature = "egui-desktop"))]
        let fields = parse_form(&body);
        match route {
            "/login" => {
                let Some(verifier) = &self.verifier else {
                    return redirect(stream, "/settings", "");
                };
                if Instant::now() < self.retry_after {
                    return respond(
                        stream,
                        "429 Too Many Requests",
                        "Retry-After: 2\r\n",
                        &login("<p role=\"alert\">Wait a moment and try again.</p>"),
                    );
                }
                if !verifier.verify(field(&fields, "password")) {
                    self.retry_after = Instant::now() + Duration::from_secs(2);
                    return respond(
                        stream,
                        "401 Unauthorized",
                        "",
                        &login("<p role=\"alert\">That password did not match.</p>"),
                    );
                }
                let token = web_password::hex(&web_password::random::<32>()?);
                let cookie = self.cookie_header(&token, 28_800);
                let now = Instant::now();
                self.sessions.retain(|(_, expires)| *expires > now);
                if self.sessions.len() >= 64 {
                    self.sessions.pop_front();
                }
                self.sessions
                    .push_back((token, now + Duration::from_secs(28_800)));
                redirect(stream, "/settings", &cookie)
            }
            "/logout" if session.is_some() => {
                self.sessions.remove(session.unwrap());
                redirect(stream, "/", &self.cookie_header("", 0))
            }
            "/settings" if signed_in => self.exchange(stream, Some(Edit::Settings(fields))),
            "/logout" | "/settings" => redirect(stream, "/", ""),
            _ => respond(stream, "404 Not Found", "", "Page not found."),
        }
    }

    fn cookie_header(&self, value: &str, seconds: u32) -> String {
        format!(
            "Set-Cookie: {}={value}; Path=/; HttpOnly; SameSite=Strict; Max-Age={seconds}\r\n",
            self.cookie
        )
    }

    fn exchange(&self, stream: &mut impl Write, edit: Option<Edit>) -> io::Result<()> {
        let write = edit.is_some();
        #[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
        let upload = matches!(&edit, Some(Edit::Upload(_)));
        #[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
        let bell_form = matches!(&edit, Some(Edit::BellForm(_)));
        #[cfg(not(any(target_os = "macos", not(feature = "egui-desktop"))))]
        let upload = false;
        #[cfg(not(any(target_os = "macos", not(feature = "egui-desktop"))))]
        let bell_form = false;
        let (tx, rx) = mpsc::sync_channel(1);
        let reply = self.tx.send((edit, tx)).ok().and_then(|()| {
            rx.recv_timeout(Duration::from_secs(if upload || bell_form { 5 } else { 2 }))
                .ok()
        });
        match reply {
            Some(Ok(_)) if upload => redirect(stream, "/settings#music-playlist", ""),
            Some(Ok(_)) if write => redirect(stream, "/settings", ""),
            Some(Ok(body)) => respond(stream, "200 OK", "", &body),
            Some(Err((status, message))) => edit_error(stream, status, message),
            None => respond(
                stream,
                "503 Service Unavailable",
                "",
                "Bell Scheduler is busy. Reload the page to check your schedule.",
            ),
        }
    }
}

struct DeadlineStream<'a> {
    stream: &'a mut TcpStream,
    deadline: &'a Cell<Instant>,
    stop: &'a AtomicBool,
}

impl Read for DeadlineStream<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            let remaining = self.deadline.get().saturating_duration_since(Instant::now());
            if remaining.is_zero() || self.stop.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::TimedOut.into());
            }
            // Wake periodically to check for shutdown during a stalled upload.
            self.stream
                .set_read_timeout(Some(remaining.min(Duration::from_secs(2))))?;
            match self.stream.read(buffer) {
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) => {}
                result => return result,
            }
        }
    }
}

impl Write for DeadlineStream<'_> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.stream.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

fn invalid_request() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid HTTP request")
}

fn read_line(reader: &mut impl BufRead, budget: &mut usize) -> io::Result<String> {
    let mut line = String::new();
    *budget -= reader.take(*budget as u64).read_line(&mut line)?;
    line.strip_suffix("\r\n")
        .map(str::to_owned)
        .ok_or_else(invalid_request)
}

fn redirect(stream: &mut impl Write, path: &str, headers: &str) -> io::Result<()> {
    respond(
        stream,
        "303 See Other",
        &format!("Location: {path}\r\n{headers}"),
        "",
    )
}

fn edit_error(stream: &mut impl Write, status: &str, message: &str) -> io::Result<()> {
    respond(
        stream, status, "", &page("Schedule settings", &format!(
            "<h1>Schedule settings</h1><p role=\"alert\">{message}</p><a href=\"/settings\">Back to schedule</a>"
        )),
    )
}

fn respond(stream: &mut impl Write, status: &str, headers: &str, body: &str) -> io::Result<()> {
    write!(stream, "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
        Connection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: same-origin\r\n\
        Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'; form-action 'self'; base-uri 'none'\r\n\
        {headers}\r\n{body}", body.len())?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(windows, not(feature = "egui-desktop")))]
    #[test]
    fn browser_keeps_its_listener_when_a_port_change_fails() {
        let mut browser = Browser::default();
        browser.start_local(0).unwrap();
        let original = browser.address().unwrap().to_owned();
        let password_path = Path::new("unused-for-local-access");
        let occupied = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = occupied.local_addr().unwrap().port();
        assert!(browser
            .change_port(port, password_path, || panic!("An occupied port cannot be saved"))
            .is_err());
        assert_eq!(browser.address(), Some(original.as_str()));

        drop(occupied);
        assert!(browser
            .change_port(port, password_path, || Err(io::Error::other("Save failed")))
            .is_err());
        assert_eq!(browser.address(), Some(original.as_str()));

        browser.change_port(port, password_path, || Ok(())).unwrap();
        assert_eq!(browser.address().unwrap(), format!("http://127.0.0.1:{port}"));
        assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_ok());
    }

    #[cfg(all(windows, not(feature = "egui-desktop")))]
    #[test]
    fn network_listener_serves_the_sign_in_page() {
        let nonce = web_password::hex(&web_password::random::<16>().unwrap());
        let path = std::env::temp_dir().join(format!("bell-network-test-{nonce}"));
        let verifier = Verifier::set(&path, "temporary test password").unwrap();
        std::fs::remove_file(path).unwrap();
        let server = Server::listen_on_network(verifier, 0).unwrap();
        let loopback: std::net::SocketAddr = server.address["http://".len()..].parse().unwrap();

        let route = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        let network = route
            .connect("192.0.2.1:9")
            .ok()
            .map(|()| std::net::SocketAddr::new(route.local_addr().unwrap().ip(), loopback.port()));
        for address in std::iter::once(loopback).chain(network.filter(|addr| *addr != loopback)) {
            let timeout = Duration::from_secs(2);
            let mut connection = TcpStream::connect_timeout(&address, timeout).unwrap();
            connection.set_read_timeout(Some(timeout)).unwrap();
            write!(connection, "GET / HTTP/1.1\r\nHost: {address}\r\n\r\n").unwrap();
            let mut page = String::new();
            connection.read_to_string(&mut page).unwrap();
            assert!(page.starts_with("HTTP/1.1 200"), "{address}: {page}");
            assert!(page.contains("<h2>Sign in</h2>"));
            eprintln!("Sign-in page served on {address}");
        }
    }

    struct TestStream {
        input: io::Cursor<String>,
        output: Vec<u8>,
    }

    impl Read for TestStream {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.input.read(buffer)
        }
    }

    impl Write for TestStream {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            self.output.write(buffer)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    #[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
    fn track_upload_accepts_delays_before_and_during_the_body() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let server = Server::serve(None, listener).unwrap();
        let mut connection = TcpStream::connect(address).unwrap();
        connection
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let wave = include_bytes!("../assets/school-bell.wav");
        let start = concat!(
            "--track-test\r\n",
            "Content-Disposition: form-data; name=\"track\"; filename=\"School bell.wav\"\r\n",
            "Content-Type: audio/wav\r\n\r\n",
        );
        let end = "\r\n--track-test--\r\n";
        let length = start.len() + wave.len() + end.len();
        write!(
            connection,
            "POST /tracks?revision=0 HTTP/1.1\r\nHost: {address}\r\nOrigin: http://{address}\r\n\
             Content-Type: multipart/form-data; boundary=track-test\r\nContent-Length: {length}\r\n\r\n"
        )
        .unwrap();
        thread::sleep(Duration::from_millis(200));
        connection.write_all(start.as_bytes()).unwrap();
        let (first, rest) = wave.split_at(4096);
        connection.write_all(first).unwrap();
        // A pause in the middle of an audio upload can outlast the socket's stop check.
        thread::sleep(Duration::from_millis(2300));
        connection.write_all(rest).unwrap();
        connection.write_all(end.as_bytes()).unwrap();

        let (edit, reply) = server.requests.recv_timeout(Duration::from_secs(3)).unwrap();
        let Some(Edit::Upload(upload)) = edit else {
            panic!("Expected a track upload");
        };
        assert_eq!(upload.revision, 0);
        assert_eq!(upload.name, "School bell.wav");
        assert_eq!(&upload.body[upload.audio], wave);
        reply.send(Ok(String::new())).unwrap();
        let mut response = String::new();
        connection.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 303"), "{response}");
        assert!(response.contains("Location: /settings#music-playlist\r\n"));
    }

    fn request(
        handler: &mut ConnectionHandler,
        method: &str,
        route: &str,
        origin: &str,
        cookie: &str,
        body: &str,
    ) -> String {
        let host = "127.0.0.1:8214";
        let mut stream = TestStream {
            input: io::Cursor::new(format!("{method} {route} HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\nCookie: {cookie}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}", body.len())),
            output: Vec::new(),
        };
        handler
            .handle(host, &mut stream, &Cell::new(Instant::now()))
            .unwrap();
        String::from_utf8(stream.output).unwrap()
    }

    #[test]
    #[cfg(any(target_os = "macos", not(feature = "egui-desktop")))]
    fn bell_form_reads_audio_and_preserves_preset_when_no_file_is_chosen() {
        let content_type = "multipart/form-data; boundary=bell-test";
        let wave = include_bytes!("../assets/school-bell.wav");
        for (filename, bytes) in [("School bell.wav", wave.as_slice()), ("", &[])] {
            let mut body = format!(concat!(
                "--bell-test\r\nContent-Disposition: form-data; name=\"sound\"\r\n\r\n3\r\n",
                "--bell-test\r\nContent-Disposition: form-data; name=\"bell_audio\"; filename=\"{}\"\r\n",
                "Content-Type: application/octet-stream\r\n\r\n",
            ), filename).into_bytes();
            body.extend(bytes);
            body.extend(b"\r\n--bell-test\r\nContent-Disposition: form-data; name=\"action\"\r\n\r\nadd\r\n--bell-test--\r\n");
            let form = BellForm::parse(content_type, body).unwrap();
            assert_eq!(field(&form.fields, "sound"), "3");
            assert_eq!(field(&form.fields, "action"), "add");
            if filename.is_empty() {
                assert!(form.audio.is_none());
            } else {
                let (name, range) = form.audio.unwrap();
                assert_eq!(name, filename);
                assert_eq!(&form.body[range], wave);
            }
        }
    }

    #[test]
    fn browser_edits_require_a_password_and_same_origin() {
        let nonce = web_password::hex(&web_password::random::<16>().unwrap());
        let path = std::env::temp_dir().join(format!("bell-password-{nonce}"));
        let password = "test password & unicode ✓";
        Verifier::set(&path, password).unwrap();
        assert_eq!(std::fs::read(&path).unwrap().len(), 49);
        let verifier = Verifier::load(&path).unwrap();
        std::fs::remove_file(path).unwrap();

        let origin = "http://127.0.0.1:8214";
        let (tx, requests) = mpsc::channel();
        let mut handler = ConnectionHandler {
            cookie: "bell_test".into(),
            verifier: Some(verifier),
            sessions: Default::default(),
            retry_after: Instant::now(),
            tx,
        };
        assert!(
            request(&mut handler, "GET", "/settings", origin, "", "").starts_with("HTTP/1.1 303")
        );
        assert!(
            request(&mut handler, "POST", "/login", origin, "", "password=wrong")
                .starts_with("HTTP/1.1 401")
        );
        handler.retry_after = Instant::now();
        #[cfg(feature = "egui-desktop")]
        let credentials = form_urlencoded::Serializer::new(String::new())
            .append_pair("password", password)
            .finish();
        #[cfg(not(feature = "egui-desktop"))]
        let credentials = "password=test+password+%26+unicode+%E2%9C%93".to_owned();
        let response = request(&mut handler, "POST", "/login", origin, "", &credentials);
        assert!(response.starts_with("HTTP/1.1 303"));
        let cookie = response
            .lines()
            .find_map(|line| line.strip_prefix("Set-Cookie: "))
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        let body = "action=edit&index=0&name=Morning+bell";
        assert!(request(
            &mut handler,
            "POST",
            "/settings",
            "https://example.invalid",
            cookie,
            body
        )
        .starts_with("HTTP/1.1 403"));
        assert!(requests.try_recv().is_err());

        thread::scope(|scope| {
            let desktop =
                scope.spawn(|| request(&mut handler, "POST", "/settings", origin, cookie, body));
            let (edit, reply) = requests.recv_timeout(Duration::from_secs(3)).unwrap();
            let Some(Edit::Settings(fields)) = edit else {
                panic!("Expected a settings edit")
            };
            assert_eq!(field(&fields, "name"), "Morning bell");
            reply.send(Ok(String::new())).unwrap();
            assert!(desktop.join().unwrap().starts_with("HTTP/1.1 303"));
        });
        assert!(request(&mut handler, "POST", "/logout", origin, cookie, "")
            .starts_with("HTTP/1.1 303"));
        assert!(
            request(&mut handler, "GET", "/settings", origin, cookie, "")
                .contains("Location: /\r\n")
        );
    }
}

#[cfg(not(feature = "egui-desktop"))]
impl Browser {
    pub fn address(&self) -> Option<&str> {
        self.server.as_ref().map(|server| server.address.as_str())
    }

    pub fn start(&mut self, verifier: Verifier, port: u16) -> io::Result<()> {
        if self.server.as_ref().is_some_and(|server| server.port == port) {
            self.stop();
        }
        self.server = Some(Server::listen_on_network(verifier, port)?);
        Ok(())
    }

    pub fn start_local(&mut self, port: u16) -> io::Result<()> {
        self.server = Some(Self::local_server(port)?);
        Ok(())
    }

    fn local_server(port: u16) -> io::Result<Server> {
        Server::serve(None, TcpListener::bind((Ipv4Addr::LOCALHOST, port))?)
    }

    pub fn change_port(
        &mut self,
        port: u16,
        password_path: &Path,
        save: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        let replacement = match &self.server {
            Some(server) if server.port == port => return save(),
            Some(server) if server.password_required => {
                Some(Server::listen_on_network(Verifier::load(password_path)?, port)?)
            }
            Some(_) => Some(Self::local_server(port)?),
            None => None,
        };
        save()?;
        self.server = replacement;
        Ok(())
    }

    pub fn network_access(&self) -> bool {
        self.server
            .as_ref()
            .is_some_and(|server| server.password_required)
    }

    pub fn stop(&mut self) {
        self.server = None;
    }
}

#[cfg(not(feature = "egui-desktop"))]
fn parse_form(body: &[u8]) -> Fields {
    use std::borrow::Cow;

    fn decode(input: &[u8]) -> Cow<'static, str> {
        fn digit(byte: u8) -> Option<u8> {
            (byte as char).to_digit(16).map(|n| n as u8)
        }

        let mut decoded = Vec::with_capacity(input.len());
        let mut remaining = input;
        while let Some((&first, rest)) = remaining.split_first() {
            if let [b'%', high, low, tail @ ..] = remaining {
                if let (Some(high), Some(low)) = (digit(*high), digit(*low)) {
                    decoded.push(high * 16 + low);
                    remaining = tail;
                    continue;
                }
            }
            decoded.push(if first == b'+' { b' ' } else { first });
            remaining = rest;
        }
        Cow::Owned(String::from_utf8_lossy(&decoded).into_owned())
    }

    body.split(|&byte| byte == b'&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let mut parts = pair.splitn(2, |&byte| byte == b'=');
            (
                decode(parts.next().unwrap()),
                decode(parts.next().unwrap_or_default()),
            )
        })
        .collect()
}
