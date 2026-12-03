use egui::accesskit::Role;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_ui_egui::{Services, SoundApp};
use std::path::Path;

#[test]
fn workspace_favorite_folders_survive_restart_and_an_unavailable_favorite() {
    use soundcraft_ui_egui::UiState;

    let library = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Favorite-Folders").unwrap();
    let first = library.join("First").join("Drums");
    let second = library.join("Second").join("Strings");
    for folder in [&first, &second] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let paths = [&first, &second].map(|path| path.to_str().unwrap().to_owned());
    let make_harness = |app| {
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1400.0, 950.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        )
    };
    let picks = std::cell::RefCell::new(std::collections::VecDeque::from([first.clone(), second.clone()]));
    let services = Services { pick_folder: Some(Box::new(move |_| picks.borrow_mut().pop_front())), ..Services::default() };
    let mut old = make_harness(SoundApp::new(soundcraft_engine::Engine::default(), None, services));
    old.state_mut().ui = serde_json::from_value(json!({"workspace_dir": library})).unwrap();
    assert!(old.state().ui.workspace_favorite_folders.is_empty());
    old.state_mut().run("window.workspace", json!({})).unwrap();
    old.run_steps(3);

    let open_menu = |h: &mut Harness<SoundApp>| {
        if h.query_by_label("Add Current Folder to Favorites").is_none() {
            h.get_by_label("Favorite Folders").click();
            h.run_steps(3);
        }
    };
    for folder in &paths {
        old.get_by_label("Choose Folder…").click();
        old.run_steps(3);
        assert_eq!(old.state().ui.workspace_dir, *folder);
        open_menu(&mut old);
        old.get_by_label("Add Current Folder to Favorites").click();
        old.run_steps(3);
    }
    assert_eq!(old.state().ui.workspace_favorite_folders, paths);
    let prefs = library.join("ui-preferences.json");
    std::fs::write(&prefs, serde_json::to_vec(&old.state().ui).unwrap()).unwrap();
    drop(old);

    let mut h = make_harness(SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default()));
    h.state_mut().ui = serde_json::from_slice::<UiState>(&std::fs::read(prefs).unwrap()).unwrap();
    h.state_mut().run("window.workspace", json!({})).unwrap();
    h.run_steps(3);
    let open_favorite = |h: &mut Harness<SoundApp>, path: &str| {
        open_menu(h);
        h.get_by_role_and_label(Role::Button, path).click();
        h.run_steps(3);
    };
    for path in &paths {
        open_favorite(&mut h, path);
        assert_eq!(h.state().ui.workspace_dir, *path);
    }

    std::fs::rename(&first, library.join("Offline Drums")).unwrap();
    h.get_by_label("Parent folder").click();
    h.run_steps(3);
    assert_eq!(Path::new(&h.state().ui.workspace_dir), second.parent().unwrap());
    open_favorite(&mut h, &paths[0]);
    h.get_by_label(&format!("Could not open favorite folder {}", paths[0]));
    assert_eq!(Path::new(&h.state().ui.workspace_dir), second.parent().unwrap());
    open_favorite(&mut h, &paths[1]);
    assert_eq!(h.state().ui.workspace_dir, paths[1]);
    assert_eq!(h.state().ui.workspace_favorite_folders, paths);
    std::fs::remove_dir_all(library).unwrap();
}

#[test]
fn the_workspace_finds_recursively_matching_media_files() {
    let library = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Library").unwrap();
    let first = Path::new("Acoustic").join("Harp.wav");
    let second = Path::new("Electric").join("Takes").join("Take HARP.wav");
    let other = Path::new("Acoustic").join("Violin.wav");
    let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.125; 120]] };
    let bytes = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap();
    for path in [&first, &second, &other] {
        let file = library.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, &bytes).unwrap();
    }
    std::fs::write(library.join("Harp.txt"), "not audio").unwrap();
    let app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1400.0, 950.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    h.state_mut().ui.workspace_dir = library.to_str().unwrap().into();
    h.state_mut().run("window.workspace", json!({})).unwrap();
    h.run_steps(3);
    h.get_by_role_and_label(Role::TextInput, "Search filenames").focus();
    h.run_steps(2);
    h.event(egui::Event::Text("hArP".into()));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while h.query_by_label(&second.to_string_lossy()).is_none() {
        h.step();
        assert!(std::time::Instant::now() < until, "workspace search did not finish");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    h.get_by_label(&first.to_string_lossy());
    assert!(h.query_by_label(&other.to_string_lossy()).is_none());
    assert!(h.query_by_label("Harp.txt").is_none());
    std::fs::remove_dir_all(library).unwrap();
}

