use crate::{
    browser::escape,
    preferences::{Preferences, VOICES},
    schedule::{self, Bell, Schedule, Sound, DAYS, SOUNDS},
};
use chrono::{DateTime, Local, Timelike};
use std::{
    fmt::Write,
    hash::{DefaultHasher, Hash, Hasher},
    net::Ipv4Addr,
    path::Path,
};

pub struct Dashboard<'a> {
    pub schedule: &'a Schedule,
    pub melo_available: bool,
    pub kokoro_available: bool,
    pub kokoro_installing: bool,
    pub kokoro_error: Option<&'a str>,
    pub drills: &'a [crate::drills::Drill],
    pub bell_sounds: &'a [std::path::PathBuf],
    pub music_files: &'a [std::path::PathBuf],
    pub preferences: &'a Preferences,
    pub now: DateTime<Local>,
    pub ip: Option<Ipv4Addr>,
    pub service: bool,
    pub music: bool,
    pub alarm: bool,
    pub ringing: bool,
    pub voice_preparing: Option<&'a str>,
    pub status: Option<(&'a str, bool)>,
}

pub fn page(title: &str, body: &str) -> String {
    format!("<!doctype html><html lang=en><head><meta charset=utf-8><meta name=viewport content='width=device-width, initial-scale=1'><title>{}</title><link rel=icon href=/icon.png><style>{}</style><script src=/dashboard.js defer></script></head>{body}</html>",
        escape(title), include_str!("../assets/web/dashboard.css"))
}

pub(crate) fn about_page() -> String {
    let body = format!(
        "<body><main class='shell signin about-page'><section class=card><h1>About Bell Scheduler</h1><p>Licence <a href='{}'>{}</a></p><p><a href='{}'>{}</a></p><a class=refresh href=/>Back to Bell Scheduler</a></section></main></body>",
        crate::branding::LICENCE_URL,
        crate::branding::LICENCE,
        crate::branding::CONTACT_URL,
        crate::branding::CONTACT,
    );
    page("About Bell Scheduler", &body)
}

