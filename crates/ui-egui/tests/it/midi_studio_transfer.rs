use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::{Value, json};
use soundcraft_engine::Engine;
use soundcraft_ui_egui::{Services, SoundApp, menus::invoke_menu};

fn run_file_dialog(app: SoundApp) -> Harness<'static, SoundApp> {
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    h.get_by_label("Browse…").click();
    h.run_steps(3);
    h.get_by_label("OK").click();
    h.run_steps(4);
    h
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn midi_studio_exports_two_profiles_and_restores_their_ports_in_a_fresh_session() {
    let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-MIDI-Studio").unwrap();
    let path = folder.join("Stage profiles.json");
    let profiles = json!([
        {"alias":format!("Étage Keys {}", "A".repeat(200)), "port":"Keyboard USB 2","channel":11},
        {"alias":"Foot Control","port":"DIN Port: B","channel":null}
    ]);
    let picked = path.clone();
    let services = Services {
        pick_save: Some(Box::new(move |purpose, suggested| {
            assert_eq!(purpose, "setup.midi_studio_export");
            assert_eq!(suggested.extension().unwrap(), "json");
            Some(picked.clone())
        })),
        ..Default::default()
    };
    let mut source = SoundApp::new(Engine::default(), None, services);
    for profile in profiles.as_array().unwrap() {
        source.run("setup.midi_studio_save_profile", json!({"profile":profile})).unwrap();
    }
    invoke_menu(&mut source, "setup.midi_studio_export", "Setup > MIDI > Export MIDI Studio...");
    let mut source = run_file_dialog(source);
    let original = std::fs::read(&path).unwrap();
    let exported: Value = serde_json::from_slice(&original).unwrap();
    assert_eq!(exported, json!({"format":"soundcraft-midi-studio","version":1,"profiles":profiles}));
    assert!(source.state_mut().run("setup.midi_studio_export", json!({"path":path})).is_err());
    drop(source);

    let picked = path.clone();
    let services = Services {
        pick_open: Some(Box::new(move |purpose, extensions| {
            assert_eq!(purpose, "setup.midi_studio_import");
            assert_eq!(extensions, ["json"]);
            Some(picked.clone())
        })),
        ..Default::default()
    };
    let mut destination = SoundApp::new(Engine::default(), None, services);
    assert_eq!(destination.run("setup.midi_studio", json!({})).unwrap()["profiles"], json!([]));
    invoke_menu(&mut destination, "setup.midi_studio_import", "Setup > MIDI > Import MIDI Studio...");
    let mut harness = run_file_dialog(destination);
    let destination = harness.state_mut();
    assert_eq!(destination.run("setup.midi_studio", json!({})).unwrap()["profiles"], profiles);

    let invalid_config = folder.join("Future configuration.json");
    std::fs::write(&invalid_config, serde_json::to_vec(&json!({"format":"soundcraft-midi-studio","version":2,"profiles":[]})).unwrap()).unwrap();
    assert!(destination.run("setup.midi_studio_import", json!({"path":invalid_config})).is_err());
    assert_eq!(destination.run("setup.midi_studio", json!({})).unwrap()["profiles"], profiles);

    let project = folder.join("Restored.scraft");
    destination.run("session.save_as", json!({"path":project})).unwrap();
    destination.run("session.open", json!({"path":project})).unwrap();
    assert_eq!(destination.run("setup.midi_studio", json!({})).unwrap()["profiles"], profiles);
    assert_eq!(std::fs::read(&path).unwrap(), original);
    std::fs::remove_dir_all(folder).unwrap();
}
