use crate::{SoundApp, localization::text};
use egui::{Role, Ui, WidgetInfo};
use serde_json::json;
use soundcraft_dsp::plugins::synth::{ARP_ORDERS, LFO_DIVISIONS, LFO_MODES, LFO_RESTART, MOD_DESTINATIONS, MOD_SLOTS, MOD_SOURCES, SYNTH_INFO};
use soundcraft_model::{Insert, TrackId};

pub(super) const INSTRUMENT: &str = "subtractive_synth";
const COMMAND: &str = "mix.instrument_param";

pub(super) fn owns(parameter: &str) -> bool {
    parameter.starts_with("lfo_") || parameter.starts_with("arp_") || MOD_SLOTS.iter().flatten().any(|&id| id == parameter)
}

pub(super) fn draw(app: &mut SoundApp, ui: &mut Ui, track: TrackId, insert: &Insert) {
    egui::CollapsingHeader::new(text("Modulation Matrix")).show(ui, |ui| {
        draw_lfo(app, ui, track, insert);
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

pub(super) fn draw_arpeggiator(app: &mut SoundApp, ui: &mut Ui, track: TrackId, insert: &Insert) {
    egui::CollapsingHeader::new(text("Arpeggiator")).show(ui, |ui| {
        let mut enabled = parameter(insert, "arp_enable") >= 0.5;
        if ui.checkbox(&mut enabled, text("Enable Arpeggiator")).changed() {
            let _ = app.run(COMMAND, json!({"track":track,"param":"arp_enable","value":u8::from(enabled)}));
        }
        ui.horizontal_wrapped(|ui| {
            if let Some(value) = choice(ui, insert, "arp_order", text("Arpeggiator Order"), ARP_ORDERS) {
                let _ = app.run(COMMAND, json!({"track":track,"param":"arp_order","value":value}));
            }
            if let Some(value) = choice(ui, insert, "arp_division", text("Arpeggiator Subdivision"), LFO_DIVISIONS) {
                let _ = app.run(COMMAND, json!({"track":track,"param":"arp_division","value":value}));
            }
            let label = ui.label(text("Arpeggiator Gate (%)"));
            let mut gate = parameter(insert, "arp_gate");
            if ui.add(egui::DragValue::new(&mut gate).range(1.0..=100.0)).labelled_by(label.id).changed() {
                let _ = app.run(COMMAND, json!({"track":track,"param":"arp_gate","value":gate}));
            }
        });
    });
}

fn draw_lfo(app: &mut SoundApp, ui: &mut Ui, track: TrackId, insert: &Insert) {
    ui.horizontal_wrapped(|ui| {
        let sync = parameter(insert, "lfo_mode") >= 0.5;
        if let Some(value) = choice(ui, insert, "lfo_mode", text("LFO Mode"), LFO_MODES) {
            let _ = app.run(COMMAND, json!({"track":track,"param":"lfo_mode","value":value}));
        }
        if sync {
            if let Some(value) = choice(ui, insert, "lfo_division", text("LFO Subdivision"), LFO_DIVISIONS) {
                let _ = app.run(COMMAND, json!({"track":track,"param":"lfo_division","value":value}));
            }
        } else {
            let label = ui.label(text("LFO Rate (Hz)"));
            let mut rate = parameter(insert, "lfo_rate");
            if ui.add(egui::DragValue::new(&mut rate).range(0.05..=20.0).speed(0.05)).labelled_by(label.id).changed() {
                let _ = app.run(COMMAND, json!({"track":track,"param":"lfo_rate","value":rate}));
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        if let Some(value) = choice(ui, insert, "lfo_restart", text("LFO Restart"), LFO_RESTART) {
            let _ = app.run(COMMAND, json!({"track":track,"param":"lfo_restart","value":value}));
        }
        let label = ui.label(text("LFO Start Phase (°)"));
        let mut phase = parameter(insert, "lfo_phase");
        if ui.add(egui::DragValue::new(&mut phase).range(0.0..=360.0)).labelled_by(label.id).changed() {
            let _ = app.run(COMMAND, json!({"track":track,"param":"lfo_phase","value":phase}));
        }
    });
}

fn parameter(insert: &Insert, id: &str) -> f32 {
    insert.params.get(id).copied().unwrap_or_else(|| SYNTH_INFO.param(id).map_or(0.0, |parameter| parameter.default))
}

fn choice(ui: &mut Ui, insert: &Insert, id: &str, name: &str, choices: &[&str]) -> Option<usize> {
    let current = (parameter(insert, id) as usize).min(choices.len() - 1);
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
