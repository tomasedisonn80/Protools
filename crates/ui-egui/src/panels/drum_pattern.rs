use crate::{SoundApp, localization::text};
use egui::{Role, WidgetInfo};
use serde_json::json;
use soundcraft_model::{Insert, TrackId, drum_pattern};

const COMMAND: &str = "mix.drum_pattern";

pub(super) fn draw(app: &mut SoundApp, ui: &mut egui::Ui, track: TrackId, insert: &Insert) {
    egui::CollapsingHeader::new(text("Step Sequencer")).show(ui, |ui| {
        let mut enabled = drum_pattern::enabled(insert);
        if ui.checkbox(&mut enabled, text("Play Step Pattern")).changed() {
            let _ = app.run(COMMAND, json!({"track": track, "action": "enable", "enabled": enabled}));
        }
        add_lane(app, ui, track, insert);
        egui::ScrollArea::horizontal().show(ui, |ui| {
            egui::Grid::new(("drum_pattern_steps", track)).spacing([3.0, 3.0]).show(ui, |ui| {
                for lane in drum_pattern::lanes(insert) {
                    draw_lane(app, ui, track, lane);
                }
            });
        });
    });
}

fn add_lane(app: &mut SoundApp, ui: &mut egui::Ui, track: TrackId, insert: &Insert) {
    let state = ui.scope_id().with(("drum_pattern_note", track));
    let mut note = ui.data(|data| data.get_temp::<u8>(state)).unwrap_or(36);
    ui.horizontal(|ui| {
        let label = ui.label(text("Pattern MIDI Note"));
        ui.add(egui::DragValue::new(&mut note).range(0..=127)).labelled_by(label.id);
        let exists = drum_pattern::lanes(insert).any(|lane| lane.note == note);
        if ui.add_enabled(!exists, egui::Button::new(text("Add Pattern Lane"))).clicked() {
            let _ = app.run(COMMAND, json!({"track": track, "action": "add_lane", "note": note}));
        }
    });
    ui.data_mut(|data| data.insert_temp(state, note));
}

fn draw_lane(app: &mut SoundApp, ui: &mut egui::Ui, track: TrackId, lane: drum_pattern::DrumPatternLane) {
    let drum_pattern::DrumPatternLane { note, steps } = lane;
    let remove = ui.button(text("Remove Lane"));
    remove.widget_info(|| WidgetInfo::labeled(Role::Button, true, crate::localized_format!("Remove Lane for Pad {note}", note = note)));
    if remove.clicked() {
        let _ = app.run(COMMAND, json!({"track": track, "action": "remove_lane", "note": note}));
    }
    ui.label(format!("{} ({note})", soundcraft_midi::note_name(note)));
    for step in 1..=drum_pattern::STEPS {
        let on = steps & (1 << (step - 1)) != 0;
        let cell = ui.add_sized([26.0, 24.0], egui::Button::selectable(on, step.to_string()));
        cell.widget_info(|| {
            WidgetInfo::selected(Role::Button, true, on, crate::localized_format!("Step {step} for Pad {note}", step = step, note = note))
        });
        if cell.clicked() {
            let _ = app.run(COMMAND, json!({"track": track, "action": "set_step", "note": note, "step": step, "enabled": !on}));
        }
    }
    ui.end_row();
}
