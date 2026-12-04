use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_ui_egui::{Services, SoundApp};

#[test]
fn import_audio_uses_sd2_appledouble_format_and_reports_missing_resource_fork() {
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Import-SD2").unwrap();
    let path = dir.join("Legacy Stereo.sd2");
    let sidecar = dir.join("._Legacy Stereo.sd2");
    std::fs::write(&path, include_bytes!("../../../engine/tests/fixtures/synthetic-stereo.sd2")).unwrap();
    let picked = path.clone();
    let services = Services { pick_open_many: Some(Box::new(move |_| vec![picked.clone()])), ..Default::default() };
    let mut engine = Engine::default();
    engine.execute("session.new", &json!({"sample_rate": 44100})).unwrap();
    let mut app = SoundApp::new(engine, None, services);
    assert!(app.dialogs.open_for_command(&app.engine, "file.import_audio"));
    let mut h = Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1400.0, 900.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        app,
    );
    h.run();
    let submit = |h: &mut Harness<'_, SoundApp>| {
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
    };
    submit(&mut h);
    assert!(h.state().ui.status.contains("requires its AppleDouble resource fork"), "{}", h.state().ui.status);
    assert!(h.state().ui.status.contains("._Legacy Stereo.sd2"), "{}", h.state().ui.status);
    assert!(h.state().engine.session().tracks.is_empty());

    std::fs::write(&sidecar, include_bytes!("../../../engine/tests/fixtures/._synthetic-stereo.sd2")).unwrap();
    let app = h.state_mut();
    assert!(app.dialogs.open_for_command(&app.engine, "file.import_audio"));
    h.run();
    submit(&mut h);
    let imported = h.state().engine.session().track_by_name("Legacy Stereo").unwrap_or_else(|| panic!("{}", h.state().ui.status));
    let [clip] = imported.clips() else { panic!("expected one imported clip") };
    assert_eq!((imported.channels(), clip.start, clip.length), (2, 0, 4));
    let source = h.state().engine.session().pool.get(clip.source().unwrap()).unwrap();
    assert_eq!(source.buffer.sample_rate, 44_100);
    let scale = |input: [i16; 4]| input.map(|value| f32::from(value) / 32768.0);
    assert_eq!(source.channel(0).unwrap(), scale([-8192, 0, 1234, 24576]));
    assert_eq!(source.channel(1).unwrap(), scale([8192, -4096, -1234, -16384]));

    let saved = dir.join("Collected.scraft");
    h.state_mut().run("session.save_as", json!({"path": saved})).unwrap();
    std::fs::remove_file(path).unwrap();
    std::fs::remove_file(sidecar).unwrap();
    let mut reopened = Engine::default();
    assert_eq!(reopened.execute("session.open", &json!({"path": saved})).unwrap()["missing"], json!([]));
    let clip = &reopened.session().track_by_name("Legacy Stereo").unwrap().clips()[0];
    let pcm = reopened.session().pool.get(clip.source().unwrap()).unwrap();
    assert_eq!(pcm.channel(1).unwrap(), scale([8192, -4096, -1234, -16384]));
    std::fs::remove_dir_all(dir).unwrap();
}
