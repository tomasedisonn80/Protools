use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_ui_egui::{Services, SoundApp};

#[test]
fn aaf_import_resolves_original_or_rendered_effect_audio_at_the_same_edit() {
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-AAF-Effect-Media").unwrap();
    let path = dir.join("Generated.aaf");
    let original = include_bytes!("../../../engine/tests/fixtures/synthetic-effect-media.aaf");
    std::fs::write(&path, original).unwrap();
    for (label, offset, value) in [("Use original source media", 317, 0.375), ("Use rendered effect media", 501, -0.75)] {
        let picked = path.clone();
        let services = Services { pick_open: Some(Box::new(move |_, _| Some(picked.clone()))), ..Default::default() };
        let mut app = SoundApp::new(Engine::default(), None, services);
        app.run("window.import_aaf", json!({})).unwrap();
        let mut h =
            Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 980.0)).build_ui_state(
                |ui, app: &mut SoundApp| {
                    app.logic(&ui.ctx().clone());
                    app.ui(ui);
                },
                app,
            );
        h.run();
        h.get_by_label("Browse…").click();
        h.run();
        h.get_by_label("AAF Effect Media").click();
        h.run();
        h.get_by_label(label).click();
        h.run();
        h.get_by_label("Analyze AAF").click();
        h.run_steps(2);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while h.state().aaf_import.inspect()["busy"] == true {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(1));
            h.step();
        }
        h.run();
        let state = h.state().aaf_import.inspect();
        assert_eq!(state["preview"]["embedded_sources"], 1, "{state}");
        h.get_by_label("Import").click();
        h.run_steps(3);
        let app = h.state_mut();
        let [track] = app.engine.session().tracks.as_slice() else { panic!("{}", app.ui.status) };
        let [clip] = track.clips() else { panic!("expected one effect edit") };
        assert_eq!((clip.start, clip.length, clip.source_offset()), (125, 96, offset));
        let source = clip.source().unwrap();
        let file = dir.join(format!("{offset}.scraft"));
        app.run("session.save_as", json!({"path": file})).unwrap();
        app.run("session.open", json!({"path": file})).unwrap();
        let channel = app.engine.session().pool.get(source).unwrap().channel(0).unwrap();
        assert_eq!(channel.len(), 1024);
        let offset = offset as usize;
        assert_eq!(&channel[offset..offset + 96], &[value; 96]);
        assert_eq!((channel[offset - 1], channel[offset + 96]), (0.0, 0.0));
    }
    assert_eq!(std::fs::read(&path).unwrap(), original);
    std::fs::remove_dir_all(dir).unwrap();
}
