use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::AutoParam;
use soundcraft_ui_egui::{Services, SoundApp};

#[test]
fn aaf_import_option_preserves_editable_track_volume_and_its_rendered_ramp() {
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-AAF-Volume").unwrap();
    let file = dir.join("Ramp.aaf");
    let fixture = include_bytes!("../../../engine/tests/fixtures/synthetic-track-volume.aaf");
    std::fs::write(&file, fixture).unwrap();
    let mut rendered = Vec::new();
    for enabled in [false, true] {
        let mut app = SoundApp::new(Engine::default(), None, Services::default());
        app.run("window.import_aaf", json!({"path": file})).unwrap();
        let mut h =
            Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 980.0)).build_ui_state(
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
        let state = h.state().aaf_import.inspect();
        assert_eq!(state["preview"]["volume_tracks"], 1, "{state}");
        if enabled {
            h.get_by_label("Import Volume Automation").click();
            h.run();
        }
        h.get_by_label("Import").click();
        h.run_steps(3);
        let app = h.state_mut();
        let session = app.engine.session();
        let [track] = session.tracks.as_slice() else { panic!("{}", app.ui.status) };
        let track_id = track.id;
        let [clip] = track.clips() else { panic!("expected one clip") };
        assert_eq!((clip.start, clip.source_offset(), clip.length), (1200, 480, 24000));
        let lane = track.lane(&AutoParam::Volume);
        assert_eq!(lane.is_some(), enabled);
        if let Some(lane) = lane {
            assert_eq!(lane.points.first().unwrap().at, 0);
            assert_eq!(lane.points.last().unwrap().at, 25_200);
            let midpoint = 10.0f32.powf(lane.value_at(12_600, 0.0) / 20.0);
            assert!((midpoint - 0.625).abs() < 0.002);
        }
        let bounce = dir.join(format!("ramp-{enabled}.wav"));
        app.run("file.bounce_mix", json!({"path": bounce, "start": 0, "end": 25_200, "bit_depth": "32f"})).unwrap();
        let bytes = std::fs::read(bounce).unwrap();
        let (_, audio) = craft_audio::decode(&bytes, None).unwrap();
        rendered.push(audio.channels[0].clone());
        if enabled {
            app.run("automation.set_point", json!({"track": track_id, "param": "volume", "at": 12_600, "value": -18.0})).unwrap();
            let lane = app.engine.session().track(track_id).unwrap().lane(&AutoParam::Volume).unwrap();
            assert_eq!(lane.value_at(12_600, 0.0), -18.0);
        }
    }
    for at in [2400, 7200, 12600, 18000, 24000] {
        let actual = rendered[1][at] / rendered[0][at];
        let expected = 0.25 + 0.75 * at as f32 / 25_200.0;
        assert!((actual - expected).abs() < 0.004, "sample {at}: {actual} != {expected}");
    }
    assert_eq!(std::fs::read(file).unwrap(), fixture);
    std::fs::remove_dir_all(dir).unwrap();
}
