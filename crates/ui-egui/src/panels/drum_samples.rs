use crate::{SoundApp, localization::text};
use serde_json::json;
use soundcraft_model::{Insert, TrackId, drum_samples::drum_samples};

pub(super) fn draw(app: &mut SoundApp, ui: &mut egui::Ui, track: TrackId, insert: &Insert) {
    let state = ui.scope_id().with(("drum_sample_note", track));
    let mut note = ui.data(|data| data.get_temp::<u8>(state)).unwrap_or(36);
    ui.horizontal(|ui| {
        let label = ui.label(text("Pad MIDI Note"));
        ui.add(egui::DragValue::new(&mut note).range(0..=127)).labelled_by(label.id);
        ui.label(soundcraft_midi::note_name(note));
    });
    ui.data_mut(|data| data.insert_temp(state, note));

    let source = drum_samples(insert).find_map(|(pad, id)| (pad == note).then_some(id));
    ui.horizontal(|ui| {
        let pick = app.services.pick_open.as_ref();
        if ui.add_enabled(pick.is_some(), egui::Button::new(text("Load Pad Sample…"))).clicked()
            && let Some(path) = pick.and_then(|pick| pick("mix.drum_pad_load", craft_audio::DECODE_EXTENSIONS))
        {
            match crate::dialogs::unicode(&path) {
                Ok(path) => {
                    let _ = app.run("mix.drum_pad_load", json!({"track": track, "note": note, "path": path}));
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
            let _ = app.run("mix.drum_pad_load", json!({"track": track, "note": note, "source": source}));
        }
        if ui.add_enabled(source.is_some(), egui::Button::new(text("Clear Pad Sample"))).clicked() {
            let _ = app.run("mix.drum_pad_clear", json!({"track": track, "note": note}));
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
            ui.label(text("Default Pad Sound"));
        }
    }
}
