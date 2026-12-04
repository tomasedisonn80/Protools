use craft_audio::AudioBuffer;
use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::{Engine, edit::place_clip, io::add_source};
use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};
use soundcraft_ui_egui::{Services, SoundApp, menus::invoke_menu};

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn shared_project_dialog_reopens_the_synchronized_media_after_disconnection() {
    let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Shared-Cache").unwrap();
    let remote = folder.join("Authorized share");
    let cache = folder.join("Local cache");
    std::fs::create_dir(&remote).unwrap();
    std::fs::create_dir(&cache).unwrap();
    let source_document = remote.join("Voice project.scraft");
    let waveform: Vec<f32> = (0..2048).map(|frame| (frame % 23 - 11) as f32 / 32.0).collect();
    let mut donor = Engine::default();
    let session = donor.session_mut();
    session.name = "Shared voice".into();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Source track"));
    let audio = AudioBuffer { sample_rate: 48_000, channels: vec![waveform.clone()] };
    let source = add_source(session, "Managed voice", audio, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Voice phrase", source, 101, 300, 768);
    place_clip(session, track, clip);
    donor.execute("session.save_as", &json!({"path":source_document})).unwrap();
    let original = std::fs::read(&source_document).unwrap();
    let name = donor.session().source(source).unwrap().path.clone();
    let original_audio = std::fs::read(remote.join(&name)).unwrap();

    let selected_folder = cache.clone();
    let selected_project = source_document.clone();
    let services = Services {
        pick_folder: Some(Box::new(move |_| Some(selected_folder.clone()))),
        pick_open: Some(Box::new(move |purpose, extensions| {
            assert_eq!(purpose, "shared_project.open");
            assert_eq!(extensions, ["scraft"]);
            Some(selected_project.clone())
        })),
        ..Default::default()
    };
    let mut app = SoundApp::new(Engine::default(), None, services);
    invoke_menu(&mut app, "shared_project.open", "File > Shared Projects...");
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    for button in ["Choose Cache Folder…", "Choose Shared Project…", "Synchronize and Open"] {
        h.get_by_label(button).click();
        h.run_steps(3);
    }
    let app = h.state_mut();
    let synchronized = app.run("shared_project.status", json!({})).unwrap();
    assert_eq!(synchronized["mode"], "synchronized", "{}", app.ui.status);
    let online_work = std::path::PathBuf::from(app.engine.path.as_deref().unwrap());
    assert!(online_work.starts_with(&cache));
    assert_eq!(std::fs::read(&source_document).unwrap(), original);
    assert_eq!(std::fs::read(remote.join(&name)).unwrap(), original_audio);
    let disconnected = folder.join("Disconnected share");
    std::fs::rename(&remote, &disconnected).unwrap();
    assert!(!source_document.exists());

    app.run("track.rename", json!({"track":track,"name":"Local working edit"})).unwrap();
    app.run("session.save", json!({})).unwrap();
    app.run("session.close", json!({})).unwrap();
    invoke_menu(app, "shared_project.open", "File > Shared Projects...");
    h.run_steps(4);
    let open_offline = format!("Open {} Offline", synchronized["entry"]["name"].as_str().unwrap());
    for button in ["Choose Cache Folder…", open_offline.as_str()] {
        h.get_by_label(button).click();
        h.run_steps(3);
    }
    let app = h.state_mut();
    let offline = app.run("shared_project.status", json!({})).unwrap();
    assert_eq!(offline["mode"], "offline", "{}", app.ui.status);
    assert_eq!(offline["entry"]["snapshot"], synchronized["entry"]["snapshot"]);
    assert_eq!(offline["entry"]["synchronized_at"], synchronized["entry"]["synchronized_at"]);
    assert!(app.ui.status.contains("offline") && app.ui.status.contains("Last synchronized"));
    assert_eq!(app.engine.session().name, "Voice project");
    assert_eq!(app.engine.session().track(track).unwrap().name, "Source track");
    assert_eq!(app.engine.session().pool.get(source).unwrap().buffer.channels[0], waveform);
    let local_copy = std::path::PathBuf::from(app.engine.path.as_deref().unwrap());
    assert_ne!(local_copy, online_work);
    assert!(std::fs::read_to_string(online_work).unwrap().contains("Local working edit"));
    let audio_path = local_copy.parent().unwrap().join(&app.engine.session().source(source).unwrap().path);
    assert_eq!(std::fs::read(audio_path).unwrap(), original_audio);
    assert_eq!(std::fs::read(disconnected.join(source_document.file_name().unwrap())).unwrap(), original);
    std::fs::remove_dir_all(folder).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn project_cache_preference_reopens_offline_and_preserves_the_last_writable_location() {
    use egui_kittest::kittest::NodeT;
    use soundcraft_engine::file_access::{AutomationRoots, confine};
    use soundcraft_ui_egui::{UiState, preferences::PreferencesPage};

    let folder =
        soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Cache-Preference").unwrap().canonicalize().unwrap();
    let remote = folder.join("Shared");
    let cache = folder.join("Selected cache");
    let denied = folder.join("Read-only cache");
    for entry in [&remote, &cache, &denied] {
        std::fs::create_dir(entry).unwrap();
    }
    let project = remote.join("Dialogue.scraft");
    let signal: Vec<_> = (0..640).map(|frame| (frame % 17 - 8) as f32 / 64.0).collect();
    let mut donor = Engine::default();
    let session = donor.session_mut();
    session.name = "Dialogue".into();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Dialogue"));
    let audio = AudioBuffer { sample_rate: 48_000, channels: vec![signal.clone()] };
    let source = add_source(session, "Dialogue take", audio, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Take 4", source, 0, 0, 640);
    place_clip(session, track, clip);
    donor.execute("session.save_as", &json!({"path":project})).unwrap();
    let source_bytes = std::fs::read(&project).unwrap();
    let audio_path = remote.join(&donor.session().source(source).unwrap().path);
    let original_audio = std::fs::read(&audio_path).unwrap();

    let scope = AutomationRoots::new(&[&remote, &cache, &denied], &[&cache]).unwrap().unwrap();
    let settings = confine(Some(&scope), || {
        let selected_cache = cache.clone();
        let services = Services { pick_folder: Some(Box::new(move |_| Some(selected_cache.clone()))), ..Services::default() };
        let mut app = SoundApp::new(Engine::default(), None, services);
        app.ui.preferences_page = PreferencesPage::Operation;
        app.run("setup.preferences", json!({"value":true})).unwrap();
        let mut h = cache_preference_harness(app);
        h.get_by_label("Change Project Media Cache Location").click_accesskit();
        h.run_steps(3);
        assert!(h.state().ui.shared_project_cache_root.is_none());
        h.get_by_label("OK").click_accesskit();
        h.run_steps(3);
        assert_eq!(h.state().ui.shared_project_cache_root.as_deref(), cache.to_str());
        assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 0);
        serde_json::to_vec(&h.state().ui).unwrap()
    });

    confine(Some(&scope), || {
        let selected_project = project.clone();
        let services = Services {
            pick_open: Some(Box::new(move |purpose, _| {
                assert_eq!(purpose, "shared_project.open");
                Some(selected_project.clone())
            })),
            ..Services::default()
        };
        let mut app = SoundApp::new(Engine::default(), None, services);
        app.ui = serde_json::from_slice(&settings).unwrap();
        invoke_menu(&mut app, "shared_project.open", "File > Shared Projects...");
        let mut h = cache_preference_harness(app);
        h.get_by_label("Choose Shared Project…").click_accesskit();
        h.run_steps(3);
        h.get_by_label("Synchronize and Open").click_accesskit();
        h.run_steps(3);
        let online = h.state_mut().run("shared_project.status", json!({})).unwrap();
        assert_eq!(online["mode"], "synchronized");
        assert!(std::path::Path::new(h.state().engine.path.as_deref().unwrap()).starts_with(&cache));
        assert_eq!(std::fs::read(&project).unwrap(), source_bytes);
        assert_eq!(std::fs::read(&audio_path).unwrap(), original_audio);
    });

    std::fs::rename(&remote, folder.join("Disconnected")).unwrap();
    let scope = AutomationRoots::new(&[&cache, &denied], &[&cache]).unwrap().unwrap();
    confine(Some(&scope), || {
        let picked_read_only = denied.clone();
        let services = Services { pick_folder: Some(Box::new(move |_| Some(picked_read_only.clone()))), ..Services::default() };
        let mut app = SoundApp::new(Engine::default(), None, services);
        app.ui = serde_json::from_slice::<UiState>(&settings).unwrap();
        app.run("setup.preferences", json!({"value":true})).unwrap();
        let mut h = cache_preference_harness(app);
        h.get_by_label("Change Project Media Cache Location").click_accesskit();
        h.run_steps(3);
        assert!(
            h.query_all_by_role(egui::Role::Label)
                .any(|node| { node.accesskit_node().value().as_deref().is_some_and(|value| value.starts_with("Cache location unavailable:")) })
        );
        h.get_by_label("OK").click_accesskit();
        h.run_steps(3);
        assert_eq!(h.state().ui.shared_project_cache_root.as_deref(), cache.to_str());
        assert_eq!(std::fs::read_dir(&denied).unwrap().count(), 0);

        invoke_menu(h.state_mut(), "shared_project.open", "File > Shared Projects...");
        h.run_steps(4);
        h.get_by_label("Open Dialogue Offline").click_accesskit();
        h.run_steps(3);
        let offline = h.state_mut().run("shared_project.status", json!({})).unwrap();
        assert_eq!(offline["mode"], "offline", "{}", h.state().ui.status);
        let engine = &h.state().engine;
        assert_eq!(engine.session().pool.get(source).unwrap().buffer.channels[0], signal);
        let opened = std::path::Path::new(engine.path.as_deref().unwrap());
        assert!(opened.starts_with(&cache));
        let local_audio = opened.parent().unwrap().join(&engine.session().source(source).unwrap().path);
        assert_eq!(std::fs::read(local_audio).unwrap(), original_audio);
    });
    std::fs::remove_dir_all(folder).unwrap();
}

fn cache_preference_harness(app: SoundApp) -> Harness<'static, SoundApp> {
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    h
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn local_session_becomes_a_shared_project_and_exports_an_independent_offline_copy() {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::path::PathBuf;

    let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Project-Transfer").unwrap();
    let author = folder.join("Author");
    let share = folder.join("Authorized share");
    let cache = folder.join("Local cache");
    let export = folder.join("Local delivery");
    for entry in [&author, &share, &cache, &export] {
        std::fs::create_dir(entry).unwrap();
    }
    let waveform: Vec<f32> = (0..2048).map(|frame| (frame % 19 - 9) as f32 / 32.0).collect();
    let mut engine = Engine::default();
    let session = engine.session_mut();
    session.name = "Transfer mix".into();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Local draft"));
    let source = add_source(session, "Author voice", AudioBuffer { sample_rate: 48_000, channels: vec![waveform.clone()] }, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Take 12", source, 123, 333, 768);
    place_clip(session, track, clip);
    let author_document = author.join("Transfer mix.scraft");
    engine.execute("session.save_as", &json!({"path":author_document})).unwrap();
    let author_document_bytes = std::fs::read(&author_document).unwrap();
    let author_voice = author.join(&engine.session().source(source).unwrap().path);
    let author_voice_bytes = std::fs::read(&author_voice).unwrap();
    let choices = RefCell::new(VecDeque::from([share.clone(), cache.clone(), export.clone()]));
    let services = Services { pick_folder: Some(Box::new(move |_| choices.borrow_mut().pop_front())), ..Default::default() };
    let mut app = SoundApp::new(engine, None, services);
    app.run("track.rename", json!({"track":track,"name":"Ready for shared edit"})).unwrap();
    assert!(app.engine.is_dirty());
    invoke_menu(&mut app, "shared_project.create", "File > Save as Shared Project...");
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    for button in ["Choose Share Folder…", "Choose Cache Folder…", "Save Shared Project"] {
        h.get_by_role_and_label(egui::accesskit::Role::Button, button).click();
        h.run_steps(3);
    }
    let app = h.state_mut();
    let shared = app.run("shared_project.status", json!({})).unwrap();
    assert_eq!(shared["mode"], "synchronized", "{}", app.ui.status);
    let remote_document = share.join("Transfer mix/Transfer mix.scraft");
    assert_eq!(shared["entry"]["source"], json!(remote_document));
    assert!(PathBuf::from(app.engine.path.as_deref().unwrap()).starts_with(&cache));
    let shared_bytes = std::fs::read(&remote_document).unwrap();
    assert!(std::str::from_utf8(&shared_bytes).unwrap().contains("Ready for shared edit"));
    assert_eq!(std::fs::read(&author_document).unwrap(), author_document_bytes);
    assert_eq!(std::fs::read(&author_voice).unwrap(), author_voice_bytes);

    let disconnected = folder.join("Disconnected share");
    std::fs::rename(&share, &disconnected).unwrap();
    let id = shared["entry"]["id"].clone();
    app.run("shared_project.open", json!({"cache_root":cache,"id":id,"offline":true})).unwrap();
    let working_path = app.engine.path.clone();
    app.run("track.rename", json!({"track":track,"name":"Finished offline"})).unwrap();
    invoke_menu(app, "shared_project.export_local", "File > Export Standalone Copy...");
    h.run_steps(4);
    for button in ["Choose Export Folder…", "Export Standalone Copy"] {
        h.get_by_role_and_label(egui::accesskit::Role::Button, button).click();
        h.run_steps(3);
    }
    let app = h.state_mut();
    let delivered = export.join("Transfer mix/Transfer mix.scraft");
    assert_eq!(app.ui.status, format!("Exported standalone copy to {}", delivered.display()));
    assert_eq!(app.engine.path, working_path);
    assert!(app.engine.is_dirty());
    assert_eq!(std::fs::read(disconnected.join("Transfer mix/Transfer mix.scraft")).unwrap(), shared_bytes);
    let mut reopened = Engine::default();
    app.run("session.close", json!({})).unwrap();
    std::fs::rename(cache, folder.join("Disconnected cache")).unwrap();
    reopened.execute("session.open", &json!({"path":delivered})).unwrap();
    assert_eq!(reopened.session().track(track).unwrap().name, "Finished offline");
    assert_eq!(reopened.session().pool.get(source).unwrap().buffer.channels[0], waveform);
    let clip = &reopened.session().track(track).unwrap().playlist().unwrap().clips[0];
    assert_eq!((clip.source_offset(), clip.start, clip.length), (123, 333, 768));
    assert_eq!(std::fs::read(&author_document).unwrap(), author_document_bytes);
    assert_eq!(std::fs::read(&author_voice).unwrap(), author_voice_bytes);
    std::fs::remove_dir_all(folder).unwrap();
}
