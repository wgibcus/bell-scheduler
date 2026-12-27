#![windows_subsystem="windows"]
fn runtime()->std::path::PathBuf {
 let local=std::env::current_exe().unwrap().parent().unwrap().join("runtime");
 if local.is_dir(){local}else{std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime")}
}
fn helper(mode:&str)->std::process::Command {
 use std::os::windows::process::CommandExt;
 let mut c=std::process::Command::new(runtime().join("python.exe"));
 c.creation_flags(0x08000000).arg("-B").arg(runtime().join("media.py")).arg(mode);
 c
}
mod redback;
mod phone;
mod barix;
mod av;
mod av_driver;
mod audio;
mod qsys;
mod backup;
mod branding;
mod browser;
mod browser_qr;
mod browser_tls;
mod browser_view;
mod console;
mod drills;
mod library;
mod microphone;
mod playlist;
mod web_microphone;
mod voice;
mod power;
mod preferences;
mod schedule;
mod service;
mod scm;
mod victoria_terms;

use chrono::{DateTime, Local, Timelike};
use eframe::egui::{self, Align, Color32, Frame, Layout, Margin, RichText, Stroke, Ui, Vec2};
use schedule::{Bell, Schedule, Sound, DAYS, SHORT, SOUNDS};
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};

const PAPER: Color32 = Color32::from_rgb(237, 244, 244);
const WHITE: Color32 = Color32::from_rgb(252, 254, 254);
const INK: Color32 = Color32::from_rgb(30, 43, 39);
const MUTED: Color32 = Color32::from_rgb(82, 99, 92);
const LINE: Color32 = Color32::from_rgb(205, 222, 225);
const GREEN: Color32 = Color32::from_rgb(13, 109, 102);
const MINT: Color32 = Color32::from_rgb(218, 239, 235);
const PEACH: Color32 = Color32::from_rgb(249, 218, 185);
const TEAL: Color32 = Color32::from_rgb(18, 54, 65);
const ERROR: Color32 = Color32::from_rgb(155, 48, 30);

struct TextInputStyle;

impl egui::theme::StyleProvider<egui::widget_style::TextEditStyle> for TextInputStyle {
    fn style(&mut self, args: &egui::widget_style::StyleArgs<'_>) -> egui::widget_style::TextEditStyle {
        let mut style: egui::widget_style::TextEditStyle = egui::theme::DefaultStyle.style(args);
        let color = match args.state {
            egui::widget_style::WidgetState::Active => GREEN,
            _ => Color32::from_rgb(104, 125, 130),
        };
        style.atom_layout.frame = style.atom_layout.frame
            .apply_stroke_and_expansion_without_layout_shift(Stroke::new(1.0, color), 0.0);
        style
    }
}

