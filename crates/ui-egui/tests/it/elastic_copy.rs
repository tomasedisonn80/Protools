use craft_audio::AudioBuffer;
use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};
use soundcraft_ui_egui::{Services, SoundApp};

#[test]
fn portable_copy_regenerates_omitted_elastic_audio_from_its_saved_warp() {
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Portable-Warp").unwrap();
    let original = dir.join("Original/Original.scraft");
    let copy = dir.join("Portable/Portable.scraft");
    let mut app = SoundApp::new(Engine::default(), None, Services::default());
    let s = app.engine.session_mut();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Generated warp"));
    let mut samples = vec![0.0; 4000];
    samples[600] = 0.4;
    samples[2900] = 0.5;
    samples[3560] = 0.8;
    let source =
        soundcraft_engine::io::add_source(s, "Synthetic pulse", AudioBuffer { sample_rate: 48_000, channels: vec![samples] }, None, FileFormat::Wav);
    let id = s.new_clip_id();
    let clip = Clip::audio(id, "Synthetic pulse", source, 0, 4000, 4000);
    soundcraft_engine::edit::place_clip(s, track, clip);
    app.run("clip.warp_anchors", json!({"clip": id, "anchors": [600, 2900]})).unwrap();
    app.run("clip.warp_exterior", json!({"clip": id, "source": 3500, "target": 7800})).unwrap();
    app.run("session.save_as", json!({"path": original})).unwrap();
    let before = app.engine.session_arc();
    let cache = before.find_clip(id).unwrap().1.source().unwrap();
    assert_ne!(cache, source);
    let expected = before.pool.get(cache).unwrap().buffer.clone();
    let original_document = std::fs::read(&original).unwrap();
    let original_cache = original.parent().unwrap().join(&before.source(cache).unwrap().path);
    let original_cache_bytes = std::fs::read(&original_cache).unwrap();

    let incompatible = dir.join("Incompatible/Incompatible.scraft");
    let error = app.run("session.save_copy", json!({"path":incompatible,"sample_rate":96_000,"omit_elastic_renders":true})).unwrap_err();
    assert!(error.contains("original audio format and sample rate"), "{error}");
    assert!(!incompatible.parent().unwrap().exists());

    assert!(app.dialogs.open_for_command(&app.engine, "session.save_copy"));
    let Some(soundcraft_ui_egui::dialogs::Dialog::SaveSessionCopy { path, .. }) = &mut app.dialogs.open else { panic!("expected Copy Session") };
    *path = copy.to_string_lossy().into_owned();
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(3);
    h.get_by_label("Omit regenerable Elastic audio").click();
    h.run_steps(3);
    h.get_by_label("OK").click();
    h.run_steps(3);

    assert!(copy.is_file(), "{}", h.state().ui.status);
    assert!(std::sync::Arc::ptr_eq(&before, &h.state().engine.session_arc()));
    assert_eq!(std::fs::read(&original).unwrap(), original_document);
    assert_eq!(std::fs::read(&original_cache).unwrap(), original_cache_bytes);
    assert_eq!(std::fs::read_dir(copy.parent().unwrap().join("Audio Files")).unwrap().count(), 1);

    let mut reopened = Engine::default();
    let missing = soundcraft_engine::io::open_session(&mut reopened, &copy).unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    assert_eq!(reopened.session().find_clip(id).unwrap().1.source(), Some(cache));
    assert_eq!(reopened.session().pool.get(cache).unwrap().buffer.channels, expected.channels);
    assert!(reopened.session().pool.contains(source));
    let warp = reopened.execute("clip.warp_map", &json!({"clip": id})).unwrap();
    assert_eq!(warp["anchors"].as_array().unwrap().len(), 2);
    assert!(warp["exterior_rendered"] == true);
    std::fs::remove_dir_all(dir).unwrap();
}
