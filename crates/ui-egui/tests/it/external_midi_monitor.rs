use egui::{Event, accesskit::Role, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_playback::{Player, midi::MidiInputs};
use soundcraft_ui_egui::{Services, SoundApp, menus::invoke_menu};

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn fixed_external_midi_monitor_forwards_once_without_armed_tracks_and_stops_when_disabled() {
    let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-External-MIDI-Monitor").unwrap();
    let project = folder.join("Live monitor.scraft");
    let mut app = SoundApp::new(Engine::default(), None, Services::default());
    invoke_menu(&mut app, "setup.midi_external_monitor", "Setup > MIDI > External MIDI Monitor...");
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    h.get_by_role_and_label(Role::TextInput, "MIDI Output Port").focus();
    h.run_steps(2);
    h.event(Event::Text("Stage: MIDI return".into()));
    h.run_steps(2);
    h.get_by_role_and_label(Role::SpinButton, "MIDI Output Channel").set_value_accesskit(5.0);
    h.run_steps(2);
    h.get_by_role_and_label(Role::CheckBox, "Enable External MIDI Monitor").click();
    h.run_steps(2);
    h.get_by_label("Apply").click();
    h.run_steps(3);

    let app = h.state_mut();
    app.run("session.save_as", json!({"path":project})).unwrap();
    app.run("session.open", json!({"path":project})).unwrap();
    let monitor = app.run("setup.midi_external_monitor", json!({})).unwrap()["monitor"].clone();
    assert_eq!(monitor, json!({"enabled":true,"destination":"Stage: MIDI return","channel":5}));
    assert!(app.engine.session().tracks.is_empty());
    assert!(!app.engine.transport.playing && !app.engine.transport.recording);

    let inputs = MidiInputs::with_port_names(Vec::new(), vec!["Fixture Keys".into()]);
    let feed = std::sync::Arc::clone(inputs.feed());
    let port = feed.ports().assign("Fixture Keys");
    let (player, mut callback) = Player::callback_fixture(app.engine.session_arc());
    let mut receive = player.external_midi_monitor_fixture("Stage: MIDI return");
    player.set_midi(std::sync::Arc::clone(&feed));
    player.update_session(app.engine.session_arc());
    app.player = Some(player);
    app.midi_inputs = Some(inputs);
    let mut block = [0.0; 1024];
    callback(&mut block);
    feed.receive(port, &[0x91, 61, 102]);
    feed.receive(port, &[0x81, 61, 33]);
    callback(&mut block);
    assert_eq!(receive(), [vec![0x94, 61, 102], vec![0x84, 61, 33]]);
    callback(&mut block);
    assert!(receive().is_empty());

    invoke_menu(h.state_mut(), "setup.midi_external_monitor", "Setup > MIDI > External MIDI Monitor...");
    h.run_steps(4);
    h.get_by_role_and_label(Role::CheckBox, "Enable External MIDI Monitor").click();
    h.run_steps(2);
    h.get_by_label("Apply").click();
    h.run_steps(3);
    callback(&mut block);
    feed.receive(port, &[0x91, 63, 99]);
    feed.receive(port, &[0x81, 63, 0]);
    callback(&mut block);
    assert!(receive().is_empty());
    let monitor = h.state_mut().run("setup.midi_external_monitor", json!({})).unwrap()["monitor"].clone();
    assert_eq!(monitor, json!({"enabled":false,"destination":"Stage: MIDI return","channel":5}));
    std::fs::remove_dir_all(folder).unwrap();
}