fn main() -> eframe::Result {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.as_slice()==["--windows-service"] {
        scm::dispatch();
        return Ok(())
    }
    if args.as_slice() == ["--set-browser-password"] {
        if let Err(error) = service::set_browser_password(&service::schedule_path()) {
            eprintln!("Bell Scheduler setup: {error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if let [flag, rest @ ..] = args.as_slice() {
        if flag == "--service" && rest.len() <= 1 {
            let path = rest
                .first()
                .map(PathBuf::from)
                .unwrap_or_else(service::schedule_path);
            let result = std::path::absolute(&path).and_then(|path| service::run(&path));
            if let Err(error) = result {
                eprintln!("Bell Scheduler service: {error}");
                std::process::exit(1);
            }
            return Ok(());
        }
    }
    let capture = match args.as_slice() {
        [] => None,
        [flag, path] if flag == "--screenshot" => Some(PathBuf::from(path)),
        _ => {
            eprintln!(
                "Usage: bell-scheduler [--screenshot <file.png> | --service [schedule-file] | --set-browser-password]"
            );
            std::process::exit(2);
        }
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1120.0, 756.0])
        .with_min_inner_size([850.0, 660.0])
        .with_app_id(branding::APP_ID)
        .with_icon(branding::icon());
    if capture.is_some() {
        viewport = viewport.with_active(false);
        #[cfg(target_os = "windows")]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    }
    let options = eframe::NativeOptions {
        viewport,
        #[cfg(target_os = "macos")]
        event_loop_builder: capture.as_ref().map(|_| -> eframe::EventLoopBuilderHook {
            Box::new(|builder| {
                use eframe::winit::platform::macos::EventLoopBuilderExtMacOS as _;
                builder.with_activate_ignoring_other_apps(false);
            })
        }),
        ..Default::default()
    };
    eframe::run_native(
        "Bell Scheduler",
        options,
        Box::new(move |cc| Ok(Box::new(Desk::new(&cc.egui_ctx, service::schedule_path(), capture, false)))),
    )
}

struct Editor {
    index: Option<usize>,
    bell: Bell,
    time: String,
    music: schedule::BeforeMusic,
    music_minutes: String,
    error: Option<&'static str>,
}

struct Desk {
    phone:phone::Panel,
    av: av::Manager,
    schedule: Schedule,
    path: PathBuf,
    allow_save: bool,
    filter: Option<usize>,
    editor: Option<Editor>,
    notice: Option<(String, bool)>,
    now: DateTime<Local>,
    capture: Option<PathBuf>,
    headless: bool,
    shared_checked: Option<std::time::Instant>,
    stop_service_requested: Option<std::time::Instant>,
    frames: usize,
    ringer: service::Dispatcher,
    service: service::Controller,
    audio: audio::Player,
    errors: mpsc::Receiver<String>,
    console: console::Console,
    header_icon: egui::TextureHandle,
    confirm_service: Option<bool>,
    header_qr: Option<(String, egui::TextureHandle)>,
    microphone_icon: egui::TextureHandle,
    power: power::PowerGuard,
}

impl Desk {
    fn new(ctx: &egui::Context, path: PathBuf, capture: Option<PathBuf>, headless: bool) -> Self {
        ctx.set_theme(egui::Theme::Light);
        ctx.replace_widget_theme(TextInputStyle);
        ctx.style_mut_of(egui::Theme::Light, |s| {
            for font in s.text_styles.values_mut(){font.size+=1.;}
            s.visuals.override_text_color = Some(INK);
            s.visuals.widgets.inactive.bg_fill = PAPER;
            s.visuals.widgets.hovered.bg_fill = MINT;
            s.visuals.widgets.active.bg_fill = MINT;
            s.visuals.selection.bg_fill = MINT;
            s.visuals.window_fill = WHITE;
            s.spacing.item_spacing = Vec2::new(8.0, 9.0);
            s.spacing.button_padding = Vec2::new(12.0, 7.0);
            if capture.is_some() {
                s.interaction.tooltip_delay = 60.0;
            }
        });
        let loaded = service::load_schedule(&path);
        let (schedule, notice, allow_save) = match loaded {
            Ok(schedule) => (schedule, None, true),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                ({let mut initial=Schedule::initial();initial.active=false;initial}, None, true)
            }
            Err(err) => {
                let mut schedule = Schedule::initial();
                schedule.active = false;
                schedule.bells.clear();
                (
                    schedule,
                    Some((format!("Could not load the saved schedule. {err}"), true)),
                    false,
                )
            }
        };
        let mut console = console::Console::new(&path);
        if capture.is_none() {
            console.adopt_saved_audio();
        }
        let (audio, errors) = audio::player(console.remote.clone());
        let icon = branding::icon();
        let header_icon = ctx.load_texture(
            "bell icon",
            egui::ColorImage::from_rgba_unmultiplied(
                [icon.width as usize, icon.height as usize],
                &icon.rgba,
            ),
            egui::TextureOptions::LINEAR,
        );
        let microphone_icon = ctx.load_texture(
            "microphone icon",
            egui::ColorImage::new([12, 14], [
                ".....##.....",
                "....####....",
                "....####....",
                "....####....",
                "....####....",
                "..#.####.#..",
                "..#.####.#..",
                "..#..##..#..",
                "..##....##..",
                "...######...",
                ".....##.....",
                ".....##.....",
                "...######...",
                "............",
            ].iter().flat_map(|row| row.bytes()).map(|pixel| {
                if pixel == b'#' { WHITE } else { Color32::TRANSPARENT }
            }).collect()),
            egui::TextureOptions::LINEAR,
        );
        Self {
            phone:Default::default(),
            av: Default::default(),
            schedule,
            path,
            allow_save,
            filter: None,
            editor: None,
            notice,
            now: Local::now(),
            capture,
            headless,
            shared_checked: None,
            stop_service_requested: None,
            frames: 0,
            ringer: service::Dispatcher::default(),
            service: service::Controller::default(),
            audio,
            errors,
            console,
            header_icon,
            confirm_service: None,
            header_qr: None,
            microphone_icon,
            power: power::PowerGuard::default(),
        }
    }

    fn persist(&mut self) {
        if self.capture.is_some() {
            return;
        }
        if !self.allow_save {
            self.notice = Some(("The saved schedule could not be read. Changes apply only while this window is open.".into(), true));
        } else if let Err(err) = self.schedule.save(&self.path) {
            self.notice = Some((format!("Could not save the schedule. {err}"), true));
        }
    }

    fn preview(&mut self, sound: Sound) {
        if self.capture.is_none() {
            self.console.stop_microphone();
            self.notice = Some((format!("Playing {}", sound.title()), false));
            self.console.interrupt_music();
            self.audio.send(vec![("Manual bell".into(), sound)]);
        }
    }

    fn open_editor(&mut self, index: Option<usize>) {
        let bell = index
            .map(|i| self.schedule.bells[i].clone())
            .unwrap_or_else(|| {
                let mut bell = Bell::example(("", 540, schedule::DEFAULT_SOUND));
                if self.filter == Some(SHORT) {
                    bell.days = 1 << SHORT;
                }
                bell
            });
        let music = bell.before_music();
        self.editor = Some(Editor {
            index,
            time: schedule::time_text(bell.minute),
            music_minutes: music.minutes.to_string(),
            music,
            bell,
            error: None,
        });
    }

    fn table(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(text("Bell schedule", 18.0, INK).strong());
            if ui.button("Bell settings…").clicked() {
                self.open_bell_settings();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                egui::ComboBox::from_id_salt("schedule-filter")
                    .width(101.0)
                    .selected_text(self.filter.map_or("All days", |i| DAYS[i]))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.filter, None, "All days");
                        for (i, name) in DAYS.iter().enumerate() {
                            ui.selectable_value(&mut self.filter, Some(i), *name);
                        }
                    });
                if ui.add(button("New bell", GREEN, WHITE)).clicked() {
                    self.open_editor(None);
                }
            });
        });
        let mut edit = None;
        let mut changed = false;
        Frame::new()
            .stroke(Stroke::new(1.0, LINE))
            .corner_radius(6)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical()
                    .id_salt("bell-list")
                    .max_height(177.0)
                    .show(ui, |ui| {
                        ui.set_min_height(154.0);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let mut count = 0;
                        for (i, bell) in
                            self.schedule
                                .bells
                                .iter_mut()
                                .enumerate()
                                .filter(|(_, bell)| {
                                    self.filter.is_none_or(|d| bell.days & (1 << d) != 0)
                                })
                        {
                            let fill = if count % 2 == 0 { WHITE } else { PAPER };
                            count += 1;
                            Frame::new()
                                .fill(fill)
                                .inner_margin(Margin::symmetric(10, 2))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        let label = format!(
                                            "{}   {}   ·   {}",
                                            schedule::time_text(bell.minute),
                                            bell.name,
                                            schedule::repeat_text(bell.days)
                                        );
                                        let width = (ui.available_width() - 104.0).max(90.0);
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(width, 24.0),
                                            Layout::left_to_right(Align::Center),
                                            |ui| {
                                                ui.set_width(width);
                                                if ui
                                                    .add(
                                                        egui::Label::new(text(label, 14.0, INK))
                                                            .truncate()
                                                            .sense(egui::Sense::click()),
                                                    )
                                                    .double_clicked()
                                                {
                                                    edit = Some(i);
                                                }
                                            },
                                        );
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                changed |= toggle(ui, &mut bell.enabled);
                                                if ui.add(button("Edit", fill, INK)).clicked() {
                                                    edit = Some(i);
                                                }
                                            },
                                        );
                                    });
                                });
                        }
                        if count == 0 {
                            ui.label(text("No bells on this day.", 14.0, MUTED));
                        }
                    });
            });
        ui.label(text("Double-click a bell to edit it.", 12.0, MUTED));
        if changed {
            self.persist();
        }
        if let Some(index) = edit {
            self.open_editor(Some(index));
        }
    }

    fn bell_editor(&mut self, ui: &mut Ui) {
        if let Some(mut edit) = self.editor.take() {
            let mut save = false;
            let mut cancel = false;
            let mut remove = false;
            ui.label(
                text(
                    if edit.index.is_some() {
                        "Edit bell"
                    } else {
                        "New bell"
                    },
                    18.0,
                    INK,
                )
                .strong(),
            );
            ui.vertical(|ui| {
                let name = ui.label("Bell name");
                ui.add(
                    egui::TextEdit::singleline(&mut edit.bell.name)
                        .desired_width(380.0)
                        .hint_text("e.g. Morning start")
                        .char_limit(80),
                )
                .labelled_by(name.id);
                let time = ui.label("Time (24-hour)");
                ui.add(
                    egui::TextEdit::singleline(&mut edit.time)
                        .desired_width(100.0)
                        .hint_text("HH:MM"),
                )
                .labelled_by(time.id);
                if schedule::parse_time(&edit.time).is_none() {
                    ui.colored_label(ERROR, "Enter a time from 00:00 to 23:59.");
                }
                ui.label("Scheduled days");
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().button_padding.x = 7.0;
                    for (i, day) in DAYS.iter().enumerate() {
                        let mask = 1 << i;
                        let selected = edit.bell.days & mask != 0;
                        if ui
                            .add(button(day, if selected { MINT } else { PAPER }, INK))
                            .clicked()
                        {
                            edit.bell.days ^= mask;
                        }
                    }
                });
                ui.label("Sound");
                egui::ComboBox::from_id_salt("sound")
                    .selected_text(edit.bell.sound.title())
                    .show_ui(ui, |ui| {
                        for (n, name) in SOUNDS.iter().enumerate() {
                            ui.selectable_value(
                                &mut edit.bell.sound,
                                Sound::BuiltIn(n as u8),
                                *name,
                            );
                        }
                        ui.selectable_value(&mut edit.bell.sound, Sound::Silent, "No sound");
                        for path in self.bell_sounds() {
                            let sound = Sound::File(path);
                            ui.selectable_value(&mut edit.bell.sound, sound.clone(), sound.title());
                        }
                    });
                ui.horizontal_wrapped(|ui| {
                    ui.label("Add bell sound");
                    if ui
                        .button("Browse")
                        .on_hover_text("Copy a custom sound into the Bells folder")
                        .clicked()
                    {
                        self.browse_bell_sound();
                    }
                    if ui
                        .add_enabled(!self.schedule.bells.is_empty(), egui::Button::new("Set for all bells"))
                        .on_hover_text("Use the selected sound for every saved bell on every day")
                        .clicked()
                    {
                        if let Err(error) = self.set_all_bell_sounds(&edit.bell.sound) {
                            self.notice = Some((error.to_string(), true));
                        }
                    }
                });
                self.before_music_controls(ui, &mut edit);
                if let Some(message) = edit.error {
                    ui.colored_label(ERROR, message);
                }
                if let Some((message, true)) = &self.notice {
                    ui.colored_label(ERROR, message);
                }
                ui.horizontal(|ui| {
                    if edit.index.is_some() {
                        remove = ui.add(button("Delete", PEACH, INK)).clicked();
                    }
                    if ui
                        .add_enabled(
                            edit.bell.sound != Sound::Silent,
                            egui::Button::new("Test bell"),
                        )
                        .clicked()
                    {
                        self.preview(edit.bell.sound.clone());
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        save = ui.add(button("Save bell", GREEN, WHITE)).clicked();
                        cancel = ui.button("Cancel").clicked();
                    });
                });
            });
            if remove {
                if let Some(i) = edit.index {
                    self.schedule.bells.remove(i);
                    self.persist();
                }
            } else if !cancel && !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                if save {
                    edit.bell.name = edit.bell.name.trim().to_owned();
                    edit.error = if edit.bell.name.is_empty() {
                        Some("Enter a bell name.")
                    } else if edit.bell.days == 0 {
                        Some("Select at least one day.")
                    } else if edit.music.source != schedule::MusicSource::Off
                        && schedule::music_minutes(&edit.music_minutes).is_none()
                    {
                        Some("Enter 1 to 120 minutes for music before the bell.")
                    } else if matches!(&edit.music.source, schedule::MusicSource::File(path) if !path.is_file()) {
                        Some("Choose an existing music file.")
                    } else {
                        None
                    };
                    if let (None, Some(minute)) = (edit.error, schedule::parse_time(&edit.time)) {
                        edit.bell.minute = minute;
                        edit.music.minutes = schedule::music_minutes(&edit.music_minutes)
                            .unwrap_or(edit.music.minutes);
                        if edit.bell.before_music() != edit.music {
                            edit.bell.set_before_music(&edit.music);
                        }
                        if self.filter.is_some_and(|d| edit.bell.days & (1 << d) == 0) {
                            self.filter = None;
                        }
                        if let Some(i) = edit.index {
                            self.schedule.bells[i] = edit.bell;
                        } else {
                            self.schedule.bells.push(edit.bell);
                        }
                        self.schedule.sort();
                        self.persist();
                        return;
                    }
                }
                self.editor = Some(edit);
            }
        }
    }
}

