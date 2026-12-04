use crate::{SoundApp, localization::text};
use egui::{Role, Ui, WidgetInfo};
use serde_json::json;
use soundcraft_dsp::plugins::synth::{MOD_DESTINATIONS, MOD_SLOTS, MOD_SOURCES};
use soundcraft_model::{Insert, TrackId};

pub(super) const INSTRUMENT: &str = "subtractive_synth";
const COMMAND: &str = "mix.instrument_param";

pub(super) fn owns(parameter: &str) -> bool {
    parameter.starts_with("lfo_") || MOD_SLOTS.iter().flatten().any(|&id| id == parameter)
}

pub(super) fn draw(app: &mut SoundApp, ui: &mut Ui, track: TrackId, insert: &Insert) {
    egui::CollapsingHeader::new(text("Modulation Matrix")).show(ui, |ui| {
        ui.horizontal(|ui| {
            let label = ui.label(text("LFO Rate (Hz)"));
            let mut rate = insert.params.get("lfo_rate").copied().unwrap_or(1.0);
            if ui.add(egui::DragValue::new(&mut rate).range(0.05..=20.0).speed(0.05)).labelled_by(label.id).changed() {
                let _ = app.run(COMMAND, json!({"track":track,"param":"lfo_rate","value":rate}));
            }
        });
        for (index, [source, destination, depth]) in MOD_SLOTS.into_iter().enumerate() {
            let route = index + 1;
            ui.horizontal_wrapped(|ui| {
                let source_label = crate::localized_format!("Source {route}", route = route);
                if let Some(value) = choice(ui, insert, source, &source_label, MOD_SOURCES) {
                    let _ = app.run(COMMAND, json!({"track":track,"param":source,"value":value}));
                }
                let destination_label = crate::localized_format!("Destination {route}", route = route);
                if let Some(value) = choice(ui, insert, destination, &destination_label, MOD_DESTINATIONS) {
                    let _ = app.run(COMMAND, json!({"track":track,"param":destination,"value":value}));
                }
                let label = ui.label(text("Amount (%)"));
                label.widget_info(|| WidgetInfo::labeled(Role::Label, true, crate::localized_format!("Amount (%) for Route {route}", route = route)));
                let mut amount = insert.params.get(depth).copied().unwrap_or(0.0);
                if ui.add(egui::DragValue::new(&mut amount).range(-100.0..=100.0)).labelled_by(label.id).changed() {
                    let _ = app.run(COMMAND, json!({"track":track,"param":depth,"value":amount}));
                }
            });
        }
    });
}

fn choice(ui: &mut Ui, insert: &Insert, id: &str, name: &str, choices: &[&str]) -> Option<usize> {
    let current = (insert.params.get(id).copied().unwrap_or(0.0) as usize).min(choices.len() - 1);
    let mut selected = current;
    let label = ui.label(name);
    egui::ComboBox::from_id_salt(id)
        .selected_text(text(choices[current]))
        .show_ui(ui, |ui| {
            for (index, item) in choices.iter().enumerate() {
                ui.selectable_value(&mut selected, index, text(item));
            }
        })
        .response
        .labelled_by(label.id);
    (selected != current).then_some(selected)
}
