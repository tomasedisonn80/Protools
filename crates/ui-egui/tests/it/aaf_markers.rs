use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::MarkerKind;
use soundcraft_ui_egui::{Services, SoundApp};

#[test]
fn aaf_import_dialog_can_select_timeline_markers_independently_of_audio_tracks() {
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-AAF-Markers").unwrap();
    let path = dir.join("Generated.aaf");
    std::fs::write(&path, include_bytes!("../../../engine/tests/fixtures/synthetic-timeline-markers.aaf")).unwrap();
    let mut engine = Engine::default();
    engine.session_mut().add_marker("Existing", MarkerKind::Marker, 33, 33);
    let mut app = SoundApp::new(engine, None, Services::default());
    app.run("window.import_aaf", json!({"path": path})).unwrap();
    let mut h = Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 980.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        app,
    );
    let analyze = |h: &mut Harness<'_, SoundApp>| {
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
        assert_eq!(state["preview"]["markers"], 2, "{state}");
    };
    analyze(&mut h);
    h.get_by_label("Clear").click();
    h.run_steps(2);
    h.get_by_label("Import Timeline Markers").click();
    h.run_steps(2);
    h.get_by_label("Import").click();
    h.run_steps(3);

    let s = h.state().engine.session();
    assert!(s.tracks.is_empty());
    assert!(s.sources.is_empty());
    let markers: Vec<_> = s.markers.iter().map(|m| (m.name.as_str(), m.start, m.end, m.comments.as_str(), m.kind)).collect();
    assert_eq!(
        markers,
        [
            ("Existing", 33, 33, "", MarkerKind::Marker),
            ("Pickup slate", 13_440, 13_440, "Camera A, take 3", MarkerKind::Marker),
            ("Room tone", 21_120, 24_960, "Keep under the cut", MarkerKind::Selection),
        ],
    );
    let app = h.state_mut();
    app.run("edit.undo", json!({})).unwrap();
    app.run("window.import_aaf", json!({"path": path})).unwrap();
    analyze(&mut h);
    h.get_by_label("Import").click();
    h.run_steps(3);
    let s = h.state().engine.session();
    assert_eq!(s.markers.len(), 1);
    assert_eq!(s.markers[0].name, "Existing");
    let [track] = s.tracks.as_slice() else { panic!("{}", h.state().ui.status) };
    let [clip] = track.clips() else { panic!("expected one source edit") };
    let source = s.pool.get(clip.source().unwrap()).unwrap();
    assert_eq!(clip.length, 120);
    assert_eq!(source.channel(0).unwrap(), [0.25; 120]);
    std::fs::remove_dir_all(dir).unwrap();
}
