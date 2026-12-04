use egui::{Role, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::{Engine, edit, io};
use soundcraft_model::{ChannelFormat, Clip, FileFormat, Route, TrackKind};
use soundcraft_time::Range;
use soundcraft_ui_egui::{Services, SoundApp};

#[test]
fn io_setup_lists_numbered_ambisonic_components_in_the_rendered_channel_order() {
    let mut app = SoundApp::new(Engine::default(), None, Services::default());
    for (order, name) in [(1, "Mobile sphere"), (2, "Room sphere")] {
        let format = ChannelFormat::Ambisonics(order);
        app.run("setup.io", json!({"action":"create_bus","name":name,"format":format.label()})).unwrap();
        let session = app.engine.session_mut();
        let bus = session.bus_by_name(name).unwrap().id;
        let track = session.add_track(TrackKind::Audio, format, Some(name));
        session.track_mut(track).unwrap().mixer.output = Route::Bus(bus);
        let mut channels = vec![vec![0.0; 512]; format.channels()];
        channels.first_mut().unwrap()[90] = 0.25;
        channels.last_mut().unwrap()[140] = -0.5;
        let source =
            io::add_source(session, name, craft_audio::AudioBuffer { sample_rate: 48_000, channels: channels.clone() }, None, FileFormat::Wav);
        let id = session.new_clip_id();
        edit::place_clip(session, track, Clip::audio(id, name, source, 0, 0, 512));
        assert_eq!(soundcraft_mix::render_bus(session, bus, Range::new(0, 512), 64), channels);
        let report = app.run("setup.io", json!({})).unwrap();
        let path = report["busses"].as_array().unwrap().iter().find(|path| path["name"] == name).unwrap();
        let labels = (0..format.channels()).map(|i| format!("ACN {i}")).collect::<Vec<_>>();
        assert_eq!(path["ambisonic_components"], json!(labels));
    }
    app.run("window.io_setup", json!({})).unwrap();
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 1000.0)).build_ui_state(
            |ui, app| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    for (name, count) in [("Mobile sphere", 4), ("Room sphere", 9)] {
        h.get_by_role_and_label(Role::Button, &format!("Ambisonic components for {name}")).click();
        h.run_steps(3);
        for index in 0..count {
            h.get_by_label(&format!("ACN {index}"));
        }
        assert!(h.query_by_label(&format!("ACN {count}")).is_none());
        egui::Popup::close_all(&h.ctx);
        h.run_steps(2);
    }
}
