use crate::{
    music::{self, Slot, Source, StreamingService},
    native_audio::{self, Player},
};
use eframe::egui::{self, Ui};
use std::{path::PathBuf, sync::mpsc};

type Choice = Result<Option<PathBuf>, String>;

pub struct Picker {
    receiver: mpsc::Receiver<Choice>,
}

impl Picker {
    pub fn start(folder: bool) -> Self {
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let result = native_audio::pick(folder).and_then(|choice| {
                if let Some(path) = &choice {
                    if folder {
                        let files = music::folder_tracks(path).map_err(|e| e.to_string())?;
                        if files.is_empty() {
                            return Err("Choose a folder containing supported audio files.".into());
                        }
                        if !files.iter().any(|file| Player::open(file).is_ok()) {
                            return Err("This folder has no playable audio. Its files may be encrypted or unreadable.".into());
                        }
                    } else {
                        Player::open(path)?;
                    }
                }
                Ok(choice)
            });
            let _ = sender.send(result);
        });
        Self { receiver }
    }

    pub fn result(&self) -> Option<Choice> {
        match self.receiver.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Some(Err("Could not open the audio picker.".into()))
            }
        }
    }
}

pub fn slot(
    ui: &mut Ui,
    title: &str,
    slot: &mut Slot,
    duration: &mut String,
    picker: &mut Option<Picker>,
    error: &mut Option<String>,
) {
    ui.push_id(title, |ui| {
        if let Some(result) = picker.as_ref().and_then(Picker::result) {
            match result {
                Ok(Some(path)) => {
                    slot.source = if path.is_dir() {
                        if matches!(slot.source, Source::Folder(_)) {
                            Source::Folder(path)
                        } else {
                            Source::OrderedFolder(path)
                        }
                    } else {
                        Source::File(path)
                    };
                    *error = None;
                }
                Ok(None) => {}
                Err(message) => *error = Some(message),
            }
            *picker = None;
        }
        ui.label(egui::RichText::new(title).strong());
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(picker.is_none(), |ui| {
                if ui
                    .selectable_label(slot.source == Source::Off, "Off")
                    .clicked()
                {
                    slot.source = Source::Off;
                    *error = None;
                }
                if ui
                    .selectable_label(matches!(slot.source, Source::File(_)), "Choose file…")
                    .clicked()
                {
                    *picker = Some(Picker::start(false));
                }
                if ui
                    .selectable_label(
                        matches!(slot.source, Source::Folder(_) | Source::OrderedFolder(_)),
                        "Choose folder…",
                    )
                    .clicked()
                {
                    *picker = Some(Picker::start(true));
                }
                if ui
                    .selectable_label(slot.source == Source::Playlist, "Playlist")
                    .clicked()
                {
                    slot.source = Source::Playlist;
                    *error = None;
                }
                if ui
                    .selectable_label(slot.source == Source::AppleMusic, "Apple Music")
                    .clicked()
                {
                    slot.source = Source::AppleMusic;
                    *error = None;
                }
                for service in StreamingService::ALL {
                    let selected = matches!(slot.source, Source::Streaming(current, _) if current == service);
                    if ui.selectable_label(selected, service.name()).clicked() && !selected {
                        slot.source = Source::Streaming(service, String::new());
                        *error = None;
                    }
                }
            });
        });
        if let Source::Streaming(service, link) = &mut slot.source {
            ui.horizontal(|ui| {
                let label = ui.label(format!("{} link", service.name()));
                ui.text_edit_singleline(link).labelled_by(label.id);
            });
            ui.label(StreamingService::PLAYBACK_HELP);
        }
        ui.horizontal(|ui| {
            let label = ui.label("Minutes before the bell");
            ui.add(egui::TextEdit::singleline(duration).desired_width(45.0))
            .labelled_by(label.id);
        });
        if music::parse_duration(duration).is_none() {
            ui.colored_label(egui::Color32::from_rgb(155, 48, 30), music::DURATION_ERROR);
        }
        if let Source::Folder(path) | Source::OrderedFolder(path) = slot.source.clone() {
            ui.add_enabled_ui(picker.is_none(), |ui| {
                ui.horizontal(|ui| {
                    let random = matches!(slot.source, Source::Folder(_));
                    if ui.selectable_label(!random, "Play in order").clicked() {
                        slot.source = Source::OrderedFolder(path.clone());
                    }
                    if ui.selectable_label(random, "Randomise").clicked() {
                        slot.source = Source::Folder(path);
                    }
                });
            });
        }
        if let Source::File(path) | Source::Folder(path) | Source::OrderedFolder(path) =
            &slot.source
        {
            ui.add(egui::Label::new(path.display().to_string()).truncate())
                .on_hover_text(path.display().to_string());
        }
    });
}
