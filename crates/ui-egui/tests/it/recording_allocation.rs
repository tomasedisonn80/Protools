use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_playback::record::Recorder;
use soundcraft_ui_egui::{Services, SoundApp};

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
    let (recorder, mut input) = Recorder::callback_fixture(48_000, 2);
    app.recorder = Some(recorder);
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1440.0, 900.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );

    h.state_mut().run("transport.record", json!({})).unwrap();
    h.run_steps(3);
    assert_eq!(h.state().dialogs.open_name(), Some("recover_recording"));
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
    input(&[0.5, -0.25].repeat(frames));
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
