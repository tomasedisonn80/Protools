use egui::{Role, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::{AutoParam, AutomationPoint, ChannelFormat, TrackKind, surround_automation::SurroundLane};
use soundcraft_ui_egui::{Services, SoundApp};

#[path = "../../../clap-host/tests/fixture_driver.rs"]
mod fixture_driver;

#[test]
fn the_panner_editor_copies_position_from_a_real_hosted_insert_using_explicit_axes() {
    fixture_driver::install_fixture();
    let mut app = SoundApp::new(Engine::default(), None, Services::default());
    let track = app.engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Spatial cue"));
    app.run("mix.insert", json!({"track": track, "slot": 0, "plugin": "clap:org.soundcraft.test.spatial-panner"})).unwrap();
    let path = app.engine.session_mut().track_mut(track).unwrap();
    for (param, value) in [("30", -50.0), ("31", 25.0), ("32", 300.0)] {
        path.lane_mut(&AutoParam::Plugin { slot: 0, param: param.to_owned() }).points = vec![AutomationPoint { at: 0, value }];
    }
    app.ui.plugin_windows.push((track, 0));
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 1000.0)).build_ui_state(
            |ui, app| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(3);
    for (axis, parameter) in [("Left–Right", "Horizontal"), ("Front–Back", "Depth"), ("Height", "Altitude")] {
        if h.query_by_role_and_label(Role::ComboBox, axis).is_none() {
            h.get_by_role_and_label(Role::Button, "Copy Object Position Automation").click();
            h.run_steps(2);
        }
        h.get_by_role_and_label(Role::ComboBox, axis).click();
        h.run_steps(2);
        h.get_by_role_and_label(Role::Button, parameter).click();
        h.run_steps(2);
    }
    if h.query_by_role_and_label(Role::Button, "Copy to Track").is_none() {
        h.get_by_role_and_label(Role::Button, "Copy Object Position Automation").click();
        h.run_steps(2);
    }
    h.get_by_role_and_label(Role::Button, "Copy to Track").click();
    h.run_steps(2);
    let session = h.state().engine.session();
    let path = session.track(track).unwrap();
    let position = SurroundLane::read_position(path, &session.edit, 0);
    assert_eq!([position.x, position.y, position.z], [-0.5, -0.25, 0.75]);
}
