//! Original transfer-only PCM files exercise a partial import across real session saves.
#![cfg(not(target_arch = "wasm32"))]

use craft_audio::{AudioBuffer, BitDepth, EncodeFormat, EncodeOptions};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::{
    Engine,
    file_access::{AutomationRoots, confine},
};
use soundcraft_ui_egui::{Services, SoundApp, import};
use std::path::Path;
use std::time::{Duration, Instant};

fn app() -> SoundApp {
    SoundApp::new(Engine::default(), None, Services::default())
}

fn advance(app: &mut SoundApp, completed: usize) {
    let ctx = egui::Context::default();
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.engine.session().sources.len() < completed && Instant::now() < deadline {
        import::step(app, &ctx);
        if app.engine.session().sources.len() < completed {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    assert_eq!(app.engine.session().sources.len(), completed, "{}", app.ui.status);
}

fn pending_paths(project: &Path) -> Vec<String> {
    let mut saved = Engine::default();
    saved.execute("session.open", &json!({"path":project})).unwrap();
    saved.take_pending_audio_imports().into_iter().map(|job| job.params["path"].as_str().unwrap().to_owned()).collect()
}

#[test]
fn saved_audio_import_resumes_remaining_managed_copies_once_when_the_session_reopens() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Resume-Imports").unwrap().canonicalize().unwrap();
    let transfer = root.join("Offline transfer");
    let destination = root.join("Destination");
    std::fs::create_dir(&transfer).unwrap();
    std::fs::create_dir(&destination).unwrap();
    let project = destination.join("Interview.scraft");
    let names = ["Opening", "Answer", "Room tone"];
    let levels = [0.125, -0.25, 0.375];
    let mut paths = Vec::new();
    let mut original = Vec::new();
    for (name, level) in names.iter().zip(levels) {
        let path = transfer.join(format!("{name}.wav"));
        let buffer = AudioBuffer { sample_rate: 48_000, channels: vec![vec![level; 864]] };
        let bytes = craft_audio::encode(&buffer, &EncodeOptions::new(EncodeFormat::Wav).with_bit_depth(BitDepth::Int24)).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        original.push(bytes);
        paths.push(path);
    }
    let media = destination.join("Audio Files");
    let allowed = AutomationRoots::new(&[&transfer, &destination], &[&destination]).unwrap().unwrap();
    confine(Some(&allowed), || {
        let mut first = app();
        first.run("session.save_as", json!({"path":project})).unwrap();
        import::start(&mut first, json!({"paths":paths,"transfer_only":true,"preserve_native":true}));
        advance(&mut first, 1);
        let source = &first.engine.session().sources[0];
        assert_eq!(std::fs::read(destination.join(&source.path)).unwrap(), original[0]);
        assert_eq!(std::fs::read_dir(&media).unwrap().count(), 1);
        first.run("session.save", json!({})).unwrap();
        first.run("session.close", json!({})).unwrap();
        let expected: Vec<_> = paths[1..].iter().map(|path| path.to_str().unwrap().to_owned()).collect();
        assert_eq!(pending_paths(&project), expected);
    });

    // Opening the destination without authority to read the transfer folder leaves those jobs pending.
    let local = AutomationRoots::new(&[&destination], &[&destination]).unwrap().unwrap();
    confine(Some(&local), || {
        let mut reader = app();
        reader.run("session.open", json!({"path":project})).unwrap();
        reader.run("window.task_manager", json!({})).unwrap();
        let mut h = Harness::builder()
            .with_context_setup(soundcraft_ui_egui::framework::install_headless)
            .with_size(egui::vec2(1440.0, 1000.0))
            .build_ui_state(
                |ui, app: &mut SoundApp| {
                    app.logic(ui.ctx());
                    app.ui(ui);
                },
                reader,
            );
        h.run_steps(5);
        assert!(h.query_by_label("Audio Imports").is_some());
        assert!(h.query_by_label("Answer.wav").is_some());
        assert!(h.query_by_label("Room tone.wav").is_some());
        assert_eq!(h.state().engine.session().sources.len(), 1);
        assert_eq!(std::fs::read_dir(&media).unwrap().count(), 1);
        h.state_mut().run("session.save", json!({})).unwrap();
        assert_eq!(pending_paths(&project).len(), 2);
    });

    confine(Some(&allowed), || {
        let mut restored = app();
        restored.run("session.open", json!({"path":project})).unwrap();
        assert_eq!(restored.engine.session().sources.len(), 1);
        advance(&mut restored, 3);
        for (index, source) in restored.engine.session().sources.iter().enumerate() {
            assert_eq!(source.name, names[index]);
            assert_eq!(std::fs::read(destination.join(&source.path)).unwrap(), original[index]);
            assert_eq!(restored.engine.session().pool.get(source.id).unwrap().channel(0).unwrap()[120], levels[index]);
        }
        assert_eq!(std::fs::read_dir(&media).unwrap().count(), 3);
        restored.run("session.save", json!({})).unwrap();
        restored.run("session.close", json!({})).unwrap();
        assert!(pending_paths(&project).is_empty());
    });
    std::fs::rename(&transfer, root.join("Disconnected transfer")).unwrap();
    confine(Some(&local), || {
        let mut reopened = app();
        reopened.run("session.open", json!({"path":project})).unwrap();
        advance(&mut reopened, 3);
        assert_eq!(reopened.engine.session().tracks.iter().flat_map(|track| track.clips()).count(), 3);
        assert_eq!(std::fs::read_dir(&media).unwrap().count(), 3);
        for (source, level) in reopened.engine.session().sources.iter().zip(levels) {
            assert_eq!(reopened.engine.session().pool.get(source.id).unwrap().channel(0).unwrap()[120], level);
        }
    });
    std::fs::remove_dir_all(root).unwrap();
}
