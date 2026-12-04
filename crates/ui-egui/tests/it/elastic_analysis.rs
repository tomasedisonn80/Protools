use egui::{Event, Modifiers, PointerButton, Rect, pos2, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::{Engine, cmd::elastic_events, edit::place_clip, io};
use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};
use soundcraft_ui_egui::{Services, SoundApp, edit_window, framework};

#[test]
fn the_elastic_analysis_lane_shows_and_removes_detected_events() {
    let mut s = Session::default();
    s.edit.zoom.samples_per_px = 40.0;
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Transients"));
    let mut samples = vec![0.0; 34_000];
    for at in [4700, 17_200] {
        for i in 0..400 {
            samples[at + i] = (i as f32 * 0.73).sin() * 0.7 * (1.0 - i as f32 / 400.0);
        }
    }
    let audio = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![samples] };
    let source = io::add_source(&mut s, "Original clicks", audio, None, FileFormat::Wav);
    let original = Clip::audio(s.new_clip_id(), "Clicks", source, 0, 1000, 30_000);
    place_clip(&mut s, track, original.clone());
    let mut app = SoundApp::new(Engine::new(s), None, Services::default());
    app.run("track.height", json!({"track":track,"height":80})).unwrap();
    let mut h = Harness::builder().with_context_setup(framework::install_headless).with_size(vec2(1500.0, 900.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    h.run_steps(4);
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Track view for Transients").click();
    h.run_steps(2);
    h.get_by_label("Elastic Analysis").click();
    h.run_steps(2);
    assert_eq!(h.state().engine.session().track(track).unwrap().view, "elastic_analysis");
    let menu = |h: &mut Harness<SoundApp>, at, label| {
        let app = h.state();
        let [left, top, right, bottom] = app.edit_layout.timeline;
        let timeline = Rect::from_min_max(pos2(left, top), pos2(right, bottom));
        let [_, top, _, bottom] = app.edit_layout.rows[0].1;
        let pointer = pos2(edit_window::x_of(app.engine.session(), timeline, at), (top + bottom) * 0.5);
        h.event(Event::PointerMoved(pointer));
        for pressed in [true, false] {
            h.event(Event::PointerButton { pos: pointer, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE });
            h.step();
        }
        h.run_steps(2);
        h.get_by_label(label).click();
        h.run_steps(2);
    };
    menu(&mut h, 7500, "Analyze Elastic Events");
    let detected = elastic_events(h.state().engine.session(), &original).unwrap();
    assert_eq!(detected.len(), 2);
    assert!(detected[0].at.abs_diff(5700) < 96);
    assert!(detected[1].at.abs_diff(18_200) < 96);
    menu(&mut h, detected[0].at, "Remove Analysis Event");
    let remaining = elastic_events(h.state().engine.session(), &original).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].at, detected[1].at);
    assert_eq!(h.state().engine.session().find_clip(original.id).unwrap().1, &original);
}
