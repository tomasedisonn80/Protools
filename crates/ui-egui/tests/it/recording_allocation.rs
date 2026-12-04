use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_playback::record::Recorder;
use soundcraft_ui_egui::{Services, SoundApp};
use std::cell::RefCell;
use std::rc::Rc;

#[test]
fn an_unavailable_allocation_records_only_after_confirming_a_replacement() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Recording-Recovery").unwrap();
    let missing = root.join("Unavailable Captures");
    let healthy = root.join("Room Captures");
    for folder in [&missing, &healthy] {
        std::fs::create_dir(folder).unwrap();
    }
    let mut app = SoundApp::new(Engine::default(), None, Services::default());
    app.run("session.new", json!({"name": "Recovery", "location": root})).unwrap();
    let document = std::path::PathBuf::from(app.engine.path.as_ref().unwrap());
    let replacement = document.with_file_name("Audio Files");
    std::fs::create_dir_all(&replacement).unwrap();
    let mut tracks = Vec::new();
    for (name, input, allocation) in [("Vocal", "In 1", &missing), ("Room", "In 2", &healthy)] {
        let track = app.run("track.new", json!({"name": name, "format": "mono"})).unwrap()["tracks"][0].as_u64().unwrap();
        app.run("track.input", json!({"track": track, "input": input})).unwrap();
        app.run("mix.record_arm", json!({"track": track, "value": true})).unwrap();
        app.run("setup.disk_allocation", json!({"track": track, "path": allocation})).unwrap();
        tracks.push(track);
    }
    app.run("session.save", json!({})).unwrap();
    std::fs::remove_dir(&missing).unwrap();
    let (recorder, input) = Recorder::callback_fixture(48_000, 2);
    let input = Rc::new(RefCell::new(input));
    let heartbeat = Rc::clone(&input);
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1440.0, 900.0)).build_ui_state(
            move |ui, app: &mut SoundApp| {
                // Keep the simulated device alive across UI frames without recording extra samples.
                heartbeat.borrow_mut()(&[]);
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    // The new session's deferred transport reset releases the previous document's recorder.
    h.run_steps(2);
    h.state_mut().recorder = Some(recorder);

    h.state_mut().run("transport.record", json!({})).unwrap();
    h.run_steps(3);
    assert_eq!(h.state().dialogs.open_name(), Some("recover_recording"), "{}", h.state().ui.status);
    assert!(!h.state().engine.transport.recording);
    assert!(!missing.exists());
    assert_eq!(std::fs::read_dir(&healthy).unwrap().count(), 0);
    assert_eq!(std::fs::read_dir(&replacement).unwrap().count(), 0);
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    assert!(h.state().dialogs.open_name().is_none());
    assert!(!h.state().engine.transport.recording);

    h.state_mut().run("transport.record", json!({})).unwrap();
    h.run_steps(3);
    h.get_by_label("Record to This Folder").click();
    h.run_steps(2);
    assert!(h.state().engine.transport.recording, "{}", h.state().ui.status);
    let frames = 2400;
    input.borrow_mut()(&[0.5, -0.25].repeat(frames));
    h.state_mut().run("transport.stop", json!({})).unwrap();
    h.run_steps(3);
    assert!(!h.state().engine.transport.recording);
    assert!(!missing.exists());

    for (file, signal) in [(replacement.join("Vocal_01.wav"), 0.5), (healthy.join("Room_01.wav"), -0.25)] {
        let (_, audio) = craft_audio::decode(&std::fs::read(file).unwrap(), None).unwrap();
        assert_eq!(audio.num_channels(), 1);
        assert_eq!(audio.channels[0], vec![signal; frames]);
    }
    let app = h.state_mut();
    app.run("session.save", json!({})).unwrap();
    app.run("session.open", json!({"path": document})).unwrap();
    for (id, directory) in tracks.into_iter().zip([missing, healthy]) {
        let id = soundcraft_model::TrackId(id);
        let session = app.engine.session();
        let track = session.track(id).unwrap();
        let clip = &track.clips()[0];
        assert_eq!(clip.length, frames as i64);
        assert!(session.pool.get(clip.source().unwrap()).is_some());
        assert_eq!(soundcraft_engine::io::recording_folder(session, Some(id)), directory.to_str());
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn mixer_bus_recording_captures_the_submix_and_a_live_source_fader_ride() {
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Route, Session, TrackKind};
    use soundcraft_playback::Player;

    let sample_rate = soundcraft_time::SampleRate::new(48_000).unwrap();
    let mut session = Session::new("Route to a take", sample_rate);
    let bus = session.add_bus("Print bus", ChannelFormat::Stereo);
    let mut sources = Vec::new();
    for (name, left, right) in [("First", 0.2, -0.1), ("Second", 0.15, 0.3)] {
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some(name));
        let pcm = craft_audio::AudioBuffer { sample_rate: sample_rate.hz(), channels: vec![vec![left; 4096], vec![right; 4096]] };
        let media = soundcraft_engine::io::add_source(&mut session, name, pcm, None, FileFormat::Wav);
        let clip = session.new_clip_id();
        soundcraft_engine::edit::place_clip(&mut session, track, Clip::audio(clip, name, media, 0, 0, 4096));
        session.track_mut(track).unwrap().mixer.output = Route::Bus(bus);
        sources.push(track);
    }
    let target = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Print"));
    let mut app = SoundApp::new(Engine::new(session), None, Services::default());
    app.run("track.input", json!({"track": target, "input": "Print bus"})).unwrap();
    assert_eq!(app.engine.session().track(target).unwrap().mixer.input, Route::Bus(bus));
    app.run("window.mix", json!({"value": true})).unwrap();
    app.ui.show_transport = true;

    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-bus-take").unwrap();
    let doc = dir.join("Bus Record.scraft");
    soundcraft_engine::io::save_session(&mut app.engine, doc.to_str().unwrap()).unwrap();
    let (player, mut render) = Player::callback_fixture(app.engine.session_arc());
    let (hardware, _) = Recorder::callback_fixture(sample_rate.hz(), 2);
    player.set_input(std::sync::Arc::clone(&hardware.monitor));
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1440.0, 960.0)).build_ui_state(
            move |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(2);
    h.state_mut().player = Some(player);
    h.get_by_label("Record enable for Print").click();
    h.run_steps(2);
    h.get_by_label("transport.record").click();
    h.run_steps(3);
    assert!(h.state().engine.transport.recording, "{}", h.state().ui.status);
    assert!(h.state().recorder.is_none(), "a bus-only capture has no hardware input recorder");
    let mut block = [0.0; 1024];
    hardware.monitor.push(&[0.97, -0.88].repeat(512));
    render(&mut block);
    assert!((block[100] - 0.35).abs() < 1e-5 && (block[101] - 0.2).abs() < 1e-5, "monitor output {block:?}");

    let from = h.get_by_label("First level").rect().center();
    let to = from + egui::vec2(0.0, 30.0);
    h.input_mut().events.push(egui::Event::PointerMoved(from));
    h.step();
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: from,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.step();
    h.input_mut().events.push(egui::Event::PointerMoved(to));
    h.step();
    h.input_mut().events.push(egui::Event::PointerButton {
        pos: to,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(2);
    let db = h.state().engine.session().track(sources[0]).unwrap().mixer.volume_db;
    assert!(db < -1.0, "the mixer fader did not move: {db}");
    let gain = 10.0_f32.powf(db / 20.0);
    hardware.monitor.push(&[0.97, -0.88].repeat(512));
    render(&mut block);
    let left = 0.2 * gain + 0.15;
    let right = -0.1 * gain + 0.3;
    assert!((block[100] - left).abs() < 1e-5 && (block[101] - right).abs() < 1e-5);

    h.get_by_label("transport.stop").click();
    h.run_steps(4);
    assert!(!h.state().engine.transport.recording);
    let engine = &mut h.state_mut().engine;
    let clip = &engine.session().track(target).unwrap().clips()[0];
    assert_eq!((clip.start, clip.length), (0, 1024));
    let source = clip.source().unwrap();
    let wav = std::fs::read(soundcraft_engine::io::stored_path(&engine.session().source(source).unwrap().path, &doc).unwrap()).unwrap();
    let (_, audio) = craft_audio::decode(&wav, Some("wav")).unwrap();
    for (offset, expected) in [(32, [0.35, 0.2]), (768, [left, right])] {
        for (pcm, expected) in audio.channels.iter().zip(expected) {
            assert!((pcm[offset] - expected).abs() < 1e-5);
        }
    }
    soundcraft_engine::io::save_session(engine, doc.to_str().unwrap()).unwrap();
    let mut reopened = Engine::default();
    assert!(soundcraft_engine::io::open_session(&mut reopened, doc.to_str().unwrap()).unwrap().is_empty());
    assert_eq!(reopened.session().track(target).unwrap().mixer.input, Route::Bus(bus));
    assert_eq!(reopened.session().pool.get(source).unwrap().buffer.channels, audio.channels);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn stop_preserves_each_record_lock_independently_for_the_next_native_play() {
    use egui::accesskit::Role;
    use soundcraft_model::TrackId;
    use soundcraft_playback::{Player, midi::MidiInputs};
    use std::time::Duration;

    for (audio_tracks, transport) in [(false, false), (true, false), (false, true), (true, true)] {
        let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Record-Locks").unwrap();
        let mut app = SoundApp::new(Engine::default(), None, Services::default());
        app.advance_test_clock(Duration::ZERO);
        app.run("session.new", json!({"name": "Record Locks Fixture", "location": root})).unwrap();
        let track = TrackId(app.run("track.new", json!({"name": "Audio Fixture", "format": "mono"})).unwrap()["tracks"][0].as_u64().unwrap());
        app.run("track.input", json!({"track": track.0, "input": "In 1"})).unwrap();
        app.run("mix.record_arm", json!({"track": track.0, "value": true})).unwrap();
        let (recorder, input) = Recorder::callback_fixture(48_000, 2);
        let input = Rc::new(RefCell::new(input));
        let heartbeat = Rc::clone(&input);
        let mut h = Harness::builder()
            .with_context_setup(soundcraft_ui_egui::framework::install_headless)
            .with_size(egui::vec2(1440.0, 1000.0))
            .build_ui_state(
                move |ui, app: &mut SoundApp| {
                    heartbeat.borrow_mut()(&[]);
                    app.logic(ui.ctx());
                    app.ui(ui);
                },
                app,
            );
        h.run_steps(3);
        h.state_mut().run("setup.preferences", json!({"value": true})).unwrap();
        h.run_steps(3);
        h.get_by_label("Operation").click();
        h.run_steps(3);
        if !audio_tracks {
            h.get_by_role_and_label(Role::CheckBox, "Audio Track Record Lock").click_accesskit();
        }
        if transport {
            h.get_by_role_and_label(Role::CheckBox, "Transport Record Lock").click_accesskit();
        }
        h.run_steps(2);
        h.get_by_label("OK").click();
        h.run_steps(3);
        assert_eq!(h.state_mut().run("options.record_locks", json!({})).unwrap(), json!({"audio_tracks": audio_tracks, "transport": transport}));
        let (player, mut callback) = Player::callback_fixture(h.state().engine.session_arc());
        let inputs = MidiInputs::with_port_names(Vec::new(), Vec::new());
        player.set_midi(std::sync::Arc::clone(inputs.feed()));
        h.state_mut().player = Some(player);
        h.state_mut().midi_inputs = Some(inputs);
        h.state_mut().recorder = Some(recorder);
        h.state_mut().run("window.transport", json!({"value": true})).unwrap();

        h.state_mut().run("transport.record", json!({})).unwrap();
        h.run_steps(2);
        assert!(h.state().engine.transport.recording, "{}", h.state().ui.status);
        let generated = [0.5, -0.25].repeat(512);
        input.borrow_mut()(&generated);
        let mut output = vec![0.0; 1024];
        callback(&mut output);
        h.state_mut().run("transport.stop", json!({})).unwrap();
        h.run_steps(3);
        callback(&mut output);
        let state = h.state().engine.transport;
        assert!(!state.playing && !state.recording);
        assert_eq!(state.record_ready, transport);
        let audio = h.state().engine.session().track(track).unwrap();
        assert_eq!(audio.mixer.record_arm, audio_tracks);
        assert_eq!(audio.clips()[0].length, 512);
        assert_eq!(h.query_by_role_and_label(Role::Status, "Transport Ready to Record").is_some(), transport);

        h.state_mut().run("transport.play", json!({})).unwrap();
        h.run_steps(2);
        callback(&mut output);
        assert!(h.state().engine.transport.playing, "{}", h.state().ui.status);
        assert_eq!(h.state().engine.transport.recording, audio_tracks && transport);
        if h.state().engine.transport.recording {
            input.borrow_mut()(&generated);
        }
        h.state_mut().run("transport.stop", json!({})).unwrap();
        h.run_steps(2);
        drop(h);
        std::fs::remove_dir_all(root).unwrap();
    }
}
