#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(target_os = "macos")]
mod apple_music;
#[cfg(target_os = "macos")]
mod audio_ui;
mod music;
#[cfg(target_os = "macos")]
mod native_audio;
#[cfg(target_os = "macos")]
mod playback;
#[cfg(target_os = "macos")]
mod playlist;
mod schedule;
mod storage;
#[cfg(any(target_os = "macos", windows))]
mod web;
#[cfg(any(target_os = "macos", windows))]
mod web_password;
#[cfg(target_os = "macos")]
mod sleep_prevention;
#[cfg(target_os = "macos")]
mod streaming;

use eframe::egui::{
    self, Align, Align2, Color32, Context, Frame, Layout, Margin, Rect, RichText, Sense, Stroke,
    Ui, Vec2,
};
use music::{Settings, Slot};
use schedule::{Bell, Clock, Sound, DAYS, SHORT_DAY, SOUNDS};
#[cfg(not(target_os = "macos"))]
use std::sync::mpsc;
use std::{path::PathBuf, time::Duration};

const PAPER: Color32 = Color32::from_rgb(245, 244, 237);
const WHITE: Color32 = Color32::from_rgb(255, 254, 249);
const INK: Color32 = Color32::from_rgb(30, 43, 39);
const MUTED: Color32 = Color32::from_rgb(82, 99, 92);
const LINE: Color32 = Color32::from_rgb(224, 226, 214);
const GREEN: Color32 = Color32::from_rgb(26, 60, 50);
const MINT: Color32 = Color32::from_rgb(217, 235, 217);
const PEACH: Color32 = Color32::from_rgb(249, 218, 185);

fn main() -> eframe::Result {
    let mut args = std::env::args_os().skip(1);
    let screenshot = match args.next() {
        None => None,
        Some(flag) if flag == "--screenshot" => match args.next() {
            Some(path) if args.next().is_none() => Some(PathBuf::from(path)),
            _ => usage(),
        },
        _ => usage(),
    };
    let icon = std::sync::Arc::new(
        eframe::icon_data::from_png_bytes(include_bytes!("../assets/timer.png"))
            .expect("embedded timer icon should be a valid PNG"),
    );
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 756.0])
            .with_min_inner_size([850.0, 660.0])
            .with_icon(icon.clone()),
        ..Default::default()
    };
    if screenshot.is_some() {
        options.viewport = options.viewport.with_active(false);
        #[cfg(target_os = "windows")]
        {
            options.viewport = options
                .viewport
                .with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
        #[cfg(target_os = "macos")]
        {
            use winit::platform::macos::EventLoopBuilderExtMacOS;
            options.event_loop_builder = Some(Box::new(|builder| {
                builder.with_activate_ignoring_other_apps(false);
            }));
        }
    }
    #[cfg(target_os = "macos")]
    let _sleep_assertion = if screenshot.is_none() {
        sleep_prevention::SleepAssertion::acquire()
            .map_err(|status| {
                eprintln!("Could not prevent idle sleep (macOS error {status:#x}).");
            })
            .ok()
    } else {
        None
    };

    eframe::run_native(
        "Bell Scheduler",
        options,
        Box::new(move |cc| {
            let data = storage::schedule_path(screenshot.is_none())?;
            Ok(Box::new(Desk::new(cc, screenshot, &icon, data)))
        }),
    )
}

fn usage() -> ! {
    eprintln!("Usage: bell-scheduler [--screenshot <file.png>]");
    std::process::exit(2);
}

struct Editor {
    index: Option<usize>,
    name: String,
    time: String,
    days: u8,
    sound: Sound,
    error: Option<&'static str>,
    before: Slot,
    #[cfg(target_os = "macos")]
    duration: String,
    #[cfg(target_os = "macos")]
    picker: Option<audio_ui::Picker>,
    #[cfg(target_os = "macos")]
    chime_picker: Option<audio_ui::Picker>,
    #[cfg(target_os = "macos")]
    audio_error: Option<String>,
}

impl Editor {
    fn new(index: Option<usize>, bell: Option<&Bell>) -> Self {
        let before = bell.map_or_else(Slot::default, |b| b.before.clone());
        Self {
            index,
            name: bell.map_or(String::new(), |b| b.name.clone()),
            time: bell.map_or_else(|| "09:00".into(), |b| schedule::time_text(b.minute)),
            days: bell.map_or(31, |b| b.days),
            sound: bell.map_or(Sound::BuiltIn(0), |b| b.sound.clone()),
            error: None,
            #[cfg(target_os = "macos")]
            duration: before.minutes.to_string(),
            before,
            #[cfg(target_os = "macos")]
            picker: None,
            #[cfg(target_os = "macos")]
            chime_picker: None,
            #[cfg(target_os = "macos")]
            audio_error: None,
        }
    }
}

