use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};
use soundcraft_ui_egui::{Services, SoundApp};

#[test]
fn aaf_export_dialog_embeds_reusable_source_audio_and_leaves_no_sidecars() {
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Embedded-AAF").unwrap();
    let path = dir.join("Delivery.aaf");
    let mut engine = Engine::default();
    let session = engine.session_mut();
    // Original stereo marker pulses and a distinct mono source.
    let stereo = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Stereo"));
    let mono = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Mono"));
    let mut left = vec![0.125; 2048];
    let mut right = vec![-0.25; 2048];
    left[317] = 0.625;
    right[318] = -0.75;
    let stereo_source = soundcraft_engine::io::add_source(
        session,
        "Stereo source",
        craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![left, right] },
        None,
        FileFormat::Wav,
    );
    let mono_source = soundcraft_engine::io::add_source(
        session,
        "Mono source",
        craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.375; 1024]] },
        None,
        FileFormat::Wav,
    );
    for (track, source, name, offset, at, length) in [
        (stereo, stereo_source, "First", 317, 125, 450),
        (stereo, stereo_source, "Second", 817, 1000, 300),
        (mono, mono_source, "Voice", 131, 77, 400),
    ] {
        let id = session.new_clip_id();
        soundcraft_engine::edit::place_clip(session, track, Clip::audio(id, name, source, offset, at, length));
    }
    session.edit.selected_tracks = vec![stereo, mono];

    let destination = path.clone();
    let services = Services { pick_save: Some(Box::new(move |_, _| Some(destination.clone()))), ..Default::default() };
    let mut app = SoundApp::new(engine, None, services);
    assert!(app.dialogs.open_for_command(&app.engine, "file.export_aaf"));
    let mut h = Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1400.0, 900.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        app,
    );
    h.run();
    h.get_by_label("Embed audio in the AAF").click();
    h.run();
    h.get_by_label("Browse…").click();
    h.run();
    h.get_by_label("OK").click();
    h.run();
    assert!(path.is_file(), "{}", h.state().ui.status);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);

    let mut reimport = Engine::default();
    let preview = reimport.execute("file.preview_aaf", &json!({"path": path})).unwrap();
    assert_eq!(preview["embedded_sources"], 2);
    reimport.execute("file.import_aaf", &json!({"path": path, "plan": preview["plan"], "selected": [0, 1]})).unwrap();
    let session = reimport.session();
    let stereo = session.track_by_name("Stereo").unwrap();
    let [first, second] = stereo.clips() else { panic!("expected two stereo edits") };
    assert_eq!((first.start, first.length, first.source_offset()), (125, 450, 317));
    assert_eq!((second.start, second.length, second.source_offset()), (1000, 300, 817));
    assert_eq!(first.source(), second.source());
    let mono = &session.track_by_name("Mono").unwrap().clips()[0];
    assert_ne!(first.source(), mono.source());
    assert_eq!((mono.start, mono.length, mono.source_offset()), (77, 400, 131));
    let stereo_pcm = session.pool.get(first.source().unwrap()).unwrap();
    assert!((stereo_pcm.channel(0).unwrap()[317] - 0.625).abs() < 1.0e-6);
    assert!((stereo_pcm.channel(1).unwrap()[318] + 0.75).abs() < 1.0e-6);
    let mono_pcm = session.pool.get(mono.source().unwrap()).unwrap();
    assert!((mono_pcm.channel(0).unwrap()[131] - 0.375).abs() < 1.0e-6);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn aaf_export_aligns_adjacent_cuts_to_picture_frames_and_keeps_the_session_samples() {
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Frame-Aligned-AAF").unwrap();
    let path = dir.join("Aligned.aaf");
    let plain = dir.join("Sample exact.aaf");
    let mut engine = Engine::default();
    let session = engine.session_mut();
    session.frame_rate = soundcraft_time::FrameRate::Fps25;
    session.timecode_start = 3600 * 48_000;
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Dialogue"));
    let source = soundcraft_engine::io::add_source(
        session,
        "Original dialogue",
        craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 16_000]] },
        None,
        FileFormat::Wav,
    );
    for (name, offset, at, length) in [("First", 120, 1200, 2850), ("Second", 5010, 4050, 3160)] {
        let id = session.new_clip_id();
        soundcraft_engine::edit::place_clip(session, track, Clip::audio(id, name, source, offset, at, length));
    }
    session.edit.selected_tracks = vec![track];
    let destination = path.clone();
    let services = Services { pick_save: Some(Box::new(move |_, _| Some(destination.clone()))), ..Default::default() };
    let mut app = SoundApp::new(engine, None, services);
    app.run("file.export_aaf", json!({"path": plain, "media": "embedded"})).unwrap();
    assert!(app.dialogs.open_for_command(&app.engine, "file.export_aaf"));
    let mut h = Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1400.0, 900.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        app,
    );
    h.run();
    h.get_by_label("Embed audio in the AAF").click();
    h.run();
    h.get_by_label("Align edits to picture frames").click();
    h.run();
    h.get_by_label("Browse…").click();
    h.run();
    h.get_by_label("OK").click();
    h.run();
    assert!(path.is_file(), "{}", h.state().ui.status);

    let times = |engine: &Engine| {
        engine.session().track_by_name("Dialogue").unwrap().clips().iter().map(|c| (c.start, c.end(), c.source_offset())).collect::<Vec<_>>()
    };
    let original = [(1200, 4050, 120), (4050, 7210, 5010)];
    assert_eq!(times(&h.state().engine), original);
    for (file, expected) in [(path, [(1920, 3840, 120), (3840, 7680, 5010)]), (plain, original)] {
        let mut reopened = Engine::default();
        let preview = reopened.execute("file.preview_aaf", &json!({"path": file})).unwrap();
        reopened.execute("file.import_aaf", &json!({"path": file, "plan": preview["plan"], "selected": [0]})).unwrap();
        assert_eq!(times(&reopened), expected);
        assert_eq!(reopened.session().timecode_start, 3600 * 48_000);
    }
    std::fs::remove_dir_all(dir).unwrap();
}
