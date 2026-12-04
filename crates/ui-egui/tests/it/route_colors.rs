use egui::{Color32, Rect, Shape, accesskit::Role, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::Route;
use soundcraft_ui_egui::{Services, SoundApp};

fn desktop(app: SoundApp) -> Harness<'static, SoundApp> {
    let mut harness =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1024.0)).build_ui_state(
            |ui, app| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(4);
    harness
}

fn swatches(harness: &Harness<'_, SoundApp>, [r, g, b]: [u8; 3]) -> Vec<Rect> {
    let color = Color32::from_rgb(r, g, b);
    harness
        .output()
        .shapes
        .iter()
        .filter_map(|paint| match &paint.shape {
            Shape::Rect(rect) if rect.fill == color => Some(rect.rect),
            _ => None,
        })
        .collect()
}

#[test]
fn route_colors_follow_bus_identity_in_track_and_send_controls_after_rename_and_reopen() {
    let mut engine = Engine::default();
    for name in ["Rhythm Bus", "Echo Bus"] {
        engine.execute("setup.io", &json!({"action":"create_bus","name":name})).unwrap();
    }
    engine.execute("track.new", &json!({"name":"Drum Capture"})).unwrap();
    engine.execute("track.new", &json!({"name":"Echo Feed"})).unwrap();
    let drum = engine.session().track_by_name("Drum Capture").unwrap().id;
    let echo = engine.session().track_by_name("Echo Feed").unwrap().id;
    engine.execute("track.output", &json!({"track":drum,"output":"Rhythm Bus"})).unwrap();
    engine.execute("mix.send", &json!({"track":echo,"slot":0,"bus":"Echo Bus"})).unwrap();
    let mut app = SoundApp::new(engine, None, Services::default());
    app.run("window.io_setup", json!({"value":true})).unwrap();
    let mut harness = desktop(app);
    let purple = [172, 134, 229];
    let teal = [61, 187, 171];
    for (path, color) in [("Rhythm Bus", "Purple"), ("Echo Bus", "Teal")] {
        harness.get_by_label(&format!("Path Color for {path}")).click();
        harness.run_steps(2);
        harness.get_by_label(color).click();
        harness.run_steps(3);
    }
    let initial = harness.state().engine.session();
    let rhythm = initial.bus_by_name("Rhythm Bus").unwrap().id;
    let echo_bus = initial.bus_by_name("Echo Bus").unwrap().id;
    assert_eq!(soundcraft_model::route_color::for_route(initial, &Route::Bus(rhythm)), Some(purple));
    assert_eq!(soundcraft_model::route_color::for_route(initial, &Route::Bus(echo_bus)), Some(teal));
    harness.state_mut().run("setup.io", json!({"action":"rename_bus","name":"Rhythm Bus","new_name":"Rhythm Group"})).unwrap();
    let (bytes, _) = soundcraft_engine::io::session_bundle(harness.state().engine.session()).unwrap();
    let mut reopened = Engine::default();
    soundcraft_engine::io::open_session_bytes(&mut reopened, "Colored Paths.scraftz", &bytes).unwrap();
    assert_eq!(reopened.session().bus_by_name("Rhythm Group").unwrap().id, rhythm);
    assert_eq!(reopened.session().track(drum).unwrap().mixer.output, Route::Bus(rhythm));
    assert_eq!(reopened.session().track(echo).unwrap().mixer.sends[0].as_ref().unwrap().target, Route::Bus(echo_bus));
    let mut app = SoundApp::new(reopened, None, Services::default());
    app.ui.output_windows.push(drum);
    app.ui.send_windows.push((echo, 0));
    let mut harness = desktop(app);
    let out = harness.get_by_role_and_label(Role::ComboBox, "Output destination for Drum Capture");
    let send = harness.get_by_role_and_label(Role::ComboBox, "Send A destination for Echo Feed");
    assert!(swatches(&harness, purple).iter().any(|rect| rect.width() == 2.0 && out.rect().contains(rect.center())));
    assert!(swatches(&harness, teal).iter().any(|rect| rect.width() == 2.0 && send.rect().contains(rect.center())));
    send.click();
    harness.run_steps(3);
    harness.get_by_role_and_label(Role::Button, "Rhythm Group");
    harness.get_by_role_and_label(Role::Button, "Echo Bus");
    assert!(swatches(&harness, purple).iter().any(|rect| rect.size() == vec2(8.0, 8.0)));
    assert!(swatches(&harness, teal).iter().any(|rect| rect.size() == vec2(8.0, 8.0)));
}

#[test]
fn a_bus_inherits_its_aux_outputs_color_until_an_explicit_bus_color_overrides_it() {
    let mut engine = Engine::default();
    engine.execute("setup.io", &json!({"action":"create_bus","name":"Mapped Bus"})).unwrap();
    engine.execute("track.new", &json!({"name":"Mapped Return","kind":"aux"})).unwrap();
    let track = engine.session().track_by_name("Mapped Return").unwrap().id;
    engine.execute("track.input", &json!({"track":track,"input":"Mapped Bus"})).unwrap();
    engine.execute("track.output", &json!({"track":track,"output":"main"})).unwrap();
    let bus = engine.session().bus_by_name("Mapped Bus").unwrap().id;
    let output = engine.session().outputs[0].name.clone();
    let mut app = SoundApp::new(engine, None, Services::default());
    app.run("window.io_setup", json!({"value":true})).unwrap();
    let mut harness = desktop(app);
    let output_control = format!("Path Color for {output}");
    let bus_control = "Path Color for Mapped Bus";
    let get_color = |harness: &Harness<'_, SoundApp>| soundcraft_model::route_color::for_route(harness.state().engine.session(), &Route::Bus(bus));
    let click = |harness: &mut Harness<'_, SoundApp>, path: &str, color: &str| {
        harness.get_by_label(path).click();
        harness.run_steps(2);
        harness.get_by_label(color).click();
        harness.run_steps(3);
    };
    click(&mut harness, &output_control, "Purple");
    assert_eq!(get_color(&harness), Some([172, 134, 229]));
    assert!(swatches(&harness, [172, 134, 229]).iter().any(|rect| harness.get_by_label(bus_control).rect().contains(rect.center())));
    click(&mut harness, bus_control, "Teal");
    click(&mut harness, &output_control, "Orange");
    assert_eq!(get_color(&harness), Some([61, 187, 171]));
    assert!(swatches(&harness, [61, 187, 171]).iter().any(|rect| harness.get_by_label(bus_control).rect().contains(rect.center())));
    click(&mut harness, bus_control, "Clear Path Color");
    assert_eq!(get_color(&harness), Some([226, 141, 73]));
    assert_eq!(harness.state().engine.session().track(track).unwrap().mixer.input, Route::Bus(bus));
    assert_eq!(harness.state().engine.session().track(track).unwrap().mixer.output, Route::Main);
}