impl eframe::App for Desk {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.now = Local::now();
        if self.capture.is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
            ctx.request_repaint_after(Duration::from_millis(16));
        } else {
            if let Some(result) = self.service.refresh(&self.path) {
                self.notice = Some(match result {
                    Ok(()) if self.service.running => {
                        ("Bell Scheduler service started.".into(), false)
                    }
                    Ok(()) => ("Bell Scheduler service stopped.".into(), false),
                    Err(error) => (error.to_string(), true),
                });
            }
            self.sync_shared_settings();
            self.console_tick();
            self.power
                .update((self.schedule.active || self.console.has_pending_drills(self.now.naive_local())) && !self.service.running);
            let due = if self.service.running {
                Vec::new()
            } else {
                self.ringer
                    .desktop_due(
                        &self.path,
                        &self.schedule,
                        self.now.date_naive(),
                        minute(&self.now),
                    )
                    .unwrap_or_else(|error| {
                        self.notice =
                            Some((format!("Could not check the schedule: {error}"), true));
                        Vec::new()
                    })
            };
            if !due.is_empty() {
                self.console.redback.due(&self.console.prefs.redback, &due);
                if due.iter().any(|(_,sound)| *sound != Sound::Silent) {
                    self.console.scheduled_bell_start();
                    if self.console.stop_microphone() {
                        self.notice = Some(("Microphone stopped for a scheduled bell.".into(), false));
                    }
                    self.audio.send(due);
                }
            }
            self.scheduled_music_tick();
            if let Some(error) = self.errors.try_iter().last() {
                self.notice = Some((error, true));
            }
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let current_zoom = ctx.zoom_factor();
        let fit = (ui.max_rect().height() * current_zoom / 778.0).clamp(0.6, 1.0);
        if (fit - current_zoom).abs() > 0.01 {
            ctx.set_zoom_factor(fit);
        }
        egui::Panel::bottom("about-footer")
            .resizable(false)
            .frame(Frame::new().fill(PAPER).inner_margin(Margin::symmetric(20, 4)))
            .show(ui, |ui| self.about_footer(ui));
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(PAPER)
                    .inner_margin(Margin::symmetric(20, 16)),
            )
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.dashboard(ui));
            });
        if let Some(path) = &self.capture {
            self.frames += 1;
            if self.frames == 120 {
                let path = path.clone();
                let close = ctx.clone();
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
                    egui::ScreenshotCallback::new(move |image| {
                        if let Err(error) = screenshot(&path, &image) {
                            eprintln!("Could not save screenshot: {error}");
                            std::process::exit(1);
                        }
                        close.send_viewport_cmd(egui::ViewportCommand::Close);
                    }),
                ));
            }
        }
    }
}