struct Desk {
    #[cfg(any(target_os = "macos", windows))]
    browser: web::Browser,
    timer_icon: egui::TextureHandle,
    bells: Vec<Bell>,
    armed: bool,
    day: Option<usize>,
    editor: Option<Editor>,
    delete: Option<usize>,
    notice: Option<(String, bool)>,
    data: PathBuf,
    capture: Option<PathBuf>,
    frames: usize,
    ringer: schedule::Ringer,
    settings: Settings,
    #[cfg(target_os = "macos")]
    playback: playback::Playback,
    #[cfg(target_os = "macos")]
    show_audio_settings: bool,
    #[cfg(target_os = "macos")]
    playlist_picker: Option<audio_ui::Picker>,
    #[cfg(target_os = "macos")]
    apple_library: Option<apple_music::Library>,
    #[cfg(target_os = "macos")]
    apple_playlists: Option<Vec<music::ApplePlaylist>>,
    #[cfg(target_os = "macos")]
    alarm_picker: Option<audio_ui::Picker>,
    #[cfg(target_os = "macos")]
    settings_error: Option<String>,
    #[cfg(not(target_os = "macos"))]
    audio_tx: mpsc::Sender<String>,
    #[cfg(not(target_os = "macos"))]
    audio_rx: mpsc::Receiver<String>,
}

