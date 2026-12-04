use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_model::{MidiInput, TrackId};
use soundcraft_playback::{Player, midi::MidiInputs};
use soundcraft_ui_egui::{MainWindow, Services, SoundApp, menus::invoke_menu};

fn type_field(h: &mut Harness<'_, SoundApp>, label: &str, value: &str) {
    h.get_by_role_and_label(Role::TextInput, label).focus();
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.event(Event::Text(value.into()));
    h.run_steps(2);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_reopened_midi_studio_alias_routes_only_its_port_and_channel() {
    let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-MIDI-Profile").unwrap();
    let project = folder.join("Studio.scraft");
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    let route = app.run("track.new", json!({"name":"Studio target", "kind":"midi"})).unwrap();
    let track = TrackId(route["tracks"][0].as_u64().unwrap());
    let inputs = MidiInputs::with_port_names(Vec::new(), vec!["Fixture USB".into(), "Other port".into()]);
    let feed = std::sync::Arc::clone(inputs.feed());
    app.midi_inputs = Some(inputs);
    invoke_menu(&mut app, "setup.midi_studio", "Setup > MIDI > MIDI Studio...");
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    type_field(&mut h, "MIDI Profile Name", "Lead Keys");
    type_field(&mut h, "Bound MIDI Input Port", "Fixture USB");
    h.get_by_role_and_label(Role::ComboBox, "Profile Channel").click();
    h.run_steps(3);
    h.get_by_label("2").click();
    h.run_steps(3);
    h.get_by_label("Save MIDI Profile").click();
    h.run_steps(3);
    h.get_by_label("Close").click();
    h.run_steps(3);

    let app = h.state_mut();
    assert_eq!(app.run("setup.midi_studio", json!({})).unwrap()["profiles"], json!([{"alias":"Lead Keys","port":"Fixture USB","channel":2}]));
    app.run("session.save_as", json!({"path":project})).unwrap();
    app.run("session.open", json!({"path":project})).unwrap();
    app.ui.window = MainWindow::Mix;
    h.run_steps(4);
    h.get_by_label("Input for Studio target").click();
    h.run_steps(3);
    h.get_by_label("Lead Keys").click();
    h.run_steps(3);
    let app = h.state_mut();
    let input = &app.engine.session().track(track).unwrap().mixer.input;
    assert_eq!(MidiInput::of(input), MidiInput { device: Some("Fixture USB"), channel: Some(1) });

    app.ui.window = MainWindow::Edit;
    let clip = app.run("midi.new_clip", json!({"track": track, "start": 0, "end": 48_000})).unwrap()["clip"].clone();
    app.run("edit.select", json!({"clips": [clip], "start": 0})).unwrap();
    invoke_menu(app, "event.step_input", "Event > MIDI Operations > Step Input...");
    let (player, mut callback) = Player::callback_fixture(app.engine.session_arc());
    player.set_midi(std::sync::Arc::clone(&feed));
    app.player = Some(player);
    h.run_steps(4);
    h.get_by_role_and_label(Role::CheckBox, "Step Input from MIDI").click();
    h.run_steps(3);
    let keys = feed.ports().assign("Fixture USB");
    let other = feed.ports().assign("Other port");
    for (port, on, off, pitch) in [(other, 0x91, 0x81, 64), (keys, 0x90, 0x80, 65), (keys, 0x91, 0x81, 60)] {
        feed.receive(port, &[on, pitch, 100]);
        feed.receive(port, &[off, pitch, 0]);
    }
    callback(&mut vec![0.0; 1024]);
    h.run_steps(3);
    let report = h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let notes = report["notes"].as_array().unwrap();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0]["pitch"], 60);
    std::fs::remove_dir_all(folder).unwrap();
}