fn screenshot(path: &Path, image: &egui::ColorImage) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let rgba: Vec<_> = image
        .pixels
        .iter()
        .flat_map(|pixel| pixel.to_array())
        .collect();
    image::save_buffer_with_format(
        path,
        &rgba,
        image.width() as u32,
        image.height() as u32,
        image::ColorType::Rgba8,
        image::ImageFormat::Png,
    )?;
    Ok(())
}

fn minute(now: &DateTime<Local>) -> u16 {
    (now.hour() * 60 + now.minute()) as u16
}

fn text(value: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(value).size(size).color(color)
}

fn button(caption: &str, fill: Color32, ink: Color32) -> egui::Button<'_> {
    egui::Button::new(text(caption, 13.0, ink).strong())
        .fill(fill)
        .stroke(Stroke::NONE)
        .corner_radius(5)
}

fn card(fill: Color32, padding: i8) -> Frame {
    Frame::new()
        .fill(fill)
        .corner_radius(10)
        .inner_margin(Margin::same(padding))
}

fn toggle(ui: &mut Ui, value: &mut bool) -> bool {
    let (rect, mut response) = ui.allocate_exact_size(Vec2::new(39.0, 24.0), egui::Sense::click());
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::CheckBox, true, *value, "Bell enabled")
    });
    let middle = rect.center();
    ui.painter().rect_filled(
        egui::Rect::from_center_size(middle, Vec2::new(37.0, 21.0)),
        11,
        if *value { GREEN } else { LINE },
    );
    ui.painter().circle_filled(
        middle + Vec2::new(if *value { 8.0 } else { -8.0 }, 0.0),
        7.0,
        WHITE,
    );
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            12,
            Stroke::new(1.0, INK),
            egui::StrokeKind::Outside,
        );
    }
    response
        .on_hover_text(if *value {
            "Turn bell off"
        } else {
            "Turn bell on"
        })
        .changed()
}
