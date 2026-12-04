#![cfg(not(windows))]

use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};
use soundcraft_ui_egui::{Services, SoundApp};

#[test]
fn open_session_can_recover_portable_names_and_report_colliding_sources() {
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Recover-Media-Names").unwrap();
    let original = dir.join("Legacy");
    let media = original.join("Audio Files");
    std::fs::create_dir_all(&media).unwrap();
    let legacy = original.join("Legacy.scraft");
    let mut maker = Engine::default();
    let session = maker.session_mut();
    session.name = "Legacy".into();
    let mut originals = Vec::new();
    for (filename, level) in [("Cue:Lead.wav", 0.25), ("Cue?Lead.wav", -0.5)] {
        let buffer = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![level; 640]] };
        let bytes = craft_audio::encode(&buffer, &craft_audio::EncodeOptions::new(craft_audio::EncodeFormat::Wav).with_dither(false)).unwrap();
        let stored = format!("Audio Files/{filename}");
        let original = media.join(filename);
        std::fs::write(&original, &bytes).unwrap();
        originals.push((original, bytes));
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(filename));
        let source = soundcraft_engine::io::add_source(session, filename, buffer, Some(&stored), FileFormat::Wav);
        let id = session.new_clip_id();
        soundcraft_engine::edit::place_clip(session, track, Clip::audio(id, filename, source, 10, 200, 400));
    }
    let original_session = session.to_json().unwrap();
    std::fs::write(&legacy, &original_session).unwrap();

    let recovery_parent = dir.join("Destination");
    std::fs::create_dir(&recovery_parent).unwrap();
    let copy = recovery_parent.join("Recovered Session");
    let picked_source = legacy.clone();
    let picked_parent = recovery_parent.clone();
    let services = Services {
        pick_open: Some(Box::new(move |purpose, _| {
            assert_eq!(purpose, "session.open");
            Some(picked_source.clone())
        })),
        pick_folder: Some(Box::new(move |_| Some(picked_parent.clone()))),
        ..Default::default()
    };
    let mut app = SoundApp::new(Engine::default(), None, services);
    assert!(app.dialogs.open_for_command(&app.engine, "session.open"));
    let mut h = Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1480.0, 960.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        app,
    );
    h.run();
    h.get_by_label("Open a safe-named media copy").click();
    h.run();
    h.get_by_label("Choose recovery parent…").click();
    h.run();
    h.get_by_label("Browse…").click();
    h.run();
    h.get_by_label("OK").click();
    h.run();
    h.get_by_label("Recovered Media Names");
    h.get_by_label("Audio Files/Cue:Lead.wav");
    h.get_by_label("Audio Files/Cue?Lead.wav");
    h.get_by_label("Audio Files/Cue_Lead.wav");
    h.get_by_label("Audio Files/Cue_Lead_01.wav");
    h.get_by_label("Renamed");

    let document = copy.join("Legacy.scraft");
    assert_eq!(h.state().engine.path.as_deref(), document.to_str());
    let mut reopened = Engine::default();
    let report = reopened.execute("session.open", &json!({"path": document})).unwrap();
    assert_eq!(report["missing"], json!([]));
    let s = reopened.session();
    for (track, (original_path, bytes)) in s.tracks.iter().zip(&originals) {
        let [clip] = track.clips() else { panic!("expected one recovered edit") };
        assert_eq!((clip.start, clip.length, clip.source_offset()), (200, 400, 10));
        let source = s.source(clip.source().unwrap()).unwrap();
        assert_eq!(std::fs::read(copy.join(&source.path)).unwrap(), *bytes);
        assert_eq!(std::fs::read(original_path).unwrap(), *bytes);
    }
    assert_eq!(std::fs::read_to_string(legacy).unwrap(), original_session);
    assert_eq!(std::fs::read_dir(&original).unwrap().count(), 2);
    assert_eq!(std::fs::read_dir(media).unwrap().count(), 2);
    assert_eq!(std::fs::read_dir(recovery_parent).unwrap().count(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}