impl Dashboard<'_> {
    pub fn render(&self) -> String {
        let minute = (self.now.hour() * 60 + self.now.minute()) as u16;
        let today = self.now.date_naive();
        let next = self
            .schedule
            .next(today, minute)
            .map(|(bell, day)| {
                format!(
                    "Next bell · {} · {} {}",
                    escape(&bell.name),
                    day.format("%-d %b %Y"),
                    schedule::time_text(bell.minute)
                )
            })
            .unwrap_or_else(|| "No upcoming bells".into());
        let date = self.now.format("%-d %b %Y   %H:%M:%S");
        let clock = self.now.timestamp() + i64::from(self.now.offset().local_minus_utc());
        let ip = crate::browser::local_address_label(self.ip, self.preferences.port);
        let mut html = format!("<body><main class=shell><header class=hero><div class=identity><img src=/icon.png alt=''><h1>Bell Scheduler</h1></div><div class=clock><time data-clock={clock}>{date}</time><small>{ip}</small></div><p class=next>{next}</p><a class=refresh href=/ aria-label='Refresh schedule'>Refresh</a></header>");

        if let Some((status, error)) = self.status {
            let class = if error {
                "card notice error"
            } else {
                "card notice"
            };
            let _ = write!(
                html,
                "<div class='{class}' role=status>{}</div>",
                escape(status)
            );
        }

        html.push_str("<section class='card toolbar' aria-label='Scheduler controls'><div class=tools><a class=refresh href=#terms data-open=terms>Term dates</a>");
        let (active_action, active_label) = if self.schedule.active {
            ("pause", "Schedule active")
        } else {
            ("resume", "Schedule paused")
        };
        button(
            &mut html,
            active_action,
            active_label,
            "",
            Some(self.schedule.active),
        );
        let short = self.schedule.short_date == Some(today);
        button(
            &mut html,
            if short { "regular" } else { "short" },
            "Use Short Day today",
            "",
            Some(short),
        );
        if self.service {
            html.push_str("<span class=muted>Service running</span>");
        }
        html.push_str(r#"</div><div id="live-announcement"><button type="button"><svg width="18" height="18" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><rect x="9" y="2" width="6" height="13" rx="3"/><path d="M5 10v2a7 7 0 0 0 14 0v-2m-7 9v3m-3 0h6"/></svg><span>Live announcement</span></button><p class="muted" role="status" aria-live="polite"></p></div><div class="actions">"#);
        button(
            &mut html,
            "music",
            if self.music {
                "Stop music"
            } else {
                "Play music now"
            },
            "",
            None,
        );
        let (action, label, class) = if self.ringing {
            ("stop-ring", "Stop bell ringing", "danger")
        } else {
            ("ring", "Ring bell now", "primary")
        };
        let _ = write!(html, "<form method=post action=/{action} data-manual-bell><button class={class}>{label}</button></form>");
        html.push_str("</div></section><div class=grid><section class=card aria-labelledby=bells><div class=card-title><h2 id=bells>Bell schedule</h2><label class=filter>Show<select id=day-filter><option value=all>All days</option>");
        for (index, name) in DAYS.iter().enumerate() {
            let _ = write!(html, "<option value={index}>{name}</option>");
        }
        html.push_str("</select></label></div>");
        self.bell_settings(&mut html);
        html.push_str("<details><summary class='action primary'>New bell</summary>");
        bell_editor(&mut html, None, self.bell_sounds, self.music_files, !self.schedule.bells.is_empty());
        html.push_str("</details><ol class=rows>");
        for (index, bell) in self.schedule.bells.iter().enumerate() {
            let token = bell_token(bell);
            let name = escape(&bell.name);
            let _ = write!(html, "<li data-days={}><div class=row><time>{}</time><div><strong>{name}</strong><small>{} · {}</small></div><div class=row-actions><form method=post action=/toggle><input type=hidden name=index value={index}><input type=hidden name=token value={token}><button aria-pressed={} aria-label='Enable or disable {name}'>{}</button></form></div></div><details class=bell-details><summary class=action aria-label='Edit {name}'>Edit</summary>",
                bell.days, schedule::time_text(bell.minute), schedule::repeat_text(bell.days), escape(bell.sound.title()),
                bell.enabled, if bell.enabled { "Enabled" } else { "Disabled" });
            bell_editor(&mut html, Some((index, bell)), self.bell_sounds, self.music_files, true);
            html.push_str("</details></li>");
        }
        let empty_hidden = if self.schedule.bells.is_empty() {
            ""
        } else {
            " hidden"
        };
        let _ = write!(
            html,
            "</ol><p class=muted id=empty-schedule{empty_hidden}>No bells on this day.</p>"
        );
        self.playlist(&mut html);
        html.push_str("</section>");
        self.emergency(&mut html);
        html.push_str("</div>");
        self.calendar(&mut html);
        let clients = self
            .preferences
            .clients
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        let _ = write!(html, "<section class=card id=remote-audio><details><summary>Remote audio</summary><form method=post action=/remote-audio class=editor><div class=audio-tabs><input type=radio id=audio-win name=audio-tab value=windows checked><label for=audio-win>Windows</label><input type=radio id=audio-barix name=audio-tab value=barix><label for=audio-barix>Barix</label><label class=field id=win-panel>Windows client IP addresses and ports, one per line<textarea name=clients rows=4 maxlength=3000 placeholder='192.0.2.25:47120'>{}</textarea></label><label class=field id=barix-panel>Barix IP units or multicast groups, one per line (RTP stereo 44.1 kHz)<textarea name=barix rows=4 maxlength=3000 placeholder='239.10.10.1:5004'>{}</textarea></label></div><button class=primary>Save remote audio</button></form></details></section>", escape(&clients), escape(&self.preferences.barix.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")));
        self.preferences.qsys.web(&self.schedule.bells,&mut html);
        html.push_str("<footer class='card footer'><span>Changes are shared with the desktop app.</span><div class='actions settings-transfer'><button type=button data-import-settings hidden>Import settings…</button><input type=file data-settings-file accept='.json,application/json' hidden aria-label='Choose settings backup'><form method=post action=/export-settings><button>Export settings</button></form><form method=post action=/logout><button>Sign out</button></form>");
        if self.service {
            button(&mut html, "stop-service", "Stop service", "danger", None);
        }
        html.push_str("<p role=status data-transfer-status hidden></p></div></footer><nav class=about-footer><a href=/about>About</a></nav></main></body>");
        page("Bell Scheduler", &html)
    }

    fn bell_settings(&self, html: &mut String) {
        let sound = self.preferences.ring_now_sound();
        html.push_str("<details id=bell-settings><summary class=action>Bell settings</summary><form method=post action=/ring-now-sound class=editor data-bell-editor><label class=field>Sound for Ring bell now<select name=sound>");
        for (id, name) in SOUNDS.iter().enumerate() {
            let selected = if sound == Sound::BuiltIn(id as u8) { " selected" } else { "" };
            let _ = write!(html, "<option value={id}{selected}>{name}</option>");
        }
        bell_file_options(html, &sound, self.bell_sounds);
        html.push_str("</select></label><div class=actions><button type=button data-add-bell-sound hidden>Add bell sound</button><input type=file data-bell-audio hidden aria-label='Browse for a bell sound' accept='audio/*,.wav,.mp3,.flac,.ogg'><button class=primary>Save bell settings</button></div><p class=muted data-bell-sound-status role=status hidden></p></form></details>");
    }

    fn playlist(&self, html: &mut String) {
        html.push_str("<section class=playlist id=playlist aria-labelledby=music-list><div class=card-title><h3 id=music-list>Music playlist</h3>");
        button(
            html,
            "shuffle",
            "Shuffle playlist",
            "",
            Some(self.preferences.shuffle),
        );
        html.push_str("</div>");
        if self.preferences.tracks.is_empty() {
            html.push_str("<p class=muted>Add audio files to build your playlist.</p>");
        } else {
            html.push_str("<form method=post action=/remove-track><ol class=rows>");
            for (index, track) in self.preferences.tracks.iter().enumerate() {
                let filename = escape(
                    &track
                        .file_name()
                        .unwrap_or(track.as_os_str())
                        .to_string_lossy(),
                );
                let token = track_token(track);
                let _ = write!(html, "<li class=track><label><input type=radio name=track value='{index}:{token}' required> {filename}</label></li>");
            }
            html.push_str("</ol><div class=actions><button>Remove track</button></div></form>");
        }
        html.push_str("<form id=upload-tracks class='editor upload' hidden><label class=field>Browse for audio files<input type=file accept='audio/*,.mp3,.wav,.ogg,.opus,.flac,.m4a,.aac,.wma,.aiff' multiple></label><div class=actions><button class=primary>Add audio</button><span role=status aria-live=polite></span></div></form></section>");
    }

    fn emergency(&self, html: &mut String) {
        html.push_str("<section class='card emergency' aria-labelledby=emergency><h2 id=emergency>Emergency</h2>");
        button(
            html,
            "alarm",
            if self.alarm {
                "Stop alarm"
            } else {
                "Emergency alarm"
            },
            "danger",
            None,
        );
        for (index, announcement) in self.preferences.announcements.iter().enumerate() {
            let label = escape(&announcement.label);
            let _ = write!(html, "<form method=post action=/announce><input type=hidden name=index value={index}><button>{label}</button></form>");
        }
        html.push_str("<details class=panel-details id=emergency-settings><summary class=action>Settings</summary>");
        let _ = write!(html, "<p class=muted><a href='{}'>{}</a></p>",
            crate::voice::LIBRIVOX_ATTRIBUTION, crate::voice::LIBRIVOX_CREDIT);
        if let Some(status) = self.voice_preparing {
            let _ = write!(html, "<p role=status>{}</p>", escape(status));
        }
        if !self.kokoro_available {
            let loading = if self.kokoro_installing { " disabled" } else { "" };
            let status = if self.kokoro_installing {
                "Downloading and checking Kokoro voices…"
            } else {
                self.kokoro_error.unwrap_or("Install Emma and George for offline synthesis (about 350 MB plus the player).")
            };
            let _ = write!(html, "<form method=post action=/install-kokoro data-kokoro-install><div class='actions emergency-settings-actions'><button{loading}>Install Kokoro voices</button></div><p role=status>{}</p></form>", escape(status));
        }
        let _ = write!(html, "<form method=post action=/announcements class=editor><input type=hidden name=revision value={}><div class=announcement-fields data-announcements data-limit={}>",
            self.preferences.announcement_revision(), crate::preferences::MAX_ANNOUNCEMENTS);
        for announcement in &self.preferences.announcements {
            self.announcement_fields(html, &announcement.label, &announcement.message, announcement.voice);
        }
        html.push_str("</div><template data-announcement-template>");
        self.announcement_fields(html, "", "", 0);
        html.push_str("</template>");
        if !self.melo_available {
            html.push_str("<p class=muted>MeloTTS Australian English needs the voice files installed on the Bell Scheduler computer.</p>");
        }
        html.push_str("<div class='actions emergency-settings-actions'><button type=button data-add-announcement hidden>Add emergency button</button><button class=primary>Save settings</button></div></form></details><p class=muted>Use the desktop app to choose alarm audio or a Piper voice model.</p>");
        self.drill_editor(html);
        html.push_str("</section>");
    }

    fn announcement_fields(&self, html: &mut String, label: &str, message: &str, voice: usize) {
        let _ = write!(html, "<fieldset><div class=announcement-heading><label class=field>Button name<input name=name required maxlength=65 value=\"{}\"></label><label class='field announcement-voice'>Voice<select name=voice>", escape(label));
        for (index, name) in VOICES.iter().enumerate() {
            if ((index != crate::voice::AUSTRALIAN_MELO || self.melo_available)
                && (crate::voice::kokoro_speaker(index).is_none() || self.kokoro_available))
                || voice == index
            {
                let selected = if voice == index { " selected" } else { "" };
                let _ = write!(html, "<option value={index}{selected}>{name}</option>");
            }
        }
        let _ = write!(html, "</select></label></div><label class=field>Spoken message<textarea name=message rows=2 required maxlength=1000>{}</textarea></label></fieldset>", escape(message));
    }

    fn drill_editor(&self, html: &mut String) {
        html.push_str("<details id=drills class=panel-details><summary class=action>Schedule drill</summary>");
        self.drill_form(html, None);
        for drill in self.drills {
            let _ = write!(html, "<div class=actions><span>{} · {} · {} s · {}</span>", drill.label(), drill.at.format("%d %b %Y %H:%M"), drill.seconds, drill.status(self.now.naive_local()));
            if !drill.started {
                let _ = write!(html, "<form method=post action=/cancel-drill><input type=hidden name=at value='{}'><button>Remove</button></form>", drill.at.format("%Y-%m-%dT%H:%M:%S"));
            }
            html.push_str("</div>");
            if !drill.started {
                let _ = write!(html, "<details class=panel-details><summary class=action aria-label='Edit {} drill at {}'>Edit drill</summary>",
                    drill.label(), drill.at.format("%d %b %Y %H:%M"));
                self.drill_form(html, Some(drill));
                html.push_str("</details>");
            }
        }
        html.push_str("</details>");
    }

    fn drill_form(&self, html: &mut String, drill: Option<&crate::drills::Drill>) {
        let (kind, at, seconds) = drill.map_or(
            (0, self.now.naive_local() + chrono::TimeDelta::minutes(5), 30),
            |drill| (drill.kind, drill.at, drill.seconds),
        );
        let spoken = drill.map_or_else(
            || crate::drills::default_message(self.preferences, kind),
            |drill| drill.spoken_message(self.preferences),
        );
        html.push_str("<form method=post action=/schedule-drill class=editor data-drill-form>");
        if let Some(drill) = drill {
            let _ = write!(html, "<input type=hidden name=original value='{}'><input type=hidden name=revision value={}>",
                drill.at.format("%Y-%m-%dT%H:%M:%S"), drill.revision());
        }
        html.push_str("<div class=fields><label class=field>Drill type<select name=kind>");
        for (index, name) in crate::drills::TYPES.iter().enumerate() {
            let selected = if index == kind { " selected" } else { "" };
            let _ = write!(html, "<option value={index} data-message=\"{}\"{selected}>{name}</option>",
                escape(&crate::drills::default_message(self.preferences, index)));
        }
        let _ = write!(html, "</select></label><label class=field>Date<input type=date name=date min='{}' value='{}' required></label><label class=field>Time<input type=time name=time value='{}' required></label><label class=field>Alarm duration (seconds)<input type=number name=duration min=1 max=3600 value={seconds} required></label></div><label class=field>Spoken message<textarea name=spoken rows=2 maxlength={}>{}</textarea></label><label class=field>Extra message (optional)<textarea name=message rows=2 maxlength=1000>{}</textarea></label><button class=primary>Save drill</button></form>",
            self.now.format("%Y-%m-%d"), at.format("%Y-%m-%d"), at.format("%H:%M"),
            crate::drills::SPOKEN_LIMIT, escape(&spoken), escape(drill.map_or("", |drill| &drill.message)));
    }

    fn calendar(&self, html: &mut String) {
        let (rows, free_days) = self.schedule.calendar_text();
        html.push_str("<section class=card id=terms><details><summary>Term dates</summary><form method=post action=/terms class=editor><p>Leave both dates blank for unused terms.</p><div class=actions><button type=button data-fill-terms hidden>Fill dates automatically</button><span role=status data-term-fill-status></span></div>");
        html.push_str("<label>State or territory <select name=region>");
        for (i,(name,_)) in crate::victoria_terms::STATES.iter().enumerate(){
            let _=write!(html,"<option value='{i}' data-source='{}' {}>{name}</option>",crate::victoria_terms::url(i),if i==self.preferences.term_state{"selected"}else{""});
        }
        let _=write!(html,"</select></label> <a id=term-source target=_blank rel=noopener href='{}'>Official calendar</a><p>Dates refresh each January. Check local student-free days.</p>",crate::victoria_terms::url(self.preferences.term_state));
        for (i, (start, end)) in rows.iter().enumerate() {
            let _ = write!(html, "<fieldset><legend>Term {}</legend><div class=fields><label class=field>Start date<input type=date name=start{i} value='{}'></label><label class=field>End date<input type=date name=end{i} value='{}'></label></div></fieldset>", i+1, escape(start), escape(end));
        }
        let _ = write!(html, "<label class=field>Student-free dates (YYYY-MM-DD, separated by spaces)<textarea name=free rows=2 maxlength=2048>{}</textarea></label><button class=primary>Save term dates</button></form></details></section>", escape(&free_days));
    }
}

fn button(html: &mut String, action: &str, label: &str, class: &str, pressed: Option<bool>) {
    let pressed = pressed
        .map(|value| format!(" aria-pressed={value}"))
        .unwrap_or_default();
    let _ = write!(
        html,
        "<form method=post action=/{action}><button class='{class}'{pressed}>{}</button></form>",
        escape(label)
    );
}

fn bell_editor(
    html: &mut String,
    current: Option<(usize, &Bell)>,
    bell_sounds: &[std::path::PathBuf],
    music_files: &[std::path::PathBuf],
    has_bells: bool,
) {
    let (name, minute, days, sound, enabled) = current.map_or(
        ("", 540, schedule::WEEKDAYS, &Sound::BuiltIn(schedule::DEFAULT_SOUND), true),
        |(_, bell)| {
            (
                bell.name.as_str(),
                bell.minute,
                bell.days,
                &bell.sound,
                bell.enabled,
            )
        },
    );
    let _ = write!(html, "<form method=post action=/save-bell class=editor data-bell-editor><div class=fields><label class=field>Bell name<input name=name value=\"{}\" required maxlength=80></label><label class=field>Time (24-hour)<input name=time type=time step=60 value='{}' required></label></div><fieldset><legend>Scheduled days</legend><div class=checklist>", escape(name), schedule::time_text(minute));
    if let Some((index, bell)) = current {
        let _ = write!(
            html,
            "<input type=hidden name=index value={index}><input type=hidden name=token value={}>",
            bell_token(bell)
        );
    }
    for (i, day) in DAYS.iter().enumerate() {
        let checked = if days & (1 << i) != 0 { " checked" } else { "" };
        let _ = write!(
            html,
            "<label><input type=checkbox name=day value={i}{checked}>{day}</label>"
        );
    }
    html.push_str("</div></fieldset><label class=field>Bell sound<select name=sound>");
    for (i, label) in SOUNDS.iter().enumerate() {
        let selected = if *sound == Sound::BuiltIn(i as u8) {
            " selected"
        } else {
            ""
        };
        let _ = write!(html, "<option value={i}{selected}>{label}</option>");
    }
    let _ = write!(
        html,
        "<option value=none{}>No sound</option>",
        if *sound == Sound::Silent {
            " selected"
        } else {
            ""
        }
    );
    bell_file_options(html, sound, bell_sounds);
    if matches!(sound, Sound::File(path) if !bell_sounds.contains(path)) {
        let _ = write!(
            html,
            "<option value=existing selected>{}</option>",
            escape(sound.title())
        );
    }
    html.push_str("</select></label><div class=actions><button type=button data-add-bell-sound hidden>Add bell sound</button><input type=file data-bell-audio hidden aria-label='Browse for a bell sound' accept='audio/*,.mp3,.wav,.ogg,.opus,.flac,.m4a,.aac,.wma,.aiff'>");
    if has_bells {
        html.push_str("<button formaction=/set-all-bell-sounds formnovalidate title='Use the selected sound for every saved bell on every day'>Set for all bells</button>");
    }
    html.push_str("</div><p class=muted data-bell-sound-status role=status hidden></p>");
    before_music_fields(html, current.map(|(_, bell)| bell), music_files);
    let _ = write!(html, "<label class=checklist><input type=checkbox name=enabled value=1{}>Bell enabled</label><div class=actions><button class=primary>Save bell</button><button formaction=/test-bell formnovalidate>Test bell</button>", if enabled { " checked" } else { "" });
    if current.is_some() {
        html.push_str(
            "<button class=danger formaction=/delete-bell formnovalidate>Delete bell</button>",
        );
    }
    html.push_str("</div></form>");
}

fn before_music_fields(html: &mut String, bell: Option<&Bell>, files: &[std::path::PathBuf]) {
    use schedule::MusicSource;
    let music = bell.map(Bell::before_music).unwrap_or(schedule::BeforeMusic {
        minutes: 1,
        source: MusicSource::Off,
    });
    let selected_file = match &music.source {
        MusicSource::File(path) => Some(path),
        _ => None,
    };
    html.push_str("<fieldset data-before-music><legend>Music before the bell</legend><div class=fields><label class=field>Source<select name=music_source>");
    for (value, label) in [("off", "Off"), ("playlist", "Playlist"), ("file", "Specific file")] {
        let kind = match music.source {
            MusicSource::Off => "off",
            MusicSource::Playlist => "playlist",
            MusicSource::File(_) => "file",
        };
        let selected = if value == kind { " selected" } else { "" };
        let _ = write!(html, "<option value={value}{selected}>{label}</option>");
    }
    let _ = write!(html, "</select></label><label class=field data-music-minutes>Minutes before the bell<input type=number name=music_minutes min=1 max=120 value={}></label></div>", music.minutes);
    html.push_str("<div data-specific-music><label class=field>Music file<select name=music_file><option value=''>Choose audio</option>");
    for path in files {
        if let Some(name) = path.file_name().and_then(|name| name.to_str()) {
            let name = escape(name);
            let selected = if selected_file == Some(path) { " selected" } else { "" };
            let _ = write!(html, "<option value=\"file:{name}\"{selected}>{name}</option>");
        }
    }
    if let Some(path) = selected_file.filter(|path| !files.contains(path)) {
        let _ = write!(html, "<option value=existing selected>{}</option>",
            escape(&path.file_name().unwrap_or(path.as_os_str()).to_string_lossy()));
    }
    html.push_str("</select></label><button type=button data-add-before-music hidden>Browse</button><input type=file data-before-music-file hidden aria-label='Browse for music before the bell' accept='audio/*,.mp3,.wav,.ogg,.opus,.flac,.m4a,.aac,.wma,.aiff'><p class=muted data-before-music-status role=status hidden></p></div></fieldset>");
}

fn bell_file_options(html: &mut String, sound: &Sound, bell_sounds: &[std::path::PathBuf]) {
    for path in bell_sounds {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let selected = if matches!(sound, Sound::File(current) if current == path) {
            " selected"
        } else {
            ""
        };
        let name = escape(name);
        let _ = write!(html, "<option value=\"file:{name}\"{selected}>{name}</option>");
    }
}

pub fn bell_token(bell: &Bell) -> u64 {
    let mut hash = DefaultHasher::new();
    (
        &bell.name,
        bell.minute,
        bell.days,
        bell.enabled,
        &bell.music_fields,
    )
        .hash(&mut hash);
    match &bell.sound {
        Sound::BuiltIn(index) => index.hash(&mut hash),
        Sound::Silent => 255u8.hash(&mut hash),
        Sound::File(path) => path.hash(&mut hash),
    }
    hash.finish()
}

pub fn track_token(path: &Path) -> u64 {
    let mut hash = DefaultHasher::new();
    path.hash(&mut hash);
    hash.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashboard_renders_escaped_names_and_responsive_controls() {
        let mut schedule = Schedule::initial();
        schedule.bells[0].name = "<Morning & \"start\">".into();
        let mut preferences = Preferences::default();
        preferences.tracks.push("/example/A & B.mp3".into());
        preferences.announcements.push(crate::preferences::Announcement {
            label: "Assembly & support".into(),
            message: "Meet in the assembly area.".into(),
            voice: 0,
        });
        let mut dashboard = Dashboard {
            schedule: &schedule,
            melo_available: true,
            kokoro_available: true,
            kokoro_installing: false,
            kokoro_error: None,
            drills: &[],
            bell_sounds: &["/example/Bells/Chime & Ring.wav".into()],
            music_files: &["/example/Music/First & Second.mp3".into()],
            preferences: &preferences,
            now: Local::now(),
            ip: Some(Ipv4Addr::new(192, 0, 2, 25)),
            service: true,
            music: false,
            alarm: false,
            ringing: false,
            voice_preparing: None,
            status: None,
        };
        let view = dashboard.render();
        assert!(view.contains("action=/ring data-manual-bell"));
        dashboard.ringing = true;
        let ringing = dashboard.render();
        assert!(ringing.contains("action=/stop-ring data-manual-bell"));
        assert!(ringing.contains("Stop bell ringing"));
        assert!(view.contains("&lt;Morning &amp; &quot;start&quot;&gt;"));
        assert!(!view.contains("<Morning"));
        assert!(view.contains("width=device-width"));
        assert!(!view.contains("Browser access QR code"));
        assert!(view.contains("Local IP 192.0.2.25:8214"));
        assert!(view.contains("action=/stop-service"));
        assert!(view.contains("Fill dates automatically"));
        assert!(view.contains("<a href=/about>About</a>"));
        let about = about_page();
        assert!(about.contains("Wayne Gibcus - wayne@gibcus.net"));
        assert!(about.contains("PolyForm Noncommercial Licence 1.0.0"));
        assert!(view.contains("@media(max-width:43rem)"));
        assert!(view.contains("action=/save-bell"));
        assert!(view.contains("formaction=/set-all-bell-sounds"));
        assert!(view.contains("Add bell sound"));
        assert!(view.contains("action=/schedule-drill"));
        assert!(view.contains("MeloTTS Australian English"));
        assert!(view.contains("Kokoro Emma (British female)"));
        assert!(view.contains("Kokoro George (British male)"));
        assert_eq!(view.matches("LibriVox AU — Willow (female)").count(), preferences.announcements.len() + 1);
        assert!(view.contains("file:Chime &amp; Ring.wav"));
        assert!(view.contains("action=/remote-audio"));
        assert!(view.contains("A &amp; B.mp3"));
        assert!(view.contains("<button>Assembly &amp; support</button>"));
        assert!(view.contains("Add emergency button"));
        assert!(view.contains("Meet in the assembly area."));
        if let Some(path) = std::env::var_os("BELL_WEB_TEST_PREVIEW") {
            let html = view
                .replace("src=/icon.png", "src=icon.png")
                .replace("src=/dashboard.js", "src=dashboard.js");
            std::fs::write(path, html).unwrap();
        }
    }
}
