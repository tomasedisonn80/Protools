//! Select an imported production recording and a channel for the guide edit.

use crate::localization::text;
use serde_json::{Value, json};
use soundcraft_engine::Engine;
use soundcraft_engine::io::{FieldRecorderChannel, FieldRecorderCriteria, FieldRecorderMatches, field_recorder_matches_with};
use soundcraft_model::{ClipId, Session};

#[derive(Debug, Clone)]
pub struct FieldRecorderMatch {
    guide: String,
    clip: ClipId,
    criteria: FieldRecorderCriteria,
    matches: Result<FieldRecorderMatches, String>,
    recording: usize,
    channel: Option<u16>,
}

impl FieldRecorderMatch {
    pub(super) fn new(engine: &Engine, clip: ClipId) -> Self {
        let session = engine.session();
        let guide = session.find_clip(clip).map(|(_, clip)| clip.name.clone()).unwrap_or_default();
        let criteria = FieldRecorderCriteria::default();
        let matches = field_recorder_matches_with(session, clip, criteria).map_err(|error| error.to_string());
        let channel = matches.as_ref().ok().and_then(|matches| matches.recordings.first()).and_then(|recording| only_channel(&recording.channels));
        Self { guide, clip, criteria, matches, recording: 0, channel }
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, session: &Session, enter: bool) -> Option<Value> {
        ui.set_min_width(340.0);
        ui.heading(&self.guide);
        let previous = self.criteria;
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.criteria.scene, text("Match Scene"));
            ui.checkbox(&mut self.criteria.take, text("Match Take"));
            ui.checkbox(&mut self.criteria.roll, text("Match Roll"));
        });
        if self.criteria != previous {
            self.matches = field_recorder_matches_with(session, self.clip, self.criteria).map_err(|error| error.to_string());
            self.recording = 0;
            self.channel =
                self.matches.as_ref().ok().and_then(|matches| matches.recordings.first()).and_then(|recording| only_channel(&recording.channels));
        }
        let matches = match &self.matches {
            Ok(matches) => matches,
            Err(error) => {
                ui.label(crate::localization::error_text(error));
                return None;
            }
        };
        ui.label(crate::localized_format!("Scene {scene} • Take {take}", scene = matches.scene, take = matches.take));
        if let Some(roll) = &matches.roll {
            ui.label(crate::localized_format!("Roll {roll}", roll = roll));
        }
        if matches.recordings.is_empty() {
            ui.label(text("No imported recording meets the selected criteria and covers this edit."));
            return None;
        }
        let previous = self.recording;
        egui::ComboBox::from_label(text("Recording"))
            .selected_text(matches.recordings.get(self.recording).map(|recording| recording.name.as_str()).unwrap_or_default())
            .show_ui(ui, |ui| {
                for (index, recording) in matches.recordings.iter().enumerate() {
                    ui.selectable_value(&mut self.recording, index, &recording.name);
                }
            })
            .response
            .accessible_name(text("Recording"));
        let recording = matches.recordings.get(self.recording)?;
        if previous != self.recording {
            self.channel = only_channel(&recording.channels);
        }
        let selected = recording.channels.iter().find(|channel| Some(channel.index) == self.channel).map(channel_label);
        egui::ComboBox::from_label(text("Channel"))
            .selected_text(selected.as_deref().unwrap_or_else(|| text("Choose a channel")))
            .show_ui(ui, |ui| {
                for channel in &recording.channels {
                    ui.selectable_value(&mut self.channel, Some(channel.index), channel_label(channel));
                }
            })
            .response
            .accessible_name(text("Channel"));
        ui.label(crate::localized_format!("Source offset: {offset} samples", offset = recording.source_offset));
        let can_replace = self.channel.is_some();
        let replace = ui.add_enabled(can_replace, egui::Button::new(text("Replace Guide Clip"))).clicked() || (can_replace && enter);
        replace.then(|| {
            let mut params = json!({"clip": matches.clip, "source": recording.source, "channel": self.channel});
            if self.criteria != FieldRecorderCriteria::default() {
                params["criteria"] = json!(self.criteria);
            }
            params
        })
    }
}

fn only_channel(channels: &[FieldRecorderChannel]) -> Option<u16> {
    match channels {
        [channel] => Some(channel.index),
        _ => None,
    }
}

fn channel_label(channel: &FieldRecorderChannel) -> String {
    match &channel.name {
        Some(name) => crate::localized_format!("{index} — {name}", index = channel.index, name = name),
        None => crate::localized_format!("Channel {index}", index = channel.index),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_engine::io::FieldRecorderRecording;
    use soundcraft_model::SourceId;

    #[test]
    fn guide_dialog_returns_the_explicit_recording_and_named_channel() {
        let channels =
            vec![FieldRecorderChannel { index: 1, name: Some("Boom".into()) }, FieldRecorderChannel { index: 2, name: Some("Lav".into()) }];
        let matches = FieldRecorderMatches {
            clip: ClipId(9),
            scene: "37B".into(),
            take: "04".into(),
            roll: None,
            recordings: vec![
                FieldRecorderRecording { source: SourceId(37), name: "First production".into(), source_offset: 81, channels: channels.clone() },
                FieldRecorderRecording { source: SourceId(38), name: "Second production".into(), source_offset: 77, channels },
            ],
        };
        let form = FieldRecorderMatch {
            guide: "Guide edit".into(),
            clip: matches.clip,
            criteria: FieldRecorderCriteria::default(),
            matches: Ok(matches),
            recording: 0,
            channel: None,
        };
        let session = Session::default();
        let mut harness = Harness::builder().with_size(egui::vec2(700.0, 400.0)).build_ui_state(
            move |ui, state: &mut (FieldRecorderMatch, Option<Value>)| {
                if let Some(params) = state.0.show(ui, &session, false) {
                    state.1 = Some(params);
                }
            },
            (form, None),
        );
        harness.run_steps(2);
        harness.get_by_label("Recording").click();
        harness.run_steps(2);
        harness.get_by_label("Second production").click();
        harness.run_steps(2);
        harness.get_by_label("Channel").click();
        harness.run_steps(2);
        harness.get_by_label("2 — Lav").click();
        harness.run_steps(2);
        harness.get_by_label("Replace Guide Clip").click();
        harness.run_steps(2);
        assert_eq!(harness.state().1, Some(json!({"clip": 9, "source": 38, "channel": 2})));
    }
}
