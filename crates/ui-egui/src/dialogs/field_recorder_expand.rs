//! Select production recordings for the guide edits before expanding microphone tracks.

use crate::localization::text;
use serde_json::{Value, json};
use soundcraft_engine::{
    Engine,
    io::{FieldRecorderMatches, field_recorder_matches},
};
use soundcraft_model::{ClipId, SourceId};

#[derive(Debug, Clone)]
pub struct FieldRecorderExpansion {
    guides: Vec<GuideChoice>,
}

#[derive(Debug, Clone)]
struct GuideChoice {
    clip: ClipId,
    name: String,
    matches: Result<FieldRecorderMatches, String>,
    source: Option<SourceId>,
}

impl FieldRecorderExpansion {
    pub(super) fn new(engine: &Engine) -> Self {
        let session = engine.session();
        let mut guides = session.edit.selected_clips.clone();
        guides.sort_by_key(|id| session.find_clip(*id).map(|(track, clip)| (track, clip.start, clip.id)));
        let guides = guides
            .into_iter()
            .map(|id| {
                let matches = field_recorder_matches(session, id).map_err(|error| error.to_string());
                let name = session.find_clip(id).map(|(_, clip)| clip.name.clone()).unwrap_or_else(|| text("Missing guide clip").into());
                let source = matches.as_ref().ok().and_then(|matches| match matches.recordings.as_slice() {
                    [recording] => Some(recording.source),
                    _ => None,
                });
                GuideChoice { clip: id, name, matches, source }
            })
            .collect();
        Self { guides }
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, enter: bool) -> Option<Value> {
        ui.set_min_width(390.0);
        if self.guides.is_empty() {
            ui.label(text("Select guide clips to expand onto microphone tracks."));
            return None;
        }
        egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
            for guide in &mut self.guides {
                guide.show(ui);
            }
        });
        let ready = self.guides.iter().all(|guide| guide.source.is_some());
        let expand = ui.add_enabled(ready, egui::Button::new(text("Expand Microphone Tracks"))).clicked() || (ready && enter);
        expand.then(|| {
            json!({
                "clips": self.guides.iter().map(|guide| guide.clip).collect::<Vec<_>>(),
                "recordings": self.guides.iter().map(|guide| json!({"clip": guide.clip, "source": guide.source})).collect::<Vec<_>>(),
            })
        })
    }
}

impl GuideChoice {
    fn show(&mut self, ui: &mut egui::Ui) {
        ui.strong(&self.name);
        let matches = match &self.matches {
            Ok(matches) => matches,
            Err(error) => {
                ui.label(crate::localization::error_text(error));
                return;
            }
        };
        ui.label(crate::localized_format!("Scene {scene} • Take {take}", scene = matches.scene, take = matches.take));
        match matches.recordings.as_slice() {
            [] => {
                ui.label(text("No imported recording covers this guide edit."));
            }
            [recording] => {
                ui.label(&recording.name);
            }
            recordings => {
                let selected = recordings.iter().find(|recording| Some(recording.source) == self.source);
                egui::ComboBox::from_id_salt(self.clip.0)
                    .selected_text(selected.map(|recording| recording.name.as_str()).unwrap_or_else(|| text("Choose a recording")))
                    .show_ui(ui, |ui| {
                        for recording in recordings {
                            ui.selectable_value(&mut self.source, Some(recording.source), &recording.name);
                        }
                    })
                    .response
                    .accessible_name(crate::localized_format!("Recording for {clip}", clip = self.name));
            }
        }
        ui.separator();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_engine::io::FieldRecorderRecording;

    fn recording(source: u64, name: &str) -> FieldRecorderRecording {
        FieldRecorderRecording { source: SourceId(source), name: name.into(), source_offset: 0, channels: Vec::new() }
    }

    fn guide(clip: u64, take: &str, recordings: Vec<FieldRecorderRecording>, source: Option<SourceId>) -> GuideChoice {
        let clip = ClipId(clip);
        GuideChoice {
            clip,
            name: format!("Guide {take}"),
            matches: Ok(FieldRecorderMatches { clip, scene: "37B".into(), take: take.into(), roll: None, recordings }),
            source,
        }
    }

    #[test]
    fn expansion_dialog_keeps_a_recording_choice_per_guide_edit() {
        let form = FieldRecorderExpansion {
            guides: vec![
                guide(9, "04", vec![recording(37, "Take 04 production")], Some(SourceId(37))),
                guide(10, "05", vec![recording(38, "Take 05 primary"), recording(39, "Take 05 alternative")], None),
            ],
        };
        let mut harness = Harness::builder().with_size(egui::vec2(700.0, 450.0)).build_ui_state(
            |ui, state: &mut (FieldRecorderExpansion, Option<Value>)| {
                if let Some(params) = state.0.show(ui, false) {
                    state.1 = Some(params);
                }
            },
            (form, None),
        );
        harness.run_steps(2);
        harness.get_by_label("Recording for Guide 05").click();
        harness.run_steps(2);
        harness.get_by_label("Take 05 alternative").click();
        harness.run_steps(2);
        harness.get_by_label("Expand Microphone Tracks").click();
        harness.run_steps(2);
        assert_eq!(harness.state().1, Some(json!({"clips":[9,10],"recordings":[{"clip":9,"source":37},{"clip":10,"source":39}]})));
    }
}
