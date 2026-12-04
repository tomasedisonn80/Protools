use crate::SoundApp;
use crate::localization::{Arg, format_positional, text};
use serde_json::json;
use soundcraft_dsp::plugins::drums::{PAD_MUTE, PAD_NAMES, PAD_SOLO};
use soundcraft_model::{Insert, TrackId};

const PLUGIN: &str = "drum_synth";

pub(super) fn uses_pad_controls(plugin: &str, parameter: &str) -> bool {
    plugin == PLUGIN && matches!(parameter, PAD_MUTE | PAD_SOLO)
}

pub(super) fn show(app: &mut SoundApp, ui: &mut egui::Ui, track: TrackId, insert: &Insert) {
    if insert.plugin != PLUGIN {
        return;
    }
    ui.collapsing(text("Drum Pads"), |ui| {
        egui::Grid::new(("drum_pad_controls", track.0)).show(ui, |ui| {
            ui.label(text("Pad"));
            ui.label(text("Mute"));
            ui.label(text("Solo"));
            ui.end_row();
            for (index, name) in PAD_NAMES.iter().enumerate() {
                let pad = text(name);
                let bit = 1u16 << index;
                ui.label(pad);
                for (parameter, label) in [(PAD_MUTE, "Mute {}"), (PAD_SOLO, "Solo {}")] {
                    let original = insert.params.get(parameter).copied().unwrap_or(0.0) as u16;
                    let mut enabled = original & bit != 0;
                    let response = ui.checkbox(&mut enabled, "");
                    let changed = response.changed();
                    response.accessible_name(format_positional(label, &[Arg::new(&pad)]));
                    if changed {
                        let value = if enabled { original | bit } else { original & !bit };
                        let _ = app.run("mix.instrument_param", json!({"track": track.0, "param": parameter, "value": value}));
                    }
                }
                ui.end_row();
            }
        });
    });
}
