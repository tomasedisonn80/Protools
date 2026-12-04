use crate::{SoundApp, localization::text};
use egui::{Role, WidgetInfo};
use serde_json::json;
use soundcraft_model::{Insert, TrackId, drum_pattern};

const COMMAND: &str = "mix.drum_pattern";
const EXPORT: &str = "file.export_drum_pattern";
const EXPORT_AUDIO: &str = "file.export_drum_pattern_audio";

pub(super) fn draw(app: &mut SoundApp, ui: &mut egui::Ui, track: TrackId, insert: &Insert) {
    egui::CollapsingHeader::new(text("Step Sequencer")).show(ui, |ui| {
        ui.horizontal(|ui| {
            let mut enabled = drum_pattern::enabled(insert);
            if ui.checkbox(&mut enabled, text("Play Step Pattern")).changed() {
                let _ = app.run(COMMAND, json!({"track": track, "action": "enable", "enabled": enabled}));
            }
            let mut seed = drum_pattern::seed(insert);
            let label = ui.label(text("Pattern Seed"));
            if ui.add(egui::DragValue::new(&mut seed).range(0..=drum_pattern::MAX_SEED)).labelled_by(label.id).changed() {
                let _ = app.run(COMMAND, json!({"track": track, "action": "set_seed", "seed": seed}));
            }
        });
        add_lane(app, ui, track, insert);
        draw_export(app, ui, track);
        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            for lane in drum_pattern::lanes(insert) {
                ui.push_id(lane.note, |ui| {
                    ui.group(|ui| draw_lane(app, ui, track, insert, lane));
                });
            }
        });
    });
}

