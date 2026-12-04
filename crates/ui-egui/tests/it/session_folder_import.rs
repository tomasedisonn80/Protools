use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::{ChannelFormat, Route, TrackKind};
use soundcraft_ui_egui::{Services, SoundApp};

#[test]
fn session_import_remaps_nested_folders_without_reusing_an_existing_summing_bus() {
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Import-Folders").unwrap();
    let path = dir.join("Donor.scraft");
    let mut donor = Engine::default();
    let session = donor.session_mut();
    let outer_sum = session.add_bus("Shared Name", ChannelFormat::Stereo);
    let inner_sum = session.add_bus("Dialog Sum", ChannelFormat::Stereo);
    let outside_bus = session.add_bus("Monitor", ChannelFormat::Stereo);
    let outer = session.add_track(TrackKind::Folder, ChannelFormat::Stereo, Some("Scene"));
    let inner = session.add_track(TrackKind::Folder, ChannelFormat::Stereo, Some("Dialog"));
    let ordinary = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Boom"));
    let outside = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Producer"));
    for (id, parent, input, output) in [
        (outer, None, Route::Bus(outer_sum), Route::Main),
        (inner, Some(outer), Route::Bus(inner_sum), Route::Bus(outer_sum)),
        (ordinary, Some(inner), Route::None, Route::Bus(inner_sum)),
        (outside, Some(inner), Route::None, Route::Bus(outside_bus)),
    ] {
        let track = session.track_mut(id).unwrap();
        track.folder = parent;
        track.mixer.input = input;
        track.mixer.output = output;
    }
    donor.execute("session.save_as", &json!({"path": path})).unwrap();

    let mut flat = Engine::default();
    flat.execute("file.import_session_data", &json!({"path": path, "tracks": ["Boom", "Dialog"]})).unwrap();
    assert!(flat.session().track_by_name("Boom").unwrap().folder.is_none());

    let mut destination = Engine::default();
    let s = destination.session_mut();
    let existing = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Bedding"));
    let unrelated = s.add_bus("Shared Name", ChannelFormat::Stereo);
    let monitor = s.add_bus("Monitor", ChannelFormat::Stereo);
    s.track_mut(existing).unwrap().mixer.output = Route::Bus(unrelated);

    let mut app = SoundApp::new(destination, None, Services::default());
    assert!(app.dialogs.open_for_command(&app.engine, "file.import_session_data"));
    if let Some(soundcraft_ui_egui::dialogs::Dialog::ImportSessionData { path: selected, .. }) = &mut app.dialogs.open {
        *selected = path.to_string_lossy().into_owned();
    }
    let mut h = Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1400.0, 900.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        app,
    );
    h.run();
    h.get_by_label("Preserve track folders").click();
    h.run();
    h.get_by_label("OK").click();
    h.run();

    let reopened = dir.join("Destination.scraft");
    h.state_mut().run("session.save_as", json!({"path": reopened})).unwrap();
    let document: serde_json::Value = serde_json::from_slice(&std::fs::read(&reopened).unwrap()).unwrap();
    let stored = |name| document["tracks"].as_array().unwrap().iter().find(|t| t["name"] == name).unwrap();
    assert_eq!(stored("Dialog")["folder"], stored("Scene")["id"]);
    assert_eq!(stored("Boom")["folder"], stored("Dialog")["id"]);
    assert_ne!(stored("Dialog")["id"], json!(inner));

    let mut reopened_session = Engine::default();
    reopened_session.execute("session.open", &json!({"path": reopened})).unwrap();
    let s = reopened_session.session();
    let scene = s.track_by_name("Scene").unwrap();
    let dialog = s.track_by_name("Dialog").unwrap();
    let boom = s.track_by_name("Boom").unwrap();
    let producer = s.track_by_name("Producer").unwrap();
    assert_ne!(scene.mixer.input, Route::Bus(unrelated));
    assert_eq!(dialog.mixer.output, scene.mixer.input);
    assert_eq!(boom.mixer.output, dialog.mixer.input);
    assert_eq!(producer.mixer.output, Route::Bus(monitor));
    assert_eq!(s.track(existing).unwrap().mixer.output, Route::Bus(unrelated));
    std::fs::remove_dir_all(dir).unwrap();
}
