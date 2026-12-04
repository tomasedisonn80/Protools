use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::FadeShape;
use soundcraft_time::{GridValue, Range};
use soundcraft_ui_egui::{Services, SoundApp};

#[test]
fn aaf_imported_dissolve_is_audible_and_its_boundary_can_be_nudged_and_undone() {
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-AAF-Dissolve").unwrap();
    let file = dir.join("Dissolve.aaf");
    let fixture = include_bytes!("../../../engine/tests/fixtures/synthetic-audio-dissolve.aaf");
    std::fs::write(&file, fixture).unwrap();
    let mut app = SoundApp::new(Engine::default(), None, Services::default());
    app.run("window.import_aaf", json!({"path": file})).unwrap();
    let mut h = Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 980.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        app,
    );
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
    let analysis = h.state().aaf_import.inspect();
    assert_eq!(analysis["preview"]["plan"]["tracks"][0]["crossfades"], json!([1]), "{analysis}");
    h.get_by_label("Import").click();
    h.run_steps(3);
    let app = h.state_mut();
    let track = &app.engine.session().tracks[0];
    let id = track.id;
    let [left, right] = track.clips() else { panic!("expected two overlapping audio edits") };
    assert_eq!((left.start, left.source_offset(), left.end()), (600, 480, 7800));
    assert_eq!((right.start, right.source_offset(), right.end()), (5400, 960, 12600));
    assert_eq!((left.fade_out.len, right.fade_in.len), (2400, 2400));
    assert_eq!(left.fade_out.shape, FadeShape::Linear);
    assert_eq!(right.fade_in.shape, FadeShape::Linear);

    let target = dir.join("Dissolve.wav");
    app.run("file.bounce_mix", json!({"path":target, "start":0, "end":12600, "bit_depth":"32f"})).unwrap();
    let (_, audio) = craft_audio::decode(&std::fs::read(target).unwrap(), Some("wav")).unwrap();
    assert_eq!(audio.frames(), 12600);
    let ch = &audio.channels[0];
    assert!(ch[4000] > ch[6600] && ch[6600] > ch[10000]);
    assert!((ch[6600] / ch[4000] - 0.75).abs() < 0.001);

    let selected = &mut app.engine.session_mut().edit;
    selected.selected_tracks = vec![id];
    selected.selected_clips.clear();
    selected.nudge = GridValue::Seconds(0.01);
    selected.selection = Range::new(5400, 7800);
    app.run("edit.nudge", json!({"direction": 1})).unwrap();
    let changed = app.engine.session().track(id).unwrap().clips();
    assert_eq!(changed[1].start, 5880);
    assert_eq!((changed[0].fade_out.len, changed[1].fade_in.len), (2400, 2400));
    assert!(app.engine.undo());
    let restored = app.engine.session().track(id).unwrap().clips();
    assert_eq!((restored[1].start, restored[0].end()), (5400, 7800));
    assert_eq!(std::fs::read(file).unwrap(), fixture);
    std::fs::remove_dir_all(dir).unwrap();
}
