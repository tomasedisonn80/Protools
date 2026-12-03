//! Track presets capture the hosted plugin's current state before writing the model.

#[path = "../../../clap-host/tests/common/mod.rs"]
mod common;

use egui_kittest::{Harness, kittest::Queryable};
use serde_json::{Value, json};
use soundcraft_engine::Engine;
use soundcraft_model::{ChannelFormat, Insert, TrackKind, b64};
use soundcraft_playback::Player;
use soundcraft_ui_egui::{Services, SoundApp};

#[test]
fn track_preset_captures_live_plugin_state_before_serializing() {
    common::fixture_dir();
    let mut engine = Engine::default();
    let track = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Vox"));
    engine.session_mut().track_mut(track).unwrap().mixer.inserts[0] = Some(Insert::new("clap:org.soundcraft.test.gain"));
    let player = Player::new(engine.session_arc());
    let states = player.capture_states();
    assert_eq!(states.len(), 1, "the synthetic CLAP plugin must load even without an audio device");
    assert_eq!((states[0].0, states[0].1), (track, 0));
    let live = states[0].2.clone();

    // The model still holds the earlier capture while the live plugin has its current settings.
    let stale: Vec<u8> = [0.25_f64, 0.0].into_iter().flat_map(f64::to_le_bytes).collect();
    assert_ne!(live, stale);
    engine.session_mut().track_mut(track).unwrap().mixer.inserts[0].as_mut().unwrap().set_state_bytes(&stale);
    let mut app = SoundApp::new(engine, Some(player), Services::default());
    assert_eq!(app.engine.session().track(track).unwrap().mixer.inserts[0].as_ref().unwrap().state_bytes(), Some(stale));

    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("track-preset-state-{}.json", std::process::id()));
    app.run("track.save_preset", json!({"track": track.0, "path": path.to_string_lossy()})).unwrap();
    let preset: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    std::fs::remove_file(path).unwrap();
    assert_eq!(preset["mixer"]["inserts"][0]["state"], b64::encode(&live), "the preset must contain the current hosted state");
}

#[test]
fn folder_preset_dialog_can_save_the_folder_alone_and_recall_it() {
    let mut engine = Engine::default();
    engine.execute("track.new", &json!({"kind": "folder", "name": "Vocals"})).unwrap();
    engine.execute("track.new", &json!({"name": "Lead"})).unwrap();
    engine.execute("track.move_to_folder", &json!({"track": "Lead", "folder": "Vocals"})).unwrap();
    engine.execute("edit.select", &json!({"track": "Vocals"})).unwrap();

    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("folder-preset-dialog-{}.json", std::process::id()));
    let save = path.clone();
    let open = path.clone();
    let services = Services {
        pick_save: Some(Box::new(move |_, _| Some(save.clone()))),
        pick_open: Some(Box::new(move |_, _| Some(open.clone()))),
        ..Services::default()
    };
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1400.0, 900.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            SoundApp::new(engine, None, services),
        );
    soundcraft_ui_egui::menus::invoke_menu(h.state_mut(), "track.save_preset", "Track > Save Track Preset...");
    h.run_steps(4);
    h.get_by_label("Include Member Tracks").click();
    h.run_steps(2);
    h.get_by_label("Inserts").click();
    h.run_steps(2);
    h.get_by_label("Automation").click();
    h.run_steps(2);
    h.get_by_label("Browse…").click();
    h.run_steps(2);
    h.get_by_label("OK").click();
    h.run_steps(3);
    let preset: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(preset["tracks"].as_array().unwrap().len(), 1);
    assert_eq!(preset["recall"]["inserts"], false);
    assert_eq!(preset["recall"]["automation"], true);
    assert_eq!(preset["recall"]["comments"], true);

    h.state_mut().run("session.new", json!({"name": "Receiver"})).unwrap();
    soundcraft_ui_egui::menus::invoke_menu(h.state_mut(), "track.load_preset", "Track > Load Track Preset...");
    h.run_steps(4);
    h.get_by_label("Browse…").click();
    h.run_steps(2);
    h.get_by_label("OK").click();
    h.run_steps(3);
    let s = h.state().engine.session();
    assert_eq!(s.tracks.len(), 1);
    assert!(s.track_by_name("Vocals").unwrap().is_folder());
    std::fs::remove_file(path).unwrap();
}
