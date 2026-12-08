//! Desktop workflow for an original cue-marked WAVE interop file.
use egui::{Role, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::FadeShape;
use soundcraft_ui_egui::{Services, SoundApp, menus};

#[path = "../../engine/tests/support/sliced_wave_fixture.rs"]
mod fixture;

#[test]
fn sliced_wave_dialog_applies_saved_fade_defaults_at_the_file_tempo() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "dex-sliced-dialog").unwrap();
    let wave = root.join("Original.wav");
    let bytes = fixture::wave(48_000, &[(0, "Kick"), (4800, "Snare"), (9632, "Hat")], Some(90.));
    std::fs::write(&wave, &bytes).unwrap();
    let picked = wave.clone();
    let services = Services {
        pick_open: Some(Box::new(move |command, extensions| {
            assert_eq!(command, "file.import_wave_slices");
            assert!(extensions.contains(&"wav"));
            Some(picked.clone())
        })),
        ..Default::default()
    };
    let mut app = SoundApp::new(Engine::default(), None, services);
    app.ui.sliced_loop_fade_ms = 2.0;
    app.ui.sliced_loop_fade_shape = FadeShape::Linear;
    let state = serde_json::to_value(&app.ui).unwrap();
    app.ui = serde_json::from_value(state).unwrap();
    app.run("edit.select", json!({"start":1000})).unwrap();

    let mut h = Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1200., 900.)).build_ui_state(
        |ui, app| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        app,
    );
    const PATH: &str = "File > Import > Sliced WAVE Loop…";
    let extra = menus::ui_aliases();
    assert_eq!(soundcraft_engine::catalog::implemented_by(PATH, &extra).as_deref(), Some("file.import_wave_slices"));
    menus::invoke_menu(h.state_mut(), "file.import_wave_slices", PATH);
    h.run_steps(4);
    assert_eq!(h.state().dialogs.open_name(), Some("import_sliced_wave"));
    h.get_by_role_and_label(Role::Button, "Browse…").click();
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "OK").click();
    h.run_steps(4);

    let app = h.state();
    assert_ne!(app.dialogs.open_name(), Some("import_sliced_wave"), "{}", app.ui.status);
    let clips = app.engine.session().tracks[0].clips();
    assert_eq!(clips.iter().map(|c| (c.name.as_str(), c.start)).collect::<Vec<_>>(), [("Kick", 1000), ("Snare", 4600), ("Hat", 8224)]);
    assert_eq!(clips[0].fade_in.len, 0);
    assert_eq!(clips[0].fade_out.len, 96);
    assert_eq!(clips[1].fade_in.len, 96);
    assert_eq!(clips[1].fade_in.shape, FadeShape::Linear);
    assert_eq!(clips[2].fade_out.len, 0);
    assert_eq!(std::fs::read(&wave).unwrap(), bytes);
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires the separately installed Chirashi converter"]
fn native_rex_dialog_applies_saved_fade_defaults_and_uses_native_tempo() {
    const ID: &str = "file.import_rex";
    const PATH: &str = "File > Import > Sliced REX Loop…";
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "dex-rex-dialog").unwrap();
    let input = fixture::rex_fixture(&root);
    let original = std::fs::read(&input).unwrap();
    let selected = input.clone();
    let services = Services {
        pick_open: Some(Box::new(move |command, extensions| {
            assert_eq!(command, ID);
            assert_eq!(extensions, ["rex", "rx2"]);
            Some(selected.clone())
        })),
        ..Default::default()
    };
    let mut app = SoundApp::new(Engine::default(), None, services);
    app.ui.sliced_loop_fade_ms = 2.0;
    app.ui.sliced_loop_fade_shape = FadeShape::Linear;
    app.run("edit.select", json!({"start":1000})).unwrap();
    let mut h = Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1200., 900.)).build_ui_state(
        |ui, app| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        app,
    );
    assert_eq!(soundcraft_engine::catalog::implemented_by(PATH, &menus::ui_aliases()).as_deref(), Some(ID));
    menus::invoke_menu(h.state_mut(), ID, PATH);
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "Browse…").click();
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "OK").click();
    h.run_steps(4);

    let app = h.state();
    assert_ne!(app.dialogs.open_name(), Some("import_sliced_wave"), "{}", app.ui.status);
    let clips = app.engine.session().tracks[0].clips();
    assert_eq!(clips.iter().map(|c| (c.source_offset(), c.start)).collect::<Vec<_>>(), [(0, 1000), (4800, 4600), (9632, 8224)]);
    assert_eq!(clips[0].fade_out.len, 96);
    assert_eq!(clips[1].fade_in.len, 96);
    assert_eq!(clips[1].fade_in.shape, FadeShape::Linear);
    assert_eq!(clips[2].fade_out.len, 0);
    assert_eq!(std::fs::read(&input).unwrap(), original);
    std::fs::remove_dir_all(root).unwrap();
}
