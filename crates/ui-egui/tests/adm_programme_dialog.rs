use egui::{Role, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use soundcraft_engine::Engine;
use soundcraft_ui_egui::{Services, SoundApp, menus};

#[path = "../../engine/tests/support/adm_programme_fixture.rs"]
mod fixture;

#[test]
fn adm_import_dialog_requires_a_language_and_only_imports_that_programme() {
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "dex-adm-language-dialog").unwrap();
    let path = dir.join("Languages.bw64");
    let (mut producer, plan) = fixture::plan(&path);
    producer.execute("file.export_adm_presentations", &plan).unwrap();
    let services = Services {
        pick_open: Some(Box::new(move |_, extensions| {
            assert!(extensions.contains(&"bw64"));
            Some(path.clone())
        })),
        ..Default::default()
    };
    let app = SoundApp::new(Engine::default(), None, services);
    let mut h = Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440., 950.)).build_ui_state(
        |ui, app| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        app,
    );
    menus::invoke_menu(h.state_mut(), "file.import_adm", "File > Import > ADM Master…");
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "Browse…").click();
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "Import").click();
    h.run_steps(3);
    assert!(h.state().engine.session().tracks.is_empty(), "no programme was selected");
    h.get_by_role_and_label(Role::ComboBox, "ADM programme").click();
    h.run_steps(4);
    h.get_by_label("French · fra").click();
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "Import").click();
    h.run_steps(5);
    let names = h.state().engine.session().tracks.iter().map(|track| track.name.as_str()).collect::<Vec<_>>();
    assert_eq!(names, ["Shared Atmosphere", "French Dialogue"]);
    std::fs::remove_dir_all(dir).unwrap();
}
