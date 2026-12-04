//! Choose the imported recordings to add as aligned alternate playlists.

use crate::localization::{error_text, text};
use serde_json::{Value, json};
use soundcraft_engine::io::{FieldRecorderTimecodeTakes, field_recorder_timecode_takes};
use soundcraft_model::Session;

#[derive(Clone, Debug)]
pub struct FieldRecorderTakes {
    guide: String,
    matches: Result<FieldRecorderTimecodeTakes, String>,
    selected: Vec<bool>,
}

impl FieldRecorderTakes {
    pub(super) fn new(session: &Session) -> Self {
        let [id] = session.edit.selected_clips.as_slice() else {
            return Self { guide: String::new(), matches: Err(text("Select one guide clip.").to_owned()), selected: Vec::new() };
        };
        let guide = session.find_clip(*id).map(|(_, clip)| clip.name.clone()).unwrap_or_default();
        let matches = field_recorder_timecode_takes(session, *id).map_err(|error| error.to_string());
        let selected = matches.as_ref().map_or(Vec::new(), |matches| vec![true; matches.takes.len()]);
        Self { guide, matches, selected }
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, enter: bool) -> Option<Value> {
        ui.set_min_width(360.0);
        let matches = match &self.matches {
            Ok(matches) => matches,
            Err(error) => {
                ui.label(error_text(error));
                return None;
            }
        };
        ui.heading(&self.guide);
        if matches.takes.is_empty() {
            ui.label(text("No unlabeled recording covers this guide at its original time reference."));
            return None;
        }
        if matches.limited {
            ui.label(text("Showing the first 128 matching recordings."));
        }
        egui::ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
            for (recording, selected) in matches.takes.iter().zip(&mut self.selected) {
                ui.push_id(recording.source, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let label = crate::localized_format!("Add {}", recording.name);
                        ui.checkbox(selected, label);
                        ui.label(crate::localized_format!("Source offset: {} samples", recording.source_offset));
                    });
                });
            }
        });
        let ready = self.selected.iter().any(|selected| *selected);
        if ui.add_enabled(ready, egui::Button::new(text("Create Alternate Takes"))).clicked() || (ready && enter) {
            let recordings: Vec<_> =
                matches.takes.iter().zip(&self.selected).filter(|(_, selected)| **selected).map(|(take, _)| take.source).collect();
            return Some(json!({"clip":matches.clip,"recordings":recordings}));
        }
        None
    }
}