#[test]
fn the_workspace_combines_stereo_and_sample_rate_and_labels_unavailable_metadata() {
    let library = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Audio-Filter").unwrap();
    for (file, sample_rate, channels) in [("Match.wav", 48_000, 2), ("Unmatched Rate.wav", 44_100, 2), ("Unmatched Width.wav", 48_000, 1)] {
        let audio = craft_audio::AudioBuffer { sample_rate, channels: vec![vec![0.25; 96]; channels] };
        let bytes = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap();
        std::fs::write(library.join(file), bytes).unwrap();
    }
    std::fs::write(library.join("Broken.wav"), b"not a WAV file").unwrap();

    let app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1400.0, 950.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    h.state_mut().ui.workspace_dir = library.to_str().unwrap().into();
    h.state_mut().run("window.workspace", json!({})).unwrap();
    h.run_steps(3);
    h.get_by_role_and_label(Role::CheckBox, "Stereo only").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::TextInput, "Sample rate (Hz)").focus();
    h.run_steps(2);
    h.event(egui::Event::Text("48000".into()));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        h.step();
        if h.query_by_label("Match.wav").is_some()
            && h.query_by_label("Broken.wav · Metadata unavailable").is_some()
            && h.query_by_label("Unmatched Rate.wav").is_none()
        {
            break;
        }
        assert!(std::time::Instant::now() < until, "combined Workspace metadata search did not finish");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(h.query_by_label("Unmatched Width.wav").is_none());
    assert!(h.query_by_label("Broken.wav").is_none());
    std::fs::remove_dir_all(library).unwrap();
}

#[test]
fn the_workspace_finds_only_presets_with_the_saved_tag_after_restart() {
    let library = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Tagged-Presets").unwrap();
    let first = Path::new("First").join("Lead.json");
    let second = Path::new("Second").join("Deeper").join("Backing.JSON");
    let different = Path::new("Second").join("dialogue.json");
    let mut original = soundcraft_engine::Engine::default();
    original.execute("track.new", &json!({"name": "Vox"})).unwrap();
    let before = original.session_arc();
    let undo = original.undo_history().len();
    for (relative, tags) in [(&first, json!(["Dialogue", "VO"])), (&second, json!([" dialogue "])), (&different, json!(["dialogue bus"]))] {
        let path = library.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        original.execute("track.save_preset", &json!({"track": "Vox", "path": path, "tags": tags})).unwrap();
    }
    assert!(std::sync::Arc::ptr_eq(&before, &original.session_arc()));
    assert_eq!(original.undo_history().len(), undo);
    std::fs::write(library.join("unrelated.json"), r#"{"format":"unrelated","tags":["dialogue"]}"#).unwrap();
    drop(original);

    let app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1400.0, 950.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    h.state_mut().ui.workspace_dir = library.to_str().unwrap().into();
    h.state_mut().run("window.workspace_presets", json!({})).unwrap();
    h.run_steps(3);
    h.get_by_role_and_label(Role::TextInput, "Search preset tags").focus();
    h.run_steps(2);
    h.event(egui::Event::Text(" DiALOGuE ".into()));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while h.query_by_label(&second.to_string_lossy()).is_none() {
        h.step();
        assert!(std::time::Instant::now() < until, "workspace preset search did not finish");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    h.get_by_label(&first.to_string_lossy());
    assert!(h.query_by_label(&different.to_string_lossy()).is_none());
    assert!(h.query_by_label("unrelated.json").is_none());
    assert!(h.state().engine.session().tracks.is_empty());
    std::fs::remove_dir_all(library).unwrap();
}

#[test]
fn the_workspace_plays_switches_and_stops_file_audio_without_editing_the_project() {
    use soundcraft_playback::Player;

    let library = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Preview-Library").unwrap();
    for (name, left, right) in [("First.wav", 0.5, 0.0), ("Second.wav", 0.0, -0.375)] {
        let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![left; 4_800], vec![right; 4_800]] };
        let bytes = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap();
        std::fs::write(library.join(name), bytes).unwrap();
    }
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    app.run("track.new", json!({"name": "Existing track"})).unwrap();
    app.run("edit.select", json!({"start": 9600, "end": 9600})).unwrap();
    let before = app.engine.session_arc();
    let undo = app.engine.undo_history().len();
    let (player, mut render) = Player::callback_fixture(app.engine.session_arc());
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1400.0, 950.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(2);
    h.state_mut().player = Some(player);
    h.state_mut().ui.workspace_dir = library.to_str().unwrap().into();
    h.state_mut().run("window.workspace", json!({})).unwrap();
    h.run_steps(3);
    let position = h.state().position();
    let transport_position = h.state().engine.transport.position;

    for (name, expected) in [("First.wav", [0.5, 0.0]), ("Second.wav", [0.0, -0.375])] {
        h.get_by_label(&format!("🔊 {name}")).click();
        h.run_steps(2);
        h.get_by_label("Play Preview").click();
        h.run_steps(2);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let status = format!("Previewing {name}");
        while h.query_by_label(&status).is_none() {
            h.step();
            assert!(std::time::Instant::now() < until, "no preview for {name}");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let mut output = [0.0; 512];
        render(&mut output);
        assert!((output[256] - expected[0]).abs() < 0.001);
        assert!((output[257] - expected[1]).abs() < 0.001);
    }
    h.get_by_label("Stop Preview").click();
    h.run_steps(2);
    let mut output = [1.0; 512];
    render(&mut output);
    assert!(output.iter().all(|sample| *sample == 0.0));

    let app = h.state();
    let after = app.engine.session();
    assert_eq!(before.tracks, after.tracks);
    assert_eq!(before.sources, after.sources);
    assert_eq!(before.edit.selection, after.edit.selection);
    assert_eq!(app.engine.undo_history().len(), undo);
    assert!(!app.is_playing());
    assert_eq!(app.position(), position);
    assert_eq!(app.engine.transport.position, transport_position);
    std::fs::remove_dir_all(library).unwrap();
}
