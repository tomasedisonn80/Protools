//! Physical local cache removal and rehydration through File > Shared Projects.
#![cfg(not(target_arch = "wasm32"))]

use craft_audio::AudioBuffer;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::{
    Engine,
    edit::place_clip,
    file_access::{AutomationRoots, confine},
    io::add_source,
};
use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};
use soundcraft_ui_egui::{Services, SoundApp, menus::invoke_menu};
use std::path::Path;

fn harness(mut app: SoundApp, cache: &Path) -> Harness<'static, SoundApp> {
    app.ui.shared_project_cache_root = Some(cache.to_str().unwrap().to_owned());
    invoke_menu(&mut app, "shared_project.open", "File > Shared Projects...");
    let mut harness =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1440.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(4);
    harness
}

#[test]
fn closed_shared_project_cache_recovers_from_unchanged_share_without_removing_other_files() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Cleared-Cache").unwrap().canonicalize().unwrap();
    let remote = root.join("Share");
    let cache = root.join("Cache");
    let outside = root.join("Unrelated");
    for folder in [&remote, &cache, &outside] {
        std::fs::create_dir(folder).unwrap();
    }
    let unrelated = outside.join("Notes.txt");
    let sibling_file = cache.join("Personal notes.txt");
    std::fs::write(&unrelated, "Shared contact sheet").unwrap();
    std::fs::write(&sibling_file, "Local scratchpad").unwrap();
    let project = remote.join("Dialogue.scraft");
    let second_project = remote.join("Interview.scraft");
    let signal: Vec<_> = (0..704).map(|frame| (frame % 41 - 20) as f32 / 64.0).collect();
    let mut donor = Engine::default();
    let session = donor.session_mut();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Scene 42"));
    let source =
        add_source(session, "Dialogue recording", AudioBuffer { sample_rate: 48_000, channels: vec![signal.clone()] }, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Guide dialogue", source, 42, 17, 614);
    place_clip(session, track, clip);
    donor.execute("session.save_as", &json!({"path":project})).unwrap();
    donor.execute("session.save_as", &json!({"path":second_project})).unwrap();
    let remote_audio = remote.join(&donor.session().source(source).unwrap().path);
    let project_bytes = std::fs::read(&project).unwrap();
    let audio_bytes = std::fs::read(&remote_audio).unwrap();

    let mut engine = Engine::default();
    let opened = engine.execute("shared_project.open", &json!({"cache_root":cache,"source":project})).unwrap();
    let first_id = opened["entry"]["id"].as_str().unwrap();
    let first_folder = cache.join(first_id);
    let original_work = std::path::PathBuf::from(engine.path.as_deref().unwrap());
    let save = engine.execute("shared_project.save_revision", &json!({"name":"Original cut"})).unwrap();
    let revision = save["revision_id"].as_str().unwrap();
    let revision_media = soundcraft_engine::shared_project::list_revisions(&cache, first_id).unwrap();
    let mut observer = Engine::default();
    let second = observer.execute("shared_project.open", &json!({"cache_root":cache,"source":second_project})).unwrap();
    let second_id = second["entry"]["id"].as_str().unwrap();
    let second_work = std::path::PathBuf::from(observer.path.as_deref().unwrap());

    let remove = json!({"cache_root":cache,"id":first_id,"confirm":true});
    assert!(engine.execute("shared_project.clear_cache", &remove).is_err());
    assert!(observer.execute("shared_project.clear_cache", &remove).is_err());
    engine.execute("session.revert", &json!({})).unwrap();
    assert!(observer.execute("shared_project.clear_cache", &remove).is_err());
    engine.execute("session.close", &json!({})).unwrap();
    engine.execute("session.open", &json!({"path":original_work})).unwrap();
    assert!(observer.execute("shared_project.clear_cache", &remove).is_err());
    engine.execute("session.close", &json!({})).unwrap();
    assert!(observer.execute("shared_project.clear_cache", &json!({"cache_root":cache,"id":first_id})).is_err());

    let read_only = AutomationRoots::new(&[&cache], &[]).unwrap().unwrap();
    confine(Some(&read_only), || {
        assert!(observer.execute("shared_project.clear_cache", &remove).is_err());
    });
    assert!(original_work.is_file());
    #[cfg(unix)]
    {
        let link = original_work.parent().unwrap().join("Audio Files/Outside.wav");
        std::os::unix::fs::symlink(&unrelated, &link).unwrap();
        assert!(observer.execute("shared_project.clear_cache", &remove).is_err());
        assert_eq!(std::fs::read_to_string(&link).unwrap(), "Shared contact sheet");
        std::fs::remove_file(link).unwrap();
    }
    let user_file = original_work.parent().unwrap().join("Audio Files/Personal scratch.wav");
    std::fs::write(&user_file, "Keep this user file").unwrap();
    let local_only = AutomationRoots::new(&[&cache], &[&cache]).unwrap().unwrap();

    confine(Some(&local_only), || {
        let mut app = harness(SoundApp::new(observer, None, Services::default()), &cache);
        app.get_by_label("Clear Dialogue Local Cache…").click_accesskit();
        app.run_steps(3);
        app.get_by_label("Cancel").click_accesskit();
        app.run_steps(3);
        assert!(original_work.is_file());

        app.get_by_label("Clear Dialogue Local Cache…").click_accesskit();
        app.run_steps(3);
        app.get_by_label("Clear Local Cache").click_accesskit();
        app.run_steps(3);
        assert_eq!(std::fs::read_to_string(&user_file).unwrap(), "Keep this user file");
        assert!(first_folder.is_dir());
        std::fs::rename(&user_file, outside.join("Personal scratch.wav")).unwrap();

        app.get_by_label("Clear Dialogue Local Cache…").click_accesskit();
        app.run_steps(3);
        app.get_by_label("Clear Local Cache").click_accesskit();
        app.run_steps(3);
        assert!(!first_folder.exists(), "{}", app.state().ui.status);
        assert!(second_work.is_file());
        assert!(soundcraft_engine::shared_project::cache_entry(&cache, second_id).is_ok());
        assert!(app.query_by_label("Open Dialogue Offline").is_none());
        app.get_by_label("Restore Dialogue from Share").click_accesskit();
        app.run_steps(3);
        assert!(!first_folder.exists());
        assert_eq!(app.state().engine.path.as_deref(), second_work.to_str());
    });
    assert_eq!(std::fs::read(&project).unwrap(), project_bytes);
    assert_eq!(std::fs::read(&remote_audio).unwrap(), audio_bytes);
    assert_eq!(std::fs::read_to_string(&sibling_file).unwrap(), "Local scratchpad");
    assert_eq!(std::fs::read_to_string(&unrelated).unwrap(), "Shared contact sheet");

    let restore_scope = AutomationRoots::new(&[&remote, &cache], &[&cache]).unwrap().unwrap();
    confine(Some(&restore_scope), || {
        let mut app = harness(SoundApp::new(Engine::default(), None, Services::default()), &cache);
        app.get_by_label("Restore Dialogue from Share").click_accesskit();
        app.run_steps(4);
        let result = app.state_mut().run("shared_project.status", json!({})).unwrap();
        assert_eq!(result["mode"], "synchronized", "{}", app.state().ui.status);
        assert_eq!(result["entry"]["id"], first_id);
        assert_ne!(result["entry"]["snapshot"], opened["entry"]["snapshot"]);
        let engine = &app.state().engine;
        assert_eq!(engine.session().pool.get(source).unwrap().channel(0).unwrap(), signal);
        let new_work = Path::new(engine.path.as_deref().unwrap());
        assert_ne!(new_work, original_work);
        let restored_media = new_work.parent().unwrap().join(&engine.session().source(source).unwrap().path);
        assert_eq!(std::fs::read(restored_media).unwrap(), audio_bytes);
        assert_eq!(soundcraft_engine::shared_project::list_revisions(&cache, first_id).unwrap(), revision_media);
        let result = app.state_mut().run("shared_project.restore_revision", json!({"revision":revision})).unwrap();
        assert_eq!(result["revision"]["name"], "Original cut");
        assert_eq!(app.state().engine.session().pool.get(source).unwrap().channel(0).unwrap(), signal);
    });
    assert_eq!(std::fs::read_to_string(outside.join("Personal scratch.wav")).unwrap(), "Keep this user file");
    std::fs::remove_dir_all(root).unwrap();
}