impl Desk {
    fn new(
        cc: &eframe::CreationContext<'_>,
        capture: Option<PathBuf>,
        icon: &egui::IconData,
        data: PathBuf,
    ) -> Self {
        let mut style = egui::Style::default();
        style.visuals = egui::Visuals::light();
        style.visuals.override_text_color = Some(INK);
        style.visuals.widgets.inactive.bg_fill = PAPER;
        style.visuals.widgets.hovered.bg_fill = MINT;
        style.visuals.widgets.active.bg_fill = MINT;
        style.visuals.selection.bg_fill = MINT;
        style.visuals.window_fill = WHITE;
        style.spacing.item_spacing = egui::vec2(8.0, 9.0);
        style.spacing.button_padding = egui::vec2(12.0, 7.0);
        cc.egui_ctx.set_style(style);
        let timer_icon = cc.egui_ctx.load_texture(
            "timer icon",
            egui::ColorImage::from_rgba_unmultiplied(
                [icon.width as usize, icon.height as usize],
                &icon.rgba,
            ),
            egui::TextureOptions::LINEAR,
        );
        #[cfg(not(target_os = "macos"))]
        let (audio_tx, audio_rx) = mpsc::channel();
        let mut notice = None;
        let (armed, mut bells, settings) = match schedule::load(&data) {
            Ok(saved) => saved,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                (true, schedule::examples(), Settings::default())
            }
            Err(e) => {
                notice = Some((format!("Could not load your schedule. {e}"), true));
                (false, Vec::new(), Settings::default())
            }
        };
        bells.sort_by_key(|b| b.minute);
        #[cfg(target_os = "macos")]
        let playback = playback::Playback::new(settings.position.clone(), &data);
        Self {
            #[cfg(any(target_os = "macos", windows))]
            browser: web::Browser::default(),
            timer_icon,
            bells,
            armed,
            day: None,
            editor: None,
            delete: None,
            notice,
            data,
            capture,
            frames: 0,
            ringer: Default::default(),
            #[cfg(target_os = "macos")]
            playback,
            settings,
            #[cfg(target_os = "macos")]
            show_audio_settings: false,
            #[cfg(target_os = "macos")]
            playlist_picker: None,
            #[cfg(target_os = "macos")]
            apple_library: None,
            #[cfg(target_os = "macos")]
            apple_playlists: None,
            #[cfg(target_os = "macos")]
            alarm_picker: None,
            #[cfg(target_os = "macos")]
            settings_error: None,
            #[cfg(not(target_os = "macos"))]
            audio_tx,
            #[cfg(not(target_os = "macos"))]
            audio_rx,
        }
    }

    #[cfg(target_os = "macos")]
    fn save_playlist_position(&mut self) {
        if self.settings.position != self.playback.playlist_position {
            self.settings.position = self.playback.playlist_position.clone();
            self.persist();
        }
    }

    fn persist(&mut self) {
        #[cfg(any(target_os = "macos", windows))]
        self.browser.changed();
        if let Err(e) = schedule::save(&self.data, self.armed, &self.bells, &self.settings) {
            self.notice = Some((format!("Could not save your schedule. {e}"), true));
        }
    }

    fn preview(&mut self, sound: Sound) {
        let name = sound.name().into_owned();
        #[cfg(target_os = "macos")]
        self.playback.preview(sound);
        #[cfg(not(target_os = "macos"))]
        schedule::play(vec![sound], self.audio_tx.clone());
        self.notice = Some((format!("Playing {name}"), false));
    }

    fn dashboard(&mut self, ui: &mut Ui, now: Clock) {
        ui.horizontal(|ui| {
            ui.image((self.timer_icon.id(), egui::vec2(37.0, 37.0)));
            ui.label(label("Bell Scheduler", 18.0, INK).strong());
            #[cfg(any(target_os = "macos", windows))]
            self.browser_button(ui);
            #[cfg(target_os = "macos")]
            if ui.button("Audio settings").clicked() {
                self.show_audio_settings = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    label(
                        format!(
                            "{}  {}:{:02}",
                            DAYS[now.scheduled_day(0)],
                            schedule::time_text(now.minute),
                            now.second
                        ),
                        13.0,
                        MUTED,
                    )
                    .monospace(),
                );
                ui.label(label("LOCAL TIME", 11.0, MUTED).strong());
            });
        });
        #[cfg(target_os = "macos")]
        ui.vertical(|ui| {
            ui.horizontal_wrapped(|ui| self.emergency_controls(ui));
            ui.horizontal_wrapped(|ui| {
                ui.label(label("Emergency announcements", 12.0, MUTED).strong());
                for response in [
                    "On-site evacuation",
                    "Off-site evacuation",
                    "Shelter-in-place",
                    "Lock-down",
                    "Lock-out",
                ] {
                    if ui
                        .add(button(response, PEACH, INK))
                        .on_hover_text("Fill in the announcement for review before playing")
                        .clicked()
                    {
                        self.settings.message =
                            format!("{response}. Please follow staff instructions.");
                        self.persist();
                    }
                }
            });
        });
        ui.add_space(21.0);
        ui.add_enabled_ui(self.editor.is_none() && self.delete.is_none(), |ui| {
            let width = ui.available_width();
            let side_width = 274.0;
            let height = ui.available_height();
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(width - side_width - 22.0, height),
                    Layout::top_down(Align::Min),
                    |ui| {
                        self.schedule_panel(ui, now);
                    },
                );
                ui.add_space(14.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(side_width, height),
                    Layout::top_down(Align::Min),
                    |ui| {
                        self.sidebar(ui, now);
                    },
                );
            });
        });
    }

    #[cfg(target_os = "macos")]
    fn emergency_controls(&mut self, ui: &mut Ui) {
        let red = Color32::from_rgb(155, 48, 30);
        let alarm = if self.playback.alarm_on() {
            "Stop alarm"
        } else {
            "Emergency alarm"
        };
        if ui.add(button(alarm, red, WHITE)).clicked() {
            if let Err(error) = self
                .playback
                .toggle_alarm(self.settings.alarm_file.as_deref())
            {
                self.notice = Some((error, true));
            }
        }
        if ui
            .add(
                egui::TextEdit::singleline(&mut self.settings.message)
                    .hint_text("Enter emergency message")
                    .desired_width((ui.available_width() - 270.0).clamp(230.0, 480.0))
                    .char_limit(2000),
            )
            .on_hover_text("Announcement to read aloud")
            .changed()
        {
            self.persist();
        }
        let message = if self.playback.speaking() {
            "Stop message"
        } else {
            "Play emergency message"
        };
        if ui
            .add_enabled(
                self.playback.speaking() || !self.settings.message.trim().is_empty(),
                button(message, PEACH, INK),
            )
            .on_disabled_hover_text("Enter an emergency message to play it.")
            .clicked()
        {
            if let Err(error) = self.playback.toggle_message(&self.settings.message) {
                self.notice = Some((error, true));
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn audio_settings(&mut self, ctx: &Context) {
        let mut changed = false;
        if let Some(result) = self
            .alarm_picker
            .as_ref()
            .and_then(audio_ui::Picker::result)
        {
            self.alarm_picker = None;
            match result {
                Ok(Some(path)) => {
                    self.settings.alarm_file = Some(path);
                    self.settings_error = None;
                    changed = true;
                }
                Ok(None) => {}
                Err(message) => self.settings_error = Some(message),
            }
        }
        if let Some(result) = self
            .playlist_picker
            .as_ref()
            .and_then(audio_ui::Picker::result)
        {
            self.playlist_picker = None;
            match result {
                Ok(Some(path)) => {
                    self.settings.playlist.push(path);
                    self.settings_error = None;
                    changed = true;
                }
                Ok(None) => {}
                Err(message) => self.settings_error = Some(message),
            }
        }
        if let Some(library) = &self.apple_library {
            match library.try_recv() {
                Ok(Ok(playlists)) => {
                    self.apple_playlists = Some(playlists);
                    self.apple_library = None;
                }
                Ok(Err(error)) => {
                    self.settings_error = Some(error);
                    self.apple_library = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.settings_error = Some("Could not load playlists from Music.".into());
                    self.apple_library = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        let picker_available = self.alarm_picker.is_none() && self.playlist_picker.is_none();
        egui::Window::new("Audio settings")
            .vscroll(true)
            .open(&mut self.show_audio_settings)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .collapsible(false)
            .resizable(false)
            .frame(card(WHITE, 16).stroke(Stroke::new(1.0_f32, LINE)))
            .show(ctx, |ui| {
                ui.set_width(508.0);
                card(PAPER, 14).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(label("Emergency alarm sound", 17.0, INK).strong());
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                picker_available,
                                button("Choose alarm file…", GREEN, WHITE),
                            )
                            .clicked()
                        {
                            self.alarm_picker = Some(audio_ui::Picker::start(false));
                        }
                        if ui
                            .add_enabled(
                                picker_available && self.settings.alarm_file.is_some(),
                                egui::Button::new("Use built-in alarm"),
                            )
                            .clicked()
                        {
                            self.settings.alarm_file = None;
                            self.settings_error = None;
                            changed = true;
                        }
                    });
                    if let Some(path) = &self.settings.alarm_file {
                        let name = path
                            .file_name()
                            .unwrap_or(path.as_os_str())
                            .to_string_lossy();
                        ui.add(egui::Label::new(name).truncate())
                            .on_hover_text(path.display().to_string());
                    } else {
                        ui.label("Built-in alarm");
                    }
                });
                ui.add_space(8.0);
                card(PAPER, 14).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(label("Playlist", 17.0, INK).strong());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add_enabled(
                                    picker_available,
                                    button("Add audio file…", GREEN, WHITE),
                                )
                                .clicked()
                            {
                                self.playlist_picker = Some(audio_ui::Picker::start(false));
                            }
                        });
                    });
                    ui.label(label(
                        "For manual playback or music before a bell.",
                        13.0,
                        MUTED,
                    ));
                    if self.settings.playlist.is_empty() {
                        ui.label(label("No tracks added yet.", 13.0, MUTED));
                    } else {
                        ui.label(label("Drag file names to change the play order.", 13.0, INK));
                    }
                    let mut reorder = None;
                    let mut remove = None;
                    egui::ScrollArea::vertical()
                        .max_height(166.0)
                        .show(ui, |ui| {
                            for (index, path) in self.settings.playlist.iter().enumerate() {
                                let (_, dropped) = ui
                                    .push_id(index, |ui| {
                                        ui.visuals_mut().widgets.inactive.bg_stroke =
                                            Stroke::new(1.0_f32, LINE);
                                        ui.dnd_drop_zone::<usize, _>(card(WHITE, 6), |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                let name = path
                                                    .file_name()
                                                    .unwrap_or(path.as_os_str())
                                                    .to_string_lossy();
                                                let remove_width = ui.fonts(|fonts| {
                                                    fonts
                                                        .layout_no_wrap(
                                                            "Remove".into(),
                                                            egui::TextStyle::Button
                                                                .resolve(ui.style()),
                                                            INK,
                                                        )
                                                        .size()
                                                        .x
                                                }) + 2.0
                                                    * ui.spacing().button_padding.x;
                                                let name_width = (ui.available_width()
                                                    - remove_width
                                                    - ui.spacing().item_spacing.x)
                                                    .max(0.0);
                                                let drag = ui
                                                    .scope(|ui| {
                                                        ui.set_max_width(name_width);
                                                        ui.add(
                                                            egui::Label::new(name)
                                                                .selectable(false)
                                                                .truncate()
                                                                .sense(Sense::drag()),
                                                        )
                                                    })
                                                    .inner
                                                    .on_hover_cursor(egui::CursorIcon::Grab)
                                                    .on_hover_text(format!(
                                                        "Drag to reorder\n{}",
                                                        path.display()
                                                    ));
                                                drag.dnd_set_drag_payload(index);
                                                if ui.button("Remove").clicked() {
                                                    remove = Some(index);
                                                }
                                            });
                                        })
                                    })
                                    .inner;
                                if let Some(from) = dropped.filter(|from| **from != index) {
                                    reorder = Some((*from, index));
                                }
                            }
                        });
                    if let Some(index) = remove {
                        self.settings.playlist.remove(index);
                        changed = true;
                    } else if let Some((from, to)) = reorder {
                        let track = self.settings.playlist.remove(from);
                        self.settings.playlist.insert(to, track);
                        changed = true;
                    }
                });
                ui.add_space(8.0);
                card(PAPER, 14).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(label("Streaming services", 17.0, INK).strong());
                    ui.label("Sign in to your service in Google Chrome. In Chrome, turn on View → Developer → Allow JavaScript from Apple Events, then test a playlist from its bell settings.");
                    ui.horizontal_wrapped(|ui| {
                        for service in music::StreamingService::ALL {
                            let name = service.name();
                            if ui.button(format!("Sign in to {name}")).clicked() {
                                self.settings_error = streaming::sign_in(service)
                                    .err()
                                    .map(|error| format!("Could not open {name}. {error}"));
                            }
                        }
                    });
                    ui.separator();
                    ui.label(label("Apple Music", 15.0, INK).strong());
                    ui.label("In Music, choose Account → Sign In and turn on Sync Library in Music settings.");
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Open Music to sign in").clicked() {
                            self.settings_error = apple_music::open_sign_in().err();
                        }
                        if ui.add_enabled(self.apple_library.is_none(), egui::Button::new("Load playlists")).clicked() {
                            self.settings_error = None;
                            self.apple_library = Some(apple_music::load_library(ctx.clone()));
                        }
                    });
                    if self.apple_library.is_some() {
                        ui.label("Loading playlists…");
                    } else if self.apple_playlists.as_ref().is_some_and(Vec::is_empty) {
                        ui.label("No playlists found. Add a playlist to your library in Music and load playlists again.");
                    }
                    let selected = self.settings.apple_playlist.clone();
                    egui::ComboBox::from_id_salt("apple-playlist")
                        .selected_text(selected.as_ref().map_or("Choose a playlist", |playlist| &playlist.name))
                        .show_ui(ui, |ui| {
                            if ui.selectable_label(selected.is_none(), "None").clicked() {
                                self.settings.apple_playlist = None;
                                changed = true;
                                return;
                            }
                            if let Some(playlists) = &self.apple_playlists {
                                for playlist in playlists {
                                    if ui.selectable_label(selected.as_ref().is_some_and(|current| current.id == playlist.id), &playlist.name).clicked() {
                                        self.settings.apple_playlist = Some(playlist.clone());
                                        changed = true;
                                        break;
                                    }
                                }
                            }
                        });
                    ui.label("Used for manual playback and for bells set to Apple Music.");
                });
                if let Some(error) = &self.settings_error {
                    ui.colored_label(Color32::from_rgb(155, 48, 30), error);
                }
            });
        if changed {
            self.persist();
        }
    }

    fn sidebar(&mut self, ui: &mut Ui, now: Clock) {
        card(GREEN, 21).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(label("NEXT BELL", 12.0, MINT).strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(34.0, 34.0), Sense::hover());
                    ui.painter()
                        .circle_filled(rect.center(), 17.0, Color32::from_rgb(49, 82, 68));
                    bell_icon(ui, rect.center(), 16.0, MINT);
                });
            });
            ui.add_space(9.0);
            match schedule::next_bell(&self.bells, now, |_, _| false) {
                Some((bell, offset)) => {
                    ui.label(label(schedule::time_text(bell.minute), 51.0, WHITE).strong());
                    ui.label(label(now.date_text(offset), 15.0, MINT));
                    ui.label(label(&bell.name, 17.0, WHITE).strong());
                    let day = match offset {
                        0 => "Today",
                        1 => "Tomorrow",
                        7 => "Next week",
                        _ => DAYS[(now.day + offset) % 7],
                    };
                    ui.label(label(
                        format!("{day}  ·  {}", bell.sound.name()),
                        13.0,
                        MINT,
                    ));
                }
                None => {
                    ui.label(
                        label(
                            if self.armed {
                                "No bells queued"
                            } else {
                                "Paused"
                            },
                            29.0,
                            WHITE,
                        )
                        .strong(),
                    );
                    ui.label(label(
                        if self.armed {
                            "Add or enable a bell to schedule it."
                        } else {
                            "Resume to ring scheduled bells."
                        },
                        14.0,
                        MINT,
                    ));
                    ui.add_space(24.0);
                }
            }
        });
        ui.add_space(8.0);
        card(WHITE, 19)
            .stroke(Stroke::new(1.0_f32, LINE))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(label("Scheduler", 18.0, INK).strong());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let state = if self.armed { "Active" } else { "Paused" };
                        chip(ui, state, if self.armed { MINT } else { PEACH });
                    });
                });
                ui.label(label(
                    "Keep this window open to ring scheduled bells.",
                    13.0,
                    MUTED,
                ));
                ui.add_space(5.0);
                if ui
                    .add_sized(
                        [ui.available_width(), 36.0],
                        button(
                            if self.armed {
                                "Pause schedule"
                            } else {
                                "Resume schedule"
                            },
                            PAPER,
                            INK,
                        ),
                    )
                    .clicked()
                {
                    self.armed = !self.armed;
                    #[cfg(target_os = "macos")]
                    if !self.armed {
                        self.playback.pause();
                    }
                    self.persist();
                }
            });
        ui.add_space(8.0);
        card(PEACH, 19).show(ui, |ui| {
            ui.set_width(ui.available_width());
            #[cfg(target_os = "macos")]
            let bell_available = !self.playback.alarm_on() && !self.playback.speaking();
            #[cfg(not(target_os = "macos"))]
            let bell_available = true;
            if ui
                .add_enabled(
                    bell_available,
                    button("Ring bell now", WHITE, INK)
                        .min_size(egui::vec2(ui.available_width(), 36.0)),
                )
                .clicked()
            {
                self.preview(Sound::BuiltIn(0));
            }
            #[cfg(target_os = "macos")]
            {
                let playing = self.playback.manual_music_on();
                let (title, fill) = if playing {
                    ("Stop manual music", MINT)
                } else if self.settings.apple_playlist.is_some() {
                    ("Play Apple Music", WHITE)
                } else {
                    ("Play manual music", WHITE)
                };
                if ui
                    .add_enabled(
                        playing || self.settings.apple_playlist.is_some() || !self.settings.playlist.is_empty(),
                        button(title, fill, INK).min_size(egui::vec2(ui.available_width(), 36.0)),
                    )
                    .on_disabled_hover_text("Add audio files or select an Apple Music playlist in Audio settings.")
                    .clicked()
                {
                    self.playback.toggle_manual_music();
                }
            }
        });
        if let Some((notice, error)) = &self.notice {
            ui.add_space(3.0);
            ui.label(label(
                notice,
                13.0,
                if *error {
                    Color32::from_rgb(155, 48, 30)
                } else {
                    MUTED
                },
            ));
        }
    }

    fn schedule_panel(&mut self, ui: &mut Ui, now: Clock) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(label("Weekly schedule", 37.0, INK).strong());
                ui.label(label("Set the times your bells should ring.", 15.0, MUTED));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_sized([109.0, 41.0], button("+  Add bell", GREEN, WHITE))
                    .clicked()
                {
                    let mut editor = Editor::new(None, None);
                    if self.day == Some(SHORT_DAY) {
                        editor.days = 1 << SHORT_DAY;
                    }
                    self.editor = Some(editor);
                }
            });
        });
        ui.add_space(18.0);
        ui.horizontal_wrapped(|ui| {
            for (index, day) in std::iter::once("All days").chain(DAYS).enumerate() {
                let filter = index.checked_sub(1);
                let selected = self.day == filter;
                if ui
                    .add(button(
                        day,
                        if selected { MINT } else { WHITE },
                        if selected { GREEN } else { MUTED },
                    ))
                    .clicked()
                {
                    self.day = filter;
                }
            }
        });
        ui.add_space(9.0);
        if self.day == Some(SHORT_DAY) || now.short_day {
            let mut active = now.short_day;
            if ui.checkbox(&mut active, "Use Short Day today").changed() {
                self.settings.short_day_date = active.then_some(now.date);
                self.persist();
            }
            ui.label(
                "Uses the Short Day schedule in place of today's regular bells until midnight.",
            );
        }
        let visible: Vec<_> = self
            .bells
            .iter()
            .enumerate()
            .filter(|(_, b)| self.day.is_none_or(|d| b.days & (1 << d) != 0))
            .map(|(i, _)| i)
            .collect();
        card(WHITE, 0)
            .stroke(Stroke::new(1.0_f32, LINE))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                Frame::new()
                    .fill(Color32::from_rgb(235, 237, 227))
                    .inner_margin(Margin::symmetric(17, 12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.add_sized(
                                [81.0, 17.0],
                                egui::Label::new(label("TIME", 11.0, MUTED).strong())
                                    .halign(Align::Min),
                            );
                            ui.label(label("BELL / REPEAT", 11.0, MUTED).strong());
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.add_space(7.0);
                                ui.label(label("STATUS", 11.0, MUTED).strong());
                            });
                        });
                    });
                if visible.is_empty() {
                    Frame::new().inner_margin(Margin::same(20)).show(ui, |ui| {
                        ui.label(label("No bells scheduled", 18.0, INK).strong());
                        ui.label(label("Choose Add bell to set a time.", 14.0, MUTED));
                    });
                }
                let mut changed = false;
                egui::ScrollArea::vertical()
                    .id_salt("bell-list")
                    .max_height((ui.available_height() - 37.0).max(110.0))
                    .show(ui, |ui| {
                        for (row, index) in visible.iter().copied().enumerate() {
                            if row > 0 {
                                let (line, _) = ui.allocate_exact_size(
                                    egui::vec2(ui.available_width(), 1.0),
                                    Sense::hover(),
                                );
                                ui.painter().rect_filled(line, 0, LINE);
                            }
                            let bell = &mut self.bells[index];
                            Frame::new()
                                .inner_margin(Margin::symmetric(17, 9))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.add_sized(
                                            [81.0, 49.0],
                                            egui::Label::new(
                                                label(schedule::time_text(bell.minute), 22.0, INK)
                                                    .strong()
                                                    .monospace(),
                                            )
                                            .halign(Align::Min),
                                        );
                                        ui.vertical(|ui| {
                                            ui.set_max_width(
                                                (ui.available_width() - 150.0).max(100.0),
                                            );
                                            ui.add(
                                                egui::Label::new(
                                                    label(&bell.name, 16.0, INK).strong(),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_text(&bell.name);
                                            ui.add(
                                                egui::Label::new(label(
                                                    format!(
                                                        "{}  ·  {}",
                                                        schedule::days_text(bell.days),
                                                        bell.sound.name()
                                                    ),
                                                    12.0,
                                                    MUTED,
                                                ))
                                                .truncate(),
                                            );
                                        });
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if toggle(ui, &mut bell.enabled) {
                                                    changed = true;
                                                }
                                                if ui.add(button("Edit", PAPER, INK)).clicked() {
                                                    self.editor =
                                                        Some(Editor::new(Some(index), Some(bell)));
                                                }
                                            },
                                        );
                                    });
                                });
                        }
                    });
                if changed {
                    self.persist();
                }
            });
        ui.add_space(6.0);
        let count = visible.len();
        ui.label(label(
            format!(
                "{count} {}  ·  Times use a 24-hour clock",
                if count == 1 { "bell" } else { "bells" }
            ),
            13.0,
            MUTED,
        ));
    }

    fn dialogs(&mut self, ctx: &Context) {
        if let Some(mut editor) = self.editor.take() {
            #[cfg(target_os = "macos")]
            if let Some(result) = editor
                .chime_picker
                .as_ref()
                .and_then(audio_ui::Picker::result)
            {
                editor.chime_picker = None;
                match result {
                    Ok(Some(path)) => {
                        editor.sound = Sound::File(path);
                        editor.audio_error = None;
                    }
                    Ok(None) => {}
                    Err(error) => editor.audio_error = Some(error),
                }
            }
            let mut open = true;
            let mut save = false;
            let mut cancel = false;
            let mut remove = false;
            egui::Window::new(if editor.index.is_some() {
                "Edit bell"
            } else {
                "Add bell"
            })
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .collapsible(false)
            .resizable(false)
            .default_width(380.0)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label("Bell name");
                ui.add(
                    egui::TextEdit::singleline(&mut editor.name)
                        .hint_text("e.g. Morning start")
                        .desired_width(380.0)
                        .char_limit(80),
                );
                let time_label = ui.label("Time (24-hour)");
                ui.add(
                    egui::TextEdit::singleline(&mut editor.time)
                        .hint_text("HH:MM")
                        .desired_width(100.0),
                )
                .labelled_by(time_label.id);
                if schedule::parse_time(&editor.time).is_none() {
                    ui.colored_label(Color32::from_rgb(155, 48, 30), schedule::TIME_ERROR);
                }
                ui.label("Scheduled days");
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().button_padding.x = 7.0;
                    for (i, day) in DAYS.iter().enumerate() {
                        let bit = 1 << i;
                        if ui
                            .add(button(
                                day,
                                if editor.days & bit != 0 { MINT } else { PAPER },
                                INK,
                            ))
                            .clicked()
                        {
                            editor.days ^= bit;
                        }
                    }
                });
                ui.label("Sound");
                ui.horizontal(|ui| {
                    let ready = true;
                    #[cfg(target_os = "macos")]
                    let ready = ready && editor.chime_picker.is_none() && editor.picker.is_none();
                    ui.add_enabled_ui(ready, |ui| {
                        egui::ComboBox::from_id_salt("sound")
                            .selected_text(match &editor.sound {
                                Sound::File(_) => "Custom audio file".into(),
                                sound => sound.name(),
                            })
                            .show_ui(ui, |ui| {
                                let sounds = (0..SOUNDS.len())
                                    .map(Sound::BuiltIn)
                                    .chain([Sound::Silent]);
                                for sound in sounds {
                                    let name = sound.name().into_owned();
                                    if ui
                                        .selectable_value(
                                            &mut editor.sound,
                                            sound,
                                            name,
                                        )
                                        .clicked()
                                    {
                                        #[cfg(target_os = "macos")]
                                        {
                                            editor.audio_error = None;
                                        }
                                    }
                                }
                                #[cfg(target_os = "macos")]
                                if ui.button("Choose audio file…").clicked() {
                                    editor.chime_picker = Some(audio_ui::Picker::start(false));
                                    ui.close_menu();
                                }
                            });
                    });
                });
                if let Sound::File(path) = &editor.sound {
                    ui.add(egui::Label::new(editor.sound.name()).truncate())
                        .on_hover_text(path.display().to_string());
                }
                #[cfg(target_os = "macos")]
                egui::ScrollArea::vertical()
                    .id_salt("bell-music")
                    .max_height(230.0)
                    .show(ui, |ui| {
                        ui.add_enabled_ui(editor.chime_picker.is_none(), |ui| {
                            audio_ui::slot(
                                ui,
                                "Music before bell",
                                &mut editor.before,
                                &mut editor.duration,
                                &mut editor.picker,
                                &mut editor.audio_error,
                            );
                        });
                        if let Some(error) = &editor.audio_error {
                            ui.colored_label(Color32::from_rgb(155, 48, 30), error);
                        }
                    });
                if let Some(error) = editor.error {
                    ui.colored_label(Color32::from_rgb(155, 48, 30), error);
                }
                ui.add_space(7.0);
                ui.horizontal(|ui| {
                    if editor.index.is_some() {
                        remove = ui.button("Delete bell").clicked();
                    }
                    #[cfg(target_os = "macos")]
                    {
                        let testing = self.playback.testing_music();
                        let available = editor.before.source != music::Source::Off
                            && editor.picker.is_none()
                            && editor.chime_picker.is_none()
                            && !self.playback.alarm_on()
                            && !self.playback.speaking();
                        if ui
                            .add_enabled(
                                testing || available,
                                egui::Button::new(if testing { "Stop test" } else { "Test music" }),
                            )
                            .on_disabled_hover_text("Choose a Music before bell source to test.")
                            .clicked()
                        {
                            editor.audio_error = None;
                            if testing {
                                self.playback.stop_music_test();
                            } else {
                                self.playback.test_music(editor.before.clone());
                            }
                        }
                    }
                    #[cfg(not(target_os = "macos"))]
                    if ui
                        .add_enabled(editor.sound != Sound::Silent, egui::Button::new("Test bell"))
                        .clicked()
                    {
                        self.preview(editor.sound.clone());
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let ready = true;
                        #[cfg(target_os = "macos")]
                        let ready =
                            ready && editor.picker.is_none() && editor.chime_picker.is_none();
                        save = ui
                            .add_enabled(ready, button("Save bell", GREEN, WHITE))
                            .clicked();
                        cancel = ui.button("Cancel").clicked();
                    });
                });
            });
            if remove {
                #[cfg(target_os = "macos")]
                self.playback.stop_music_test();
                self.delete = editor.index;
            } else if open && !cancel {
                if save {
                    let name = editor.name.trim();
                    let minute = schedule::parse_time(&editor.time);
                    editor.error = if name.is_empty() {
                        Some("Enter a bell name.")
                    } else if editor.days == 0 {
                        Some("Select at least one day.")
                    } else {
                        None
                    };
                    #[cfg(target_os = "macos")]
                    if let music::Source::Streaming(service, link) = &mut editor.before.source {
                        match service.link(link) {
                            Some(url) => *link = url.into(),
                            None => editor.error = Some(music::StreamingService::LINK_ERROR),
                        }
                    }
                    #[cfg(target_os = "macos")]
                    let duration = music::parse_duration(&editor.duration);
                    #[cfg(not(target_os = "macos"))]
                    let duration = Some(editor.before.minutes);
                    if let (Some(minute), Some(duration), None) = (minute, duration, editor.error) {
                        let enabled = editor.index.is_none_or(|i| self.bells[i].enabled);
                        let bell = Bell {
                            name: name.into(),
                            minute,
                            days: editor.days,
                            sound: editor.sound.clone(),
                            enabled,
                            before: Slot {
                                minutes: duration,
                                source: editor.before.source.clone(),
                            },
                        };
                        if let Some(i) = editor.index {
                            self.bells[i] = bell;
                        } else {
                            self.bells.push(bell);
                        }
                        self.bells.sort_by_key(|b| b.minute);
                        if self.day.is_some_and(|d| editor.days & (1 << d) == 0) {
                            self.day = None;
                        }
                        self.persist();
                        #[cfg(target_os = "macos")]
                        self.playback.stop_music_test();
                        return;
                    }
                }
                self.editor = Some(editor);
            } else {
                #[cfg(target_os = "macos")]
                self.playback.stop_music_test();
            }
        }
        if let Some(index) = self.delete {
            let mut open = true;
            let mut cancel = false;
            let mut confirm = false;
            egui::Window::new("Delete bell?")
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .collapsible(false)
                .resizable(false)
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.label(format!(
                        "Remove {} from the schedule?",
                        self.bells[index].name
                    ));
                    ui.horizontal(|ui| {
                        cancel = ui.button("Cancel").clicked();
                        confirm = ui.add(button("Delete bell", PEACH, INK)).clicked();
                    });
                });
            if confirm {
                self.bells.remove(index);
                self.persist();
            }
            if confirm || cancel || !open {
                self.delete = None;
            }
        }
    }
}

