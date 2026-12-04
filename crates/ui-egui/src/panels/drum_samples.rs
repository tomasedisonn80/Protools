use crate::{SoundApp, localization::text};
use serde_json::json;
use soundcraft_model::{
    Insert, TrackId,
    drum_samples::{MAX_DRUM_SAMPLE_GAIN, MAX_DRUM_SAMPLE_SLOT, drum_delay_sends, drum_round_robin_pads, drum_samples},
    plugin_aux,
};

pub(super) fn draw(app: &mut SoundApp, ui: &mut egui::Ui, track: TrackId, insert: &Insert) {
    let state = ui.scope_id().with(("drum_sample_note", track));
    let mut note = ui.data(|data| data.get_temp::<u8>(state)).unwrap_or(36);
    ui.horizontal(|ui| {
        let label = ui.label(text("Pad MIDI Note"));
        ui.add(egui::DragValue::new(&mut note).range(0..=127)).labelled_by(label.id);
        ui.label(soundcraft_midi::note_name(note));
    });
    ui.data_mut(|data| data.insert_temp(state, note));

    let mut round_robin = drum_round_robin_pads(insert) & (1u128 << note) != 0;
    ui.horizontal(|ui| {
        if ui
            .checkbox(&mut round_robin, text("Round Robin"))
            .on_hover_text(text("Cycle slots in each velocity layer. Stop, seek, or edit a layer to start its cycle again."))
            .changed()
        {
            let _ = app.run("mix.drum_pad_round_robin", json!({"track": track, "note": note, "enabled": round_robin}));
        }
        draw_output(app, ui, track, insert, note);
    });

    let mut send = drum_delay_sends(insert)[usize::from(note)];
    ui.horizontal(|ui| {
        let label = ui.label(text("Delay Send (%)"));
        label.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Label, true, crate::localized_format!("Delay Send (%) for Pad {note}", note = note))
        });
        if ui.add(egui::DragValue::new(&mut send).range(0..=100)).labelled_by(label.id).changed() {
            let _ = app.run("mix.drum_pad_delay_send", json!({"track":track,"note":note,"percent":send}));
        }
    });

    let velocity_state = ui.scope_id().with(("drum_sample_velocity", track));
    let mut velocity = ui.data(|data| data.get_temp::<u8>(velocity_state)).unwrap_or(1);
    let mut layers: Vec<_> = drum_samples(insert).filter(|(layer, _)| layer.note == note).collect();
    layers.sort_unstable_by_key(|(layer, _)| *layer);
    let mut boundaries: Vec<_> = layers.iter().map(|(layer, _)| layer.minimum_velocity).collect();
    boundaries.dedup();
    ui.horizontal(|ui| {
        let label = ui.label(text("Minimum Velocity"));
        ui.add(egui::DragValue::new(&mut velocity).range(1..=127)).labelled_by(label.id);
        if !boundaries.is_empty() {
            ui.menu_button(text("Velocity Layers"), |ui| {
                for (index, &min) in boundaries.iter().enumerate() {
                    let max = boundaries.get(index + 1).map_or(127, |next| next - 1);
                    if ui.selectable_label(velocity == min, format!("{min}–{max}")).clicked() {
                        velocity = min;
                        ui.close();
                    }
                }
            });
        }
    });
    ui.data_mut(|data| data.insert_temp(velocity_state, velocity));

    let slot_state = ui.scope_id().with(("drum_sample_slot", track));
    let mut slot = ui.data(|data| data.get_temp::<u8>(slot_state)).unwrap_or(1);
    ui.horizontal(|ui| {
        let label = ui.label(text("Sample Slot"));
        ui.add(egui::DragValue::new(&mut slot).range(1..=MAX_DRUM_SAMPLE_SLOT)).labelled_by(label.id);
    });
    ui.data_mut(|data| data.insert_temp(slot_state, slot));
    let sample = layers.iter().find_map(|(layer, sample)| (layer.minimum_velocity == velocity && layer.slot == slot).then_some(*sample));
    let source = sample.map(|sample| sample.source);
    if let Some(sample) = sample {
        let mut gain = sample.gain * 100.0;
        ui.horizontal(|ui| {
            let label = ui.label(text("Sample Gain (%)"));
            if ui.add(egui::DragValue::new(&mut gain).range(0.0..=100.0 * MAX_DRUM_SAMPLE_GAIN).fixed_decimals(1)).labelled_by(label.id).changed() {
                let _ = app.run(
                    "mix.drum_pad_gain",
                    json!({"track": track, "note": note, "minimum_velocity": velocity, "slot": slot, "gain_percent": gain}),
                );
            }
        });
    }
    ui.horizontal(|ui| {
        let pick = app.services.pick_open.as_ref();
        if ui.add_enabled(pick.is_some(), egui::Button::new(text("Load Pad Sample…"))).clicked()
            && let Some(path) = pick.and_then(|pick| pick("mix.drum_pad_load", craft_audio::DECODE_EXTENSIONS))
        {
            match crate::dialogs::unicode(&path) {
                Ok(path) => {
                    let _ =
                        app.run("mix.drum_pad_load", json!({"track": track, "note": note, "minimum_velocity": velocity, "slot": slot, "path": path}));
                }
                Err(error) => app.ui.status = crate::localization::error_text(&error.to_string()),
            }
        }
        let mut selected = None;
        ui.menu_button(text("Assign Session Sample…"), |ui| {
            let session = app.engine.session();
            let mut options = session
                .sources
                .iter()
                .filter(|source| session.pool.get(source.id).is_some_and(|audio| (1..=2).contains(&audio.buffer.num_channels())))
                .peekable();
            if options.peek().is_none() {
                ui.label(text("No Available Samples"));
            }
            for audio in options {
                if ui.selectable_label(source == Some(audio.id), &audio.name).clicked() {
                    selected = Some(audio.id);
                    ui.close();
                }
            }
        });
        if let Some(source) = selected {
            let _ = app.run("mix.drum_pad_load", json!({"track": track, "note": note, "minimum_velocity": velocity, "slot": slot, "source": source}));
        }
        if ui.add_enabled(source.is_some(), egui::Button::new(text("Clear Pad Sample"))).clicked() {
            let _ = app.run("mix.drum_pad_clear", json!({"track": track, "note": note, "minimum_velocity": velocity, "slot": slot}));
        }
    });
    let session = app.engine.session();
    match source {
        Some(id) => {
            let name = session.source(id).map_or_else(|| text("Missing Sample"), |source| source.name.as_str());
            if session.pool.contains(id) {
                ui.label(name);
            } else {
                ui.label(crate::localized_format!("{name} · Sample Offline", name = name));
            }
        }
        None => {
            ui.label(text(if layers.is_empty() { "Default Pad Sound" } else { "No Sample in Slot" }));
        }
    }
}

fn draw_output(app: &mut SoundApp, ui: &mut egui::Ui, track: TrackId, insert: &Insert, note: u8) {
    let session = app.engine.session();
    let current = plugin_aux::routes(&session.edit)
        .find(|route| route.track == track && route.slot.is_none() && route.plugin == insert.plugin && route.port == u32::from(note))
        .map(|route| route.bus);
    let main = text("Main Kit");
    let caption = current.and_then(|bus| session.bus(bus)).map_or(main, |bus| bus.name.as_str());
    let mut selected = current;
    let label = ui.label(text("Pad Output"));
    egui::ComboBox::from_id_salt(("drum_pad_output", track))
        .selected_text(caption)
        .width(100.0)
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut selected, None, main);
            for bus in session.busses.iter().filter(|bus| bus.format.channels() == 2) {
                ui.selectable_value(&mut selected, Some(bus.id), &bus.name);
            }
        })
        .response
        .labelled_by(label.id);
    if selected != current {
        let _ = app.run("mix.plugin_aux_output", json!({"track":track,"slot":"instrument","port":note,"bus":selected}));
    }
}
