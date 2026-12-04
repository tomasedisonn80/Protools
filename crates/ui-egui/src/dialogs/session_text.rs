use super::{DialogCommand, path_prompt_form};
use crate::{SoundApp, localization::text, widgets::checkbox};
use serde_json::json;
use soundcraft_model::{Session, TrackId};
use std::collections::BTreeSet;

#[derive(Clone, Debug)]
pub struct SessionTextDialog {
    path: String,
    checked_only: bool,
    tracks: BTreeSet<TrackId>,
    files: bool,
    edits: bool,
    markers: bool,
    plugins: bool,
    timecode_subframes: bool,
    user_timestamps: bool,
}

impl SessionTextDialog {
    pub(super) fn new(session: &Session, home: &str) -> Self {
        let name = soundcraft_engine::io::sanitize_name(&session.name);
        let path = if home.is_empty() { format!("{name}.txt") } else { format!("{home}/{name}.txt") };
        Self {
            path,
            checked_only: false,
            tracks: session.edit.selected_tracks.iter().copied().collect(),
            files: true,
            edits: true,
            markers: true,
            plugins: false,
            timecode_subframes: false,
            user_timestamps: false,
        }
    }

    pub(super) fn show(&mut self, app: &mut SoundApp, ui: &mut egui::Ui, enter: bool) -> Option<DialogCommand> {
        ui.horizontal_wrapped(|ui| {
            checkbox(ui, &mut self.files, text("Audio files"));
            checkbox(ui, &mut self.edits, text("Track edit lists"));
            checkbox(ui, &mut self.markers, text("Markers"));
            checkbox(ui, &mut self.plugins, text("Plug-in inventory"));
        });
        ui.add_enabled_ui(self.edits, |ui| {
            ui.horizontal_wrapped(|ui| {
                checkbox(ui, &mut self.timecode_subframes, text("Timecode with subframes"));
                checkbox(ui, &mut self.user_timestamps, text("User timestamps"));
            });
        });
        checkbox(ui, &mut self.checked_only, text("Only checked tracks"));
        let session = app.engine.session();
        if self.checked_only {
            egui::ScrollArea::vertical().max_height(140.0).show(ui, |ui| {
                for track in &session.tracks {
                    let mut included = self.tracks.contains(&track.id);
                    let label = crate::localized_format!("Include {}", track.name);
                    if checkbox(ui, &mut included, label).changed() {
                        if included {
                            self.tracks.insert(track.id);
                        } else {
                            self.tracks.remove(&track.id);
                        }
                    }
                }
            });
        }
        let tracks = self
            .checked_only
            .then(|| session.tracks.iter().filter(|track| self.tracks.contains(&track.id)).map(|track| track.id.0).collect::<Vec<_>>());
        let (command, mut params) = path_prompt_form(app, ui, "file.export_session_text", &mut self.path, "path", enter)?;
        if let Some(tracks) = tracks {
            params["tracks"] = json!(tracks);
        }
        params["include_files"] = json!(self.files);
        params["include_edits"] = json!(self.edits);
        params["include_markers"] = json!(self.markers);
        params["include_plugins"] = json!(self.plugins);
        params["timecode_subframes"] = json!(self.timecode_subframes);
        params["include_user_timestamps"] = json!(self.user_timestamps);
        Some((command, params))
    }
}