impl eframe::App for Desk {
    #[cfg(target_os = "macos")]
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        if self.capture.is_none() {
            self.playback.pause();
            self.save_playlist_position();
        }
    }

    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        #[cfg(any(target_os = "macos", windows))]
        self.poll_browser();
        let mut now = schedule::local_clock();
        now.short_day = self.settings.short_day_date == Some(now.date);
        if let Some(path) = &self.capture {
            self.frames += 1;
            if let Some(image) = ctx.input(|i| {
                i.events.iter().find_map(|event| match event {
                    egui::Event::Screenshot { image, .. } => Some(image.clone()),
                    _ => None,
                })
            }) {
                let result = (|| -> Result<(), Box<dyn std::error::Error>> {
                    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                        std::fs::create_dir_all(parent)?;
                    }
                    let rgba: Vec<_> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
                    image::save_buffer(
                        path,
                        &rgba,
                        image.width() as u32,
                        image.height() as u32,
                        image::ColorType::Rgba8,
                    )?;
                    Ok(())
                })();
                if let Err(error) = result {
                    eprintln!("Could not save screenshot: {error}");
                    std::process::exit(1);
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else if self.frames == 120 {
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
            }
            ctx.request_repaint();
        } else {
            let due = self.ringer.due(&self.bells, now, self.armed);
            #[cfg(target_os = "macos")]
            if let Err(error) =
                self.playback
                    .update(&self.bells, due, now, self.armed, &self.settings)
            {
                if let Some(editor) = self
                    .editor
                    .as_mut()
                    .filter(|_| self.playback.testing_music())
                {
                    editor.audio_error = Some(error);
                } else {
                    self.notice = Some((error, true));
                }
            }
            #[cfg(target_os = "macos")]
            if let Some(error) = self.playback.take_music_stop_error() {
                self.notice = Some((error, true));
            }
            #[cfg(not(target_os = "macos"))]
            schedule::play(
                due.into_iter()
                    .map(|i| self.bells[i].sound.clone())
                    .collect(),
                self.audio_tx.clone(),
            );
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        #[cfg(not(target_os = "macos"))]
        if let Some(error) = self.audio_rx.try_iter().last() {
            self.notice = Some((error, true));
        }

        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(PAPER)
                    .inner_margin(Margin::symmetric(32, 24)),
            )
            .show(ctx, |ui| {
                self.dashboard(ui, now);
            });
        self.dialogs(ctx);
        #[cfg(any(target_os = "macos", windows))]
        self.browser_dialog(ctx);
        #[cfg(target_os = "macos")]
        if self.capture.is_none() {
            self.audio_settings(ctx);
            self.save_playlist_position();
        }
    }
}

