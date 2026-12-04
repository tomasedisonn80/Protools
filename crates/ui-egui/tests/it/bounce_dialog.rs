//! Bounce Mix starts in the session's folder and has a Browse button for the file (#186).
use craft_audio::EncodeFormat;
use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use soundcraft_ui_egui::{Services, SoundApp, dialogs::Dialog};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

#[test]
fn bounce_starts_in_the_session_folder_and_browse_picks_the_file_and_format() {
    let asked = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&asked);
    let pick_save: Box<dyn Fn(&str, &Path) -> Option<PathBuf>> = Box::new(move |purpose, default| {
        log.borrow_mut().push((purpose.to_string(), default.to_path_buf()));
        Some("/Mixes/Final Mix.FLAC".into())
    });
    let mut engine = soundcraft_engine::demo::demo_engine();
    engine.path = Some("/Songs/Midnight Groove/Midnight Groove.scraft".into());
    let mut app = SoundApp::new(engine, None, Services { pick_save: Some(pick_save), ..Default::default() });
    assert!(app.dialogs.open_for_command(&app.engine, "file.bounce_mix"));
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(3);
    h.get_by_label("Browse…").click();
    h.run_steps(3);
    let default = PathBuf::from("/Songs/Midnight Groove/Midnight Groove Bounce.wav");
    assert_eq!(*asked.borrow(), vec![("file.bounce_mix".to_string(), default)]);
    match &h.state().dialogs.open {
        Some(Dialog::Bounce { path, format, .. }) => assert_eq!((path.as_str(), *format), ("/Mixes/Final Mix.FLAC", EncodeFormat::Flac)),
        other => panic!("{other:?}"),
    }
}

#[test]
fn bounce_of_a_session_with_a_relative_path_starts_in_the_default_folder() {
    let mut engine = soundcraft_engine::demo::demo_engine();
    engine.path = Some("Midnight Groove.scraft".into());
    let name = engine.session().name.clone();
    let mut app = SoundApp::new(engine, None, Services::default());
    assert!(app.dialogs.open_for_command(&app.engine, "file.bounce_mix"));
    let mut fresh = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    assert!(fresh.dialogs.open_for_command(&fresh.engine, "file.bounce_mix"));
    match (&app.dialogs.open, &fresh.dialogs.open) {
        (Some(Dialog::Bounce { path, .. }), Some(Dialog::Bounce { path: unsaved, .. })) => {
            assert_ne!(path.as_str(), format!("/{name} Bounce.wav"));
            assert_eq!(path, unsaved, "the same folder as a session never saved");
        }
        other => panic!("{other:?}"),
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_configured_bounce_folder_can_use_a_session_saved_in_the_current_directory() {
    let mut engine = soundcraft_engine::demo::demo_engine();
    engine.path = Some("Midnight Groove.scraft".into());
    let mut app = SoundApp::new(engine, None, Services::default());
    app.run("session.bounce_folder", serde_json::json!({"folder": "Mixes/Exports"})).unwrap();
    assert!(app.dialogs.open_for_command(&app.engine, "file.bounce_mix"));
    let Some(Dialog::Bounce { path, .. }) = &app.dialogs.open else { panic!("expected Bounce Mix dialog") };
    let project = std::path::absolute(".").unwrap();
    assert_eq!(Path::new(path), project.join("Mixes/Exports/Midnight Groove Bounce.wav").as_path());
}

/// A picked name that already says the format is written as picked: `Mix.aifc` is not turned
/// into `Mix.aif`, a file the save dialog never asked about.
#[test]
fn bounce_keeps_an_extension_that_names_the_format() {
    use soundcraft_ui_egui::dialogs::bounce_path;
    for (path, format, written) in [
        ("/Mixes/Mix.aifc", EncodeFormat::Aiff, "/Mixes/Mix.aifc"),
        ("/Mixes/Mix.AIFF", EncodeFormat::Aiff, "/Mixes/Mix.AIFF"),
        ("/Mixes/Mix.bwf", EncodeFormat::Wav, "/Mixes/Mix.bwf"),
        ("/Mixes/Mix.aifc", EncodeFormat::Flac, "/Mixes/Mix.flac"),
        ("/Mixes/Mix.wav", EncodeFormat::Aiff, "/Mixes/Mix.aif"),
        ("/Mixes/Mix", EncodeFormat::Wav, "/Mixes/Mix.wav"),
    ] {
        assert_eq!(bounce_path(path, format), PathBuf::from(written), "{path} as {format:?}");
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn track_menu_bounce_browses_and_exports_without_committing_a_track() {
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};
    use soundcraft_time::SampleRate;

    let mut session = Session::new("Track bounce menu", SampleRate::new(8_000).unwrap());
    let kick = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Kick"));
    let audio = craft_audio::AudioBuffer { sample_rate: 8_000, channels: vec![vec![0.2; 1_024]] };
    let source = soundcraft_engine::io::add_source(&mut session, "Generated menu signal", audio, None, FileFormat::Wav);
    let clip = session.new_clip_id();
    soundcraft_engine::edit::place_clip(&mut session, kick, Clip::audio(clip, "Original signal", source, 0, 0, 1_024));
    let mut engine = soundcraft_engine::Engine::new(session);
    engine.execute("edit.select", &serde_json::json!({"track": kick, "start": 0, "end": 1_024})).unwrap();
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "track-menu-bounce").unwrap();
    let output = dir.join("Kick.wav");
    let path = output.clone();
    let pick_save = Some(Box::new(move |purpose: &str, default: &Path| {
        assert_eq!(purpose, "track.bounce");
        assert_eq!(default.file_name().unwrap(), "Kick Bounce.wav");
        Some(path.clone())
    }) as Box<dyn Fn(&str, &Path) -> Option<PathBuf>>);
    let mut app = SoundApp::new(engine, None, Services { pick_save, ..Default::default() });
    soundcraft_ui_egui::menus::invoke_menu(&mut app, "track.bounce", "Track > Bounce...");
    assert!(matches!(&app.dialogs.open, Some(Dialog::TrackBounce { track, .. }) if *track == kick));
    let mut harness =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(3);
    harness.get_by_label("Browse…").click();
    harness.run_steps(3);
    harness.get_by_label("Include Volume, Pan and Mute").click();
    harness.run_steps(3);
    assert!(matches!(harness.state().dialogs.open, Some(Dialog::TrackBounce { include_mix_controls: true, .. })));
    let before = harness.state().engine.session_arc();
    harness.get_by_label("Bounce").click();
    harness.run_steps(12);
    let (_, audio) = craft_audio::decode(&std::fs::read(&output).unwrap(), Some("wav")).unwrap();
    assert_eq!(audio.frames(), 1_024);
    assert!(audio.channels.iter().flatten().any(|sample| sample.abs() > 0.01));
    assert!(std::sync::Arc::ptr_eq(&harness.state().engine.session_arc(), &before));
    std::fs::remove_dir_all(dir).unwrap();
}
