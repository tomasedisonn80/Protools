use crate::{SoundApp, localization::text};
use serde_json::json;
use soundcraft_engine::deck::DeckChannelProfiles;
use soundcraft_model::TrackId;
use std::path::Path;

#[derive(Clone)]
struct Draft {
    name: String,
    track: Option<TrackId>,
    channel: u8,
}

pub(super) fn show(app: &mut SoundApp, ui: &mut egui::Ui, device: &str, locked: bool) {
    let config = DeckChannelProfiles::from_session(app.engine.session());
    let id = ui.make_persistent_id("deck_arming_profile");
    let mut draft = ui.data(|data| data.get_temp::<Draft>(id)).unwrap_or_else(|| Draft {
        name: config.selected.clone().unwrap_or_default(),
        track: None,
        channel: 1,
    });
    profile_selector(app, ui, &config, &mut draft);
    mapping_controls(app, ui, &config, &mut draft);
    let ready = !locked && Path::new(device).is_absolute() && config.selected.is_some() && !app.engine.target_tracks().is_empty();
    ui.horizontal_wrapped(|ui| {
        for (label, value) in [("Arm selected tracks on deck", true), ("Disarm selected tracks on deck", false)] {
            if ui.add_enabled(ready, egui::Button::new(text(label))).clicked() {
                let _ = app.run("transport.deck_arm", json!({"device":device,"value":value}));
            }
        }
    });
    ui.data_mut(|data| data.insert_temp(id, draft));
}

fn profile_selector(app: &mut SoundApp, ui: &mut egui::Ui, config: &DeckChannelProfiles, draft: &mut Draft) {
    let mut selected = config.selected.clone();
    let label = ui.label(text("Active deck channel profile"));
    let combo =
        egui::ComboBox::from_id_salt("active_deck_profile").selected_text(config.selected.as_deref().unwrap_or(text("None"))).show_ui(ui, |ui| {
            ui.selectable_value(&mut selected, None, text("None"));
            for name in config.profiles.keys() {
                ui.selectable_value(&mut selected, Some(name.clone()), name);
            }
        });
    combo.response.labelled_by(label.id);
    if selected != config.selected {
        if let Some(name) = &selected {
            draft.name = name.clone();
        }
        let _ = app.run("setup.deck_channel_profile", json!({"select":selected}));
    }
}

fn mapping_controls(app: &mut SoundApp, ui: &mut egui::Ui, config: &DeckChannelProfiles, draft: &mut Draft) {
    ui.horizontal_wrapped(|ui| {
        let label = ui.label(text("Deck profile name"));
        ui.add(egui::TextEdit::singleline(&mut draft.name).desired_width(110.0)).labelled_by(label.id);
        let s = app.engine.session();
        let selected = draft.track.and_then(|id| s.track(id));
        let label = ui.label(text("Track to map"));
        let combo = egui::ComboBox::from_id_salt("deck_mapping_track")
            .selected_text(selected.map_or(text("Choose a track"), |track| track.name.as_str()))
            .show_ui(ui, |ui| {
                for track in s.tracks.iter().filter(|track| track.kind.has_playlist()) {
                    ui.selectable_value(&mut draft.track, Some(track.id), &track.name);
                }
            });
        combo.response.labelled_by(label.id);
    });
    ui.horizontal_wrapped(|ui| {
        let label = ui.label(text("Deck channel"));
        ui.add(egui::DragValue::new(&mut draft.channel).range(1..=64)).labelled_by(label.id);
        let name = draft.name.trim();
        let existing = draft.track.and_then(|track| config.profiles.get(name)?.get(&track)).copied();
        let can_map = draft.track.is_some() && !name.is_empty();
        if ui.add_enabled(can_map, egui::Button::new(text("Map deck channel"))).clicked() {
            let _ = app.run("setup.deck_channel_profile", json!({"name":name,"track":draft.track,"channel":draft.channel}));
        }
        if let Some(channel) = existing {
            ui.label(crate::localized_format!("Mapped to channel {channel}", channel = channel));
            if ui.button(text("Remove deck mapping")).clicked() {
                let _ = app.run("setup.deck_channel_profile", json!({"name":name,"track":draft.track,"channel":null}));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{ChannelFormat, TrackKind};

    #[test]
    fn the_deck_arming_panel_selects_a_named_profile_by_keyboard() {
        let mut engine = crate::Engine::default();
        let track = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Line"));
        engine.execute("setup.deck_channel_profile", &json!({"name":"Remote mix","track":track,"channel":7})).unwrap();
        let app = SoundApp::new(engine, None, crate::Services::default());
        let mut harness = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .build_ui_state(|ui, app| show(app, ui, "", false), app);
        harness.run_steps(2);
        harness.get_by_role_and_label(egui::Role::ComboBox, "Active deck channel profile").focus();
        harness.run_steps(1);
        harness.key_press(egui::Key::Enter);
        harness.run_steps(2);
        harness.get_by_label("Remote mix").focus();
        harness.run_steps(1);
        harness.key_press(egui::Key::Enter);
        harness.run_steps(2);
        let config = DeckChannelProfiles::from_session(harness.state().engine.session());
        assert_eq!(config.selected.as_deref(), Some("Remote mix"));
        assert!(!harness.state().engine.transport.recording);
    }
}
