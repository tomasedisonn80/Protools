use egui::{Event, accesskit::Role, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_midi::{CtrlEvent, CtrlKind, Note, Sequence};
use soundcraft_model::{Clip, TrackId};
use soundcraft_playback::Player;
use soundcraft_ui_egui::{Services, SoundApp, menus::invoke_menu};

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn midi_notes_travel_only_to_the_selected_program_receiver_and_channel() {
    let mut app = SoundApp::new(Engine::default(), None, Services::default());
    let track = TrackId(app.run("track.new", json!({"name":"External keys", "kind":"midi"})).unwrap()["tracks"][0].as_u64().unwrap());
    let session = app.engine.session_mut();
    let mut sequence = Sequence::default();
    sequence.notes.push(Note { start: 0, length: 480, pitch: 60, channel: 0, velocity: 100, release_velocity: 64, muted: false });
    let clip = Clip::midi(session.new_clip_id(), "Played phrase", 0, 0, sequence);
    soundcraft_engine::edit::place_clip(session, track, clip);
    app.run("track.midi_program_output", json!({"track":track, "output":{"destination":"Fixture: keys", "channel":3, "bank":[0,0], "program":0}}))
        .unwrap();

    let (player, mut callback) = Player::callback_fixture(app.engine.session_arc());
    let mut receiver = player.program_receiver_fixture("Fixture: keys");
    let mut other_receiver = player.program_receiver_fixture("Other receiver");
    player.update_session(app.engine.session_arc());
    player.play(0, None, None);

    let mut block = [0.0; 1024];
    let mut messages = Vec::new();
    for _ in 0..40 {
        callback(&mut block);
        messages.extend(receiver());
    }
    let notes: Vec<_> = messages.into_iter().filter(|message| matches!(message[0] & 0xF0, 0x80 | 0x90)).collect();
    assert_eq!(notes, [vec![0x92, 60, 100], vec![0x82, 60, 0]], "the note and release use the chosen channel");
    assert!(other_receiver().is_empty(), "an unrelated receiver gets no track events");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn saved_track_program_sends_bank_bytes_before_default_and_later_clip_program() {
    let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-MIDI-Program-Output").unwrap();
    let project = folder.join("Patch order.scraft");
    let mut app = SoundApp::new(Engine::default(), None, Services::default());
    let track = TrackId(app.run("track.new", json!({"name":"Patch cue", "kind":"midi"})).unwrap()["tracks"][0].as_u64().unwrap());
    let session = app.engine.session_mut();
    let mut sequence = Sequence::default();
    sequence.ctrls.push(CtrlEvent { tick: 96, kind: CtrlKind::Program, value: 83, channel: 0 });
    let clip = Clip::midi(session.new_clip_id(), "Later program", 0, 24_000, sequence);
    soundcraft_engine::edit::place_clip(session, track, clip);
    app.run("edit.select", json!({"tracks":[track], "start":0})).unwrap();
    invoke_menu(&mut app, "track.midi_program_output", "Track > MIDI Program Output...");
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
    h.event(Event::Text("Fixture: rack synth".into()));
    h.run_steps(2);
    for (name, value) in [("MIDI Output Channel", 4.0), ("Bank Select MSB", 10.0), ("Bank Select LSB", 19.0), ("Default MIDI Program", 27.0)] {
        h.get_by_role_and_label(Role::SpinButton, name).set_value_accesskit(value);
        h.run_steps(2);
    }
    h.get_by_label("Apply").click();
    h.run_steps(3);

    let app = h.state_mut();
    app.run("session.save_as", json!({"path":project})).unwrap();
    app.run("session.open", json!({"path":project})).unwrap();
    let output = app.run("track.midi_program_output", json!({"track":track})).unwrap()["output"].clone();
    assert_eq!(output, json!({"destination":"Fixture: rack synth","channel":4,"bank":[10,19],"program":27}));
    let (player, mut callback) = Player::callback_fixture(app.engine.session_arc());
    let mut receiver = player.program_receiver_fixture("Fixture: rack synth");
    let mut other_receiver = player.program_receiver_fixture("Other receiver");
    player.update_session(app.engine.session_arc());
    app.player = Some(player);

    app.run("transport.play", json!({"from":0})).unwrap();
    h.run_steps(3);
    let mut block = [0.0; 1024];
    callback(&mut block);
    assert_eq!(receiver(), [vec![0xB3, 64, 0], vec![0xB3, 123, 0], vec![0xB3, 0, 10], vec![0xB3, 32, 19], vec![0xC3, 27]]);
    assert!(other_receiver().is_empty());
    let session = h.state().engine.session();
    let at = session.tempo.tick_to_samples(96, session.sample_rate);
    let mut messages = Vec::new();
    for _ in 0..50 {
        if h.state().player.as_ref().unwrap().position() > at {
            break;
        }
        callback(&mut block);
        messages.extend(receiver());
    }
    assert!(h.state().player.as_ref().unwrap().position() > at);
    assert_eq!(messages, [vec![0xC3, 83]]);
    assert!(other_receiver().is_empty());
    h.state_mut().run("transport.stop", json!({})).unwrap();
    h.run_steps(3);
    callback(&mut block);
    assert_eq!(receiver(), [vec![0xB3, 64, 0], vec![0xB3, 123, 0]], "stopping releases sustain and every sounding note");
    std::fs::remove_dir_all(folder).unwrap();
}
