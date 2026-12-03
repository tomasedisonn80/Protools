use egui::accesskit::Role;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_ui_egui::{Services, SoundApp};
use std::path::Path;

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