fn draw_export(app: &mut SoundApp, ui: &mut egui::Ui, track: TrackId) {
    let state = ui.scope_id().with(("drum_pattern_export_bars", track));
    let mut bars = ui.data(|data| data.get_temp::<u8>(state)).unwrap_or(1);
    ui.horizontal(|ui| {
        let label = ui.label(text("Export Bars"));
        ui.add(egui::DragValue::new(&mut bars).range(1..=drum_pattern::MAX_EXPORT_BARS)).labelled_by(label.id);
        let export = ui.add_enabled(app.services.pick_save.is_some(), egui::Button::new(text("Export Pattern MIDI…")));
        if export.clicked()
            && let Some(path) = app.services.pick_save.as_ref().and_then(|pick| pick(EXPORT, std::path::Path::new("Drum Pattern.mid")))
        {
            match crate::dialogs::unicode(&path) {
                Ok(path) => {
                    let _ = app.run(EXPORT, json!({"track":track,"path":path,"bars":bars}));
                }
                Err(error) => app.ui.status = crate::localization::error_text(&error.to_string()),
            }
        }
        let audio = ui.add_enabled(app.services.pick_folder.is_some(), egui::Button::new(text("Export Lane Audio…")));
        if audio.clicked()
            && let Some(directory) = app.services.pick_folder.as_ref().and_then(|pick| pick(std::path::Path::new(".")))
        {
            match crate::dialogs::unicode(&directory) {
                Ok(directory) => {
                    if app.run(EXPORT_AUDIO, json!({"track":track,"dir":directory,"bars":bars})).is_ok() {
                        app.ui.status = text("Pattern lane audio exported.").into();
                    }
                }
                Err(error) => app.ui.status = crate::localization::error_text(&error.to_string()),
            }
        }
    });
    ui.data_mut(|data| data.insert_temp(state, bars));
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

fn draw_lane(app: &mut SoundApp, ui: &mut egui::Ui, track: TrackId, insert: &Insert, lane: drum_pattern::DrumPatternLane) {
    let drum_pattern::DrumPatternLane { note, steps, mut length, .. } = lane;
    ui.horizontal(|ui| {
        ui.label(format!("{} ({note})", soundcraft_midi::note_name(note)));
        let label = ui.label(text("Cycle Length"));
        label.widget_info(|| WidgetInfo::labeled(Role::Label, true, crate::localized_format!("Cycle Length for Pad {note}", note = note)));
        if ui.add(egui::DragValue::new(&mut length).range(1..=drum_pattern::STEPS)).labelled_by(label.id).changed() {
            let _ = app.run(COMMAND, json!({"track": track, "action": "set_length", "note": note, "length": length}));
        }
        let remove = ui.button(text("Remove Lane"));
        remove.widget_info(|| WidgetInfo::labeled(Role::Button, true, crate::localized_format!("Remove Lane for Pad {note}", note = note)));
        if remove.clicked() {
            let _ = app.run(COMMAND, json!({"track": track, "action": "remove_lane", "note": note}));
        }
    });
    draw_timing(app, ui, track, lane);
    draw_playback(app, ui, track, lane);
    egui::Grid::new("step_cells").spacing([3.0, 3.0]).show(ui, |ui| {
        for step in 1..=drum_pattern::STEPS {
            let active = step <= length;
            let on = active && steps & (1 << (step - 1)) != 0;
            let button = egui::Button::selectable(on, step.to_string()).min_size(egui::vec2(26.0, 24.0));
            let cell = ui.add_enabled(active, button);
            cell.widget_info(|| {
                WidgetInfo::selected(Role::Button, active, on, crate::localized_format!("Step {step} for Pad {note}", step = step, note = note))
            });
            if cell.clicked() {
                let _ = app.run(COMMAND, json!({"track": track, "action": "set_step", "note": note, "step": step, "enabled": !on}));
            }
            if step.is_multiple_of(8) {
                ui.end_row();
            }
        }
    });
    draw_step_settings(app, ui, track, insert, note);
}

fn draw_timing(app: &mut SoundApp, ui: &mut egui::Ui, track: TrackId, lane: drum_pattern::DrumPatternLane) {
    let drum_pattern::DrumPatternLane { note, mut swing, mut offset_ticks, .. } = lane;
    ui.horizontal(|ui| {
        let label = ui.label(text("Swing (%)"));
        label.widget_info(|| WidgetInfo::labeled(Role::Label, true, crate::localized_format!("Swing (%) for Pad {note}", note = note)));
        if ui.add(egui::DragValue::new(&mut swing).range(0..=drum_pattern::MAX_SWING)).labelled_by(label.id).changed() {
            let _ = app.run(COMMAND, json!({"track": track, "action": "set_swing", "note": note, "swing": swing}));
        }
        let label = ui.label(text("Timing Offset (ticks)"));
        label.widget_info(|| WidgetInfo::labeled(Role::Label, true, crate::localized_format!("Timing Offset (ticks) for Pad {note}", note = note)));
        let limit = drum_pattern::MAX_OFFSET_TICKS;
        if ui.add(egui::DragValue::new(&mut offset_ticks).range(-limit..=limit)).labelled_by(label.id).changed() {
            let _ = app.run(COMMAND, json!({"track": track, "action": "set_offset", "note": note, "offset_ticks": offset_ticks}));
        }
    });
}

fn draw_playback(app: &mut SoundApp, ui: &mut egui::Ui, track: TrackId, lane: drum_pattern::DrumPatternLane) {
    ui.horizontal(|ui| {
        subdivision_picker(app, ui, track, lane);
        direction_picker(app, ui, track, lane);
    });
}

fn subdivision_picker(app: &mut SoundApp, ui: &mut egui::Ui, track: TrackId, lane: drum_pattern::DrumPatternLane) {
    let drum_pattern::DrumPatternLane { note, subdivision, .. } = lane;
    let current = text(subdivision.label);
    let label = crate::localized_format!("Subdivision {value}", value = current);
    let response = ui
        .menu_button(label, |ui| {
            for candidate in drum_pattern::DrumSubdivision::ALL {
                if ui.selectable_label(candidate == subdivision, text(candidate.label)).clicked() {
                    let _ = app.run(COMMAND, json!({"track": track, "action": "set_subdivision", "note": note, "subdivision": candidate.id}));
                    ui.close();
                }
            }
        })
        .response;
    response.widget_info(|| {
        WidgetInfo::labeled(Role::Button, true, crate::localized_format!("Subdivision for Pad {note} · {value}", note = note, value = current))
    });
}

fn direction_picker(app: &mut SoundApp, ui: &mut egui::Ui, track: TrackId, lane: drum_pattern::DrumPatternLane) {
    let drum_pattern::DrumPatternLane { note, direction, .. } = lane;
    let current = text(direction.label());
    let label = crate::localized_format!("Direction {value}", value = current);
    let response = ui
        .menu_button(label, |ui| {
            for candidate in drum_pattern::DrumDirection::ALL {
                let choice = ui.selectable_label(candidate == direction, text(candidate.label()));
                let choice = if candidate == drum_pattern::DrumDirection::Alternating {
                    choice.on_hover_text(text("Play forward and then backward without repeating the endpoints."))
                } else {
                    choice
                };
                if choice.clicked() {
                    let _ = app.run(COMMAND, json!({"track": track, "action": "set_direction", "note": note, "direction": candidate.id()}));
                    ui.close();
                }
            }
        })
        .response;
    response.widget_info(|| {
        WidgetInfo::labeled(Role::Button, true, crate::localized_format!("Direction for Pad {note} · {value}", note = note, value = current))
    });
}

fn draw_step_settings(app: &mut SoundApp, ui: &mut egui::Ui, track: TrackId, insert: &Insert, note: u8) {
    let header = egui::CollapsingHeader::new(text("Step Settings")).show(ui, |ui| {
        let state = ui.scope_id().with(("drum_setting_step", note));
        let mut step = ui.data(|data| data.get_temp::<u8>(state)).unwrap_or(1);
        ui.horizontal(|ui| {
            let label = ui.label(text("Step Number"));
            label.widget_info(|| WidgetInfo::labeled(Role::Label, true, crate::localized_format!("Step Number for Pad {note}", note = note)));
            ui.add(egui::DragValue::new(&mut step).range(1..=drum_pattern::STEPS)).labelled_by(label.id);
            let label = ui.label(text("Probability (%)"));
            label.widget_info(|| WidgetInfo::labeled(Role::Label, true, crate::localized_format!("Probability (%) for Pad {note}", note = note)));
            let mut probability = drum_pattern::step_probability(insert, note, step);
            if ui.add(egui::DragValue::new(&mut probability).range(0..=100)).labelled_by(label.id).changed() {
                let _ = app.run("mix.drum_pattern_step", json!({"track":track,"note":note,"step":step,"probability":probability}));
            }
        });
        ui.horizontal(|ui| {
            let label = ui.label(text("Pitch (semitones)"));
            label.widget_info(|| WidgetInfo::labeled(Role::Label, true, crate::localized_format!("Pitch (semitones) for Pad {note}", note = note)));
            let limit = drum_pattern::MAX_STEP_PITCH;
            let mut pitch = drum_pattern::step_pitch(insert, note, step);
            if ui.add(egui::DragValue::new(&mut pitch).range(-limit..=limit)).labelled_by(label.id).changed() {
                let _ = app.run("mix.drum_pattern_step", json!({"track":track,"note":note,"step":step,"semitones":pitch}));
            }
        });
        ui.horizontal(|ui| {
            let label = ui.label(text("Pan (%)"));
            label.widget_info(|| WidgetInfo::labeled(Role::Label, true, crate::localized_format!("Pan (%) for Pad {note}", note = note)));
            let mut pan = drum_pattern::step_pan(insert, note, step);
            if ui.add(egui::DragValue::new(&mut pan).range(-100..=100)).labelled_by(label.id).changed() {
                let _ = app.run("mix.drum_pattern_step", json!({"track":track,"note":note,"step":step,"pan":pan}));
            }
            let label = ui.label(text("Velocity"));
            label.widget_info(|| WidgetInfo::labeled(Role::Label, true, crate::localized_format!("Velocity for Pad {note}", note = note)));
            let mut velocity = drum_pattern::step_velocity(insert, note, step);
            if ui.add(egui::DragValue::new(&mut velocity).range(1..=127)).labelled_by(label.id).changed() {
                let _ = app.run("mix.drum_pattern_step", json!({"track":track,"note":note,"step":step,"velocity":velocity}));
            }
        });
        ui.data_mut(|data| data.insert_temp(state, step));
    });
    let open = header.body_returned.is_some();
    header
        .header_response
        .widget_info(|| WidgetInfo::selected(Role::Button, true, open, crate::localized_format!("Step Settings for Pad {note}", note = note)));
}