fn label(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(text).size(size).color(color)
}

fn button(text: &str, fill: Color32, ink: Color32) -> egui::Button<'_> {
    egui::Button::new(label(text, 13.0, ink).strong())
        .fill(fill)
        .corner_radius(8)
        .stroke(Stroke::NONE)
}

fn card(fill: Color32, margin: i8) -> Frame {
    Frame::new()
        .fill(fill)
        .corner_radius(15)
        .inner_margin(Margin::same(margin))
}

fn chip(ui: &mut Ui, text: &str, fill: Color32) {
    Frame::new()
        .fill(fill)
        .corner_radius(11)
        .inner_margin(Margin::symmetric(9, 4))
        .show(ui, |ui| {
            ui.label(label(text, 12.0, GREEN).strong());
        });
}

fn toggle(ui: &mut Ui, enabled: &mut bool) -> bool {
    let (rect, mut response) = ui.allocate_exact_size(egui::vec2(39.0, 24.0), Sense::click());
    if response.clicked() {
        *enabled = !*enabled;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, *enabled, "Bell enabled")
    });
    let track = Rect::from_center_size(rect.center(), egui::vec2(37.0, 21.0));
    ui.painter()
        .rect_filled(track, 11, if *enabled { GREEN } else { LINE });
    ui.painter().circle_filled(
        track.center() + egui::vec2(if *enabled { 8.0 } else { -8.0 }, 0.0),
        7.0,
        WHITE,
    );
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            12,
            Stroke::new(1.0_f32, INK),
            egui::StrokeKind::Outside,
        );
    }
    let changed = response.changed();
    response.on_hover_text(if *enabled {
        "Turn bell off"
    } else {
        "Turn bell on"
    });
    changed
}

fn bell_icon(ui: &Ui, center: egui::Pos2, size: f32, color: Color32) {
    let points = [
        (-0.46, 0.27),
        (-0.32, 0.07),
        (-0.28, -0.21),
        (-0.18, -0.38),
        (0.0, -0.44),
        (0.18, -0.38),
        (0.28, -0.21),
        (0.32, 0.07),
        (0.46, 0.27),
        (-0.46, 0.27),
    ]
    .into_iter()
    .map(|(x, y)| center + egui::vec2(x * size, y * size))
    .collect();
    ui.painter()
        .add(egui::Shape::line(points, Stroke::new(1.55_f32, color)));
    ui.painter()
        .circle_filled(center + egui::vec2(0.0, size * 0.43), 1.45, color);
}

