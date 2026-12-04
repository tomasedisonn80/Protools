use super::buttons_enabled;
use crate::{SoundApp, localization::text};
use serde_json::{Value, json};
use soundcraft_engine::io::recording_folder;
use soundcraft_model::{Session, TrackId, TrackKind};
use std::path::Path;

#[derive(Clone, Debug)]
pub struct DiskAllocation {
    track: Option<TrackId>,
    path: String,
}

impl DiskAllocation {
    pub(super) fn new(session: &Session) -> Self {
        Self { track: None, path: recording_folder(session, None).unwrap_or_default().into() }
    }

    pub(super) fn show(&mut self, app: &mut SoundApp, ui: &mut egui::Ui, enter: bool) -> Option<Value> {
        let session = app.engine.session();
        let previous = self.track;
        let track_name = self.track.and_then(|id| session.track(id)).map_or(text("Session default"), |track| &track.name);
        egui::ComboBox::from_label(text("Apply to")).selected_text(track_name).show_ui(ui, |ui| {
            ui.selectable_value(&mut self.track, None, text("Session default"));
            for track in session.tracks.iter().filter(|track| track.kind == TrackKind::Audio) {
                ui.selectable_value(&mut self.track, Some(track.id), &track.name);
            }
        });
        if previous != self.track {
            self.path = recording_folder(session, self.track).unwrap_or_default().into();
        }
        let inherited = self.track.and_then(|_| recording_folder(session, None)).unwrap_or_else(|| text("Session Audio Files")).to_owned();
        let label = ui.label(text("Recording folder"));
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.path).hint_text(inherited).desired_width(260.0)).labelled_by(label.id);
            if let Some(pick) = &app.services.pick_folder
                && ui.button(text("Browse...")).clicked()
                && let Some(folder) = pick(Path::new(if self.path.is_empty() { "." } else { &self.path }))
            {
                match folder.into_os_string().into_string() {
                    Ok(path) => self.path = path,
                    Err(_) => app.engine.message(text("The recording folder path must be valid Unicode.")),
                }
            }
            if ui.button(text("Use Default Folder")).clicked() {
                self.path.clear();
            }
        });
        if !buttons_enabled(ui, "Apply", enter, !app.engine.transport.recording) {
            return None;
        }
        let path = (!self.path.is_empty()).then_some(&self.path);
        let mut params = json!({"path": path});
        if let Some(track) = self.track {
            params["track"] = json!(track.0);
        }
        Some(params)
    }
}
