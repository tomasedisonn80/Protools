use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_ui_egui::{Services, SoundApp};

#[test]
fn import_audio_opens_independent_pcm_mxf_and_keeps_its_first_sample() {
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Import-PCM-MXF").unwrap();
    let path = dir.join("Synthetic PCM.mxf");
    // Original samples wrapped by FFmpeg. The fixture generator is in engine/tests/fixtures.
    std::fs::write(&path, include_bytes!("../../../engine/tests/fixtures/synthetic-mono-pcm.mxf")).unwrap();
    let picked = path.clone();
    let services = Services { pick_open_many: Some(Box::new(move |_| vec![picked.clone()])), ..Default::default() };
    let mut app = SoundApp::new(Engine::default(), None, services);
    assert!(app.dialogs.open_for_command(&app.engine, "file.import_audio"));
    let mut h = Harness::builder()
        .with_context_setup(soundcraft_ui_egui::framework::install_headless)
        .with_size(vec2(1400.0, 900.0))
        .with_max_steps(1000)
        .build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    h.run();
    h.get_by_label("Browse…").click();
    h.run_steps(2);
    h.get_by_label("OK").click();
    h.run_steps(2);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while h.state().imports.busy() {
        assert!(std::time::Instant::now() < deadline, "{}", h.state().ui.status);
        std::thread::sleep(std::time::Duration::from_millis(1));
        h.step();
    }
    h.run();
    let imported = h.state().engine.session().track_by_name("Synthetic PCM").unwrap_or_else(|| panic!("{}", h.state().ui.status));
    let [clip] = imported.clips() else { panic!("expected one imported clip") };
    assert_eq!((imported.channels(), clip.start, clip.source_offset()), (1, 0, 0));
    let source = h.state().engine.session().pool.get(clip.source().unwrap()).unwrap();
    assert_eq!(source.buffer.sample_rate, 48_000);
    let mut expected = vec![0.0; 5760];
    expected[0] = -0.25;
    expected[317] = 0.75;
    assert_eq!(source.channel(0).unwrap(), expected);

    let saved = dir.join("Collected.scraft");
    h.state_mut().run("session.save_as", json!({"path": saved})).unwrap();
    std::fs::remove_file(path).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path": saved})).unwrap();
    let clip = &reopened.session().track_by_name("Synthetic PCM").unwrap().clips()[0];
    let pcm = reopened.session().pool.get(clip.source().unwrap()).unwrap();
    assert_eq!(pcm.channel(0).unwrap(), expected);
    std::fs::remove_dir_all(dir).unwrap();
}
