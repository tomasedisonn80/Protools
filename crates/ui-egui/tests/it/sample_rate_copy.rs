use craft_audio::AudioBuffer;
use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::{AutoParam, ChannelFormat, Clip, FileFormat, MarkerKind, TrackKind};
use soundcraft_ui_egui::{Services, SoundApp};

#[test]
fn save_session_copy_dialog_resamples_audio_and_reopens_at_the_selected_rate() {
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Rate-Copy").unwrap();
    let original = dir.join("Original/Original.scraft");
    let copy = dir.join("Portable/Portable.scraft");
    let mut app = SoundApp::new(Engine::default(), None, Services::default());
    let s = app.engine.session_mut();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Generated audio"));
    let data = (0..9600).map(|i| (i as f32 * std::f32::consts::TAU * 440.0 / 48000.0).sin() * 0.5).collect();
    let source =
        soundcraft_engine::io::add_source(s, "Synthetic reference", AudioBuffer { sample_rate: 48_000, channels: vec![data] }, None, FileFormat::Wav);
    let first = Clip::audio(s.new_clip_id(), "First", source, 480, 1200, 2400);
    let second = Clip::audio(s.new_clip_id(), "Second", source, 2880, 3600, 3600);
    soundcraft_engine::edit::place_clip(s, track, first);
    soundcraft_engine::edit::place_clip(s, track, second);
    s.add_marker("Edit reference", MarkerKind::Marker, 3600, 3600);
    let lane = s.track_mut(track).unwrap().lane_mut(&AutoParam::Volume);
    lane.set_point(1200, -9.0);
    lane.set_point(3600, -3.0);
    app.run("session.save_as", json!({"path": original})).unwrap();
    let snapshot = app.engine.session_arc();
    let source_path = original.parent().unwrap().join(&snapshot.source(source).unwrap().path);
    let original_doc_bytes = std::fs::read(&original).unwrap();
    let original_source_bytes = std::fs::read(&source_path).unwrap();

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
    h.get_by_label("Sample Rate").click();
    h.run_steps(3);
    h.get_by_label("96000 Hz").click_accesskit();
    h.run_steps(3);
    assert!(
        matches!(h.state().dialogs.open, Some(soundcraft_ui_egui::dialogs::Dialog::SaveSessionCopy { sample_rate: Some(96_000), .. })),
        "{:?}",
        h.state().dialogs.open
    );
    if h.query_by_label("88200 Hz").is_some() {
        h.get_by_label("Sample Rate").click();
        h.run_steps(3);
    }
    h.get_by_label("OK").click();
    h.run_steps(3);
    assert!(copy.is_file(), "{:?} {}", h.state().dialogs.open, h.state().ui.status);
    assert!(std::sync::Arc::ptr_eq(&snapshot, &h.state().engine.session_arc()));
    assert_eq!(std::fs::read(&original).unwrap(), original_doc_bytes);
    assert_eq!(std::fs::read(&source_path).unwrap(), original_source_bytes);

    let mut reopened = Engine::default();
    assert!(soundcraft_engine::io::open_session(&mut reopened, &copy).unwrap().is_empty());
    let s = reopened.session();
    assert_eq!((snapshot.sample_rate.hz(), s.sample_rate.hz()), (48_000, 96_000));
    let track = s.track(track).unwrap();
    let [first, second] = track.clips() else { panic!("expected two copied clips") };
    assert_eq!((first.start, first.end(), first.source_offset()), (2400, 7200, 960));
    assert_eq!((second.start, second.end(), second.source_offset()), (7200, 14400, 5760));
    assert_eq!(first.source(), second.source());
    assert_eq!(s.markers[0].start, 7200);
    let lane = track.lane(&AutoParam::Volume).unwrap();
    assert_eq!(lane.value_at(4800, 0.0), -6.0);
    let written = s.source(source).unwrap();
    let file = std::fs::read(copy.parent().unwrap().join(&written.path)).unwrap();
    let (info, audio) = craft_audio::decode(&file, Some("wav")).unwrap();
    assert_eq!((info.sample_rate, info.frames, audio.frames()), (96_000, 19200, 19200));
    assert!(audio.peak() > 0.45);
    std::fs::remove_dir_all(dir).unwrap();
}
