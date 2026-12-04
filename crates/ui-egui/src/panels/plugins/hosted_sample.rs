use crate::SoundApp;
use serde_json::json;
use soundcraft_model::{ClipId, TrackId};

pub(crate) fn show(app: &mut SoundApp, ui: &mut egui::Ui, track: TrackId, plugin: &str) {
    if !soundcraft_clap_host::supports_sample_input(plugin) {
        return;
    }
    let cue = crate::localization::text("Drop an Audio Clip Here");
    let response = ui.add(egui::Button::new(cue).min_size(egui::vec2(220.0, 38.0)));
    app.clip_sample_drop_targets.push((response.rect, response.layer_id, track));
    if response.clicked() {
        let selected = &app.engine.session().edit.selected_clips;
        if let [clip] = selected.as_slice() {
            load(app, track, *clip);
        } else {
            app.ui.status = crate::localization::text("Select one audio clip to load").into();
        }
    }
}

pub(crate) fn drop_clip(app: &mut SoundApp, ctx: &egui::Context, point: egui::Pos2, clip: ClipId) -> bool {
    let layer = ctx.layer_id_at(point);
    let Some((_, _, track)) =
        app.clip_sample_drop_targets.iter().rev().find(|(rect, owner, _)| rect.contains(point) && Some(*owner) == layer).copied()
    else {
        return false;
    };
    if !app.engine.session().find_clip(clip).is_some_and(|(_, clip)| clip.is_audio()) {
        return false;
    }
    load(app, track, clip);
    true
}

fn load(app: &mut SoundApp, track: TrackId, clip: ClipId) {
    match app.run("mix.plugin_sample_from_clip", json!({"track": track, "clip": clip})) {
        Ok(_) => app.ui.status = crate::localization::text("Edited clip loaded into the plug-in").into(),
        Err(error) => app.ui.status = crate::localization::error_text(&error.to_string()),
    }
}
