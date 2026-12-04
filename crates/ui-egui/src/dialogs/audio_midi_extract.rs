use crate::localization::text;
use egui::{ComboBox, Ui};
use serde_json::json;

use super::{DialogCommand, buttons_enabled};

#[derive(Debug, Clone)]
pub struct AudioMidiExtraction {
    kind: &'static str,
    mode: &'static str,
    source: &'static str,
    layout: &'static str,
}

impl Default for AudioMidiExtraction {
    fn default() -> Self {
        Self { kind: "instrument", mode: "pitched", source: "keep", layout: "consolidated" }
    }
}

impl AudioMidiExtraction {
    pub(super) fn show(&mut self, ui: &mut Ui, enter: bool) -> Option<DialogCommand> {
        choice(ui, "Destination track type", &mut self.kind, [("instrument", "Instrument track"), ("midi", "MIDI track")]);
        choice(ui, "Note detection", &mut self.mode, [("pitched", "Pitched"), ("percussive", "Percussive")]);
        choice(ui, "Original audio", &mut self.source, [("keep", "Keep source clips"), ("mute", "Mute source clips")]);
        choice(ui, "Output clips", &mut self.layout, [("consolidated", "One consolidated clip"), ("individual", "One clip per source clip")]);
        buttons_enabled(ui, "Extract MIDI", enter, true).then(|| {
            ("edit.extract_audio_as_midi".into(), json!({"kind": self.kind, "mode": self.mode, "source": self.source, "layout": self.layout}))
        })
    }
}

fn choice(ui: &mut Ui, label: &'static str, selected: &mut &'static str, choices: [(&'static str, &'static str); 2]) {
    let value = choices.iter().find(|(id, _)| *id == *selected).map_or(choices[0].1, |(_, name)| *name);
    ComboBox::from_label(text(label))
        .selected_text(text(value))
        .show_ui(ui, |ui| {
            for (id, name) in choices {
                ui.selectable_value(selected, id, text(name));
            }
        })
        .response
        .accessible_name(text(label));
}
