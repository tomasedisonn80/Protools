use egui::{Role, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use soundcraft_engine::{Engine, autosave};
use soundcraft_ui_egui::{Services, SoundApp, menus};

#[path = "../../../engine/tests/support/adm_wave_fixture.rs"]
mod fixture;

#[test]
fn adm_master_inspection_shows_timing_bed_and_objects_before_cancel() {
    let folder = autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-ADM-Dialog").unwrap();
    let master = folder.join("Original.bw64");
    std::fs::write(&master, fixture::mixed_master()).unwrap();
    let services = Services {
        pick_open: Some(Box::new(move |title, extensions| {
            assert_eq!(title, "Import ADM Master");
            assert!(extensions.contains(&"bw64"));
            Some(master.clone())
        })),
        ..Default::default()
    };
    let app = SoundApp::new(Engine::default(), None, services);
    let before = app.engine.session().to_json().unwrap();
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 1000.0)).build_ui_state(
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
    h.get_by_label("Beds 1 · Objects 1");
    h.get_by_label("48000 Hz · 9600 samples");
    h.get_by_label("Broadcast start 96000 samples");
    h.get_by_label("Timecode rate 25/1 fps");
    h.get_by_label("Music Bed · Stereo");
    h.get_by_label("Traveling Tone · Mono");
    assert_eq!(h.state().engine.session().to_json().unwrap(), before);
    h.get_by_role_and_label(Role::Button, "Cancel").click();
    h.run_steps(3);
    assert_ne!(h.state().dialogs.open_name(), Some("adm_import"));
    assert_eq!(h.state().engine.session().to_json().unwrap(), before);
    std::fs::remove_dir_all(folder).unwrap();
}
