use egui::{Event, Modifiers, PointerButton, Pos2, Rect, pos2, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::{Engine, cmd::elastic_events, edit::place_clip, io};
use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};
use soundcraft_time::Samples;
use soundcraft_ui_egui::{Services, SoundApp, edit_window, framework};

fn harness() -> (Harness<'static, SoundApp>, Clip) {
    let mut samples = vec![0.0; 34_000];
    for at in [4700, 17_200] {
        for i in 0..400 {
            samples[at + i] = (i as f32 * 0.73).sin() * 0.7 * (1.0 - i as f32 / 400.0);
        }
    }
    harness_with_samples(samples, 30_000)
}

fn harness_with_samples(samples: Vec<f32>, length: Samples) -> (Harness<'static, SoundApp>, Clip) {
    let mut s = Session::default();
    s.edit.zoom.samples_per_px = 40.0;
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Transients"));
    let audio = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![samples] };
    let source = io::add_source(&mut s, "Original clicks", audio, None, FileFormat::Wav);
    let original = Clip::audio(s.new_clip_id(), "Clicks", source, 0, 1000, length);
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
    (h, original)
}

fn point(h: &Harness<SoundApp>, at: Samples) -> Pos2 {
    let app = h.state();
    let [left, top, right, bottom] = app.edit_layout.timeline;
    let timeline = Rect::from_min_max(pos2(left, top), pos2(right, bottom));
    let [_, top, _, bottom] = app.edit_layout.rows[0].1;
    pos2(edit_window::x_of(app.engine.session(), timeline, at), (top + bottom) * 0.5)
}

fn open_menu(h: &mut Harness<SoundApp>, at: Samples) {
    let pointer = point(h, at);
    h.event(Event::PointerMoved(pointer));
    for pressed in [true, false] {
        h.event(Event::PointerButton { pos: pointer, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE });
        h.step();
    }
    h.run_steps(2);
}

fn menu(h: &mut Harness<SoundApp>, at: Samples, label: &str) {
    open_menu(h, at);
    h.get_by_label(label).click();
    h.run_steps(2);
}

#[test]
fn the_elastic_analysis_lane_shows_and_removes_detected_events() {
    let (mut h, original) = harness();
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

#[test]
fn the_analysis_context_menu_applies_a_confidence_threshold() {
    let mut samples = vec![0.0; 50_000];
    let mut noise = 0x1234_5678_u32;
    for (at, peak) in [(4800, 0.8), (19_200, 0.015), (35_700, 0.8)] {
        for i in 0..560 {
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            samples[at + i] = (noise as i32 as f32 / i32::MAX as f32) * peak * (1.0 - i as f32 / 560.0);
        }
    }
    let (mut h, clip) = harness_with_samples(samples, 50_000);
    menu(&mut h, 7500, "Analyze Elastic Events");
    let events = elastic_events(h.state().engine.session(), &clip).unwrap();
    assert_eq!(events.len(), 3);
    open_menu(&mut h, 7500);
    h.get_by_label("Event Confidence").click();
    h.run_steps(2);
    h.get_by_label("At Least 60%").click();
    h.run_steps(2);
    let s = h.state().engine.session();
    assert_eq!(soundcraft_engine::cmd::elastic_event_threshold(s, &clip), Some(0.6));
    assert_eq!(elastic_events(s, &clip).unwrap().iter().map(|event| event.source).collect::<Vec<_>>(), [events[0].source, events[2].source]);
    assert_eq!(s.find_clip(clip.id).unwrap().1, &clip);
}

#[test]
fn dragging_an_analysis_event_changes_one_source_position_and_undo_restores_it() {
    let (mut h, clip) = harness();
    menu(&mut h, 7500, "Analyze Elastic Events");
    h.state_mut().run("edit.tool", json!({"tool":"grabber"})).unwrap();
    h.run_steps(2);
    let before = h.state().engine.session_arc();
    let original = elastic_events(&before, &clip).unwrap();
    drag_event(&mut h, original[0].at, 7200);
    let s = h.state().engine.session();
    let moved = elastic_events(s, &clip).unwrap();
    assert_eq!((moved[0].source, moved[0].at), (6200, 7200));
    assert_eq!(moved[0].confidence, original[0].confidence);
    assert_eq!(moved[1].source, original[1].source);
    assert_eq!(s.find_clip(clip.id).unwrap().1, &clip);
    assert!(h.state_mut().engine.undo());
    assert_eq!(h.state().engine.session(), before.as_ref());
}

fn drag_event(h: &mut Harness<SoundApp>, from: Samples, to: Samples) {
    drag_with_modifiers(h, from, to, Modifiers::NONE);
}

fn drag_with_modifiers(h: &mut Harness<SoundApp>, from: Samples, to: Samples, modifiers: Modifiers) {
    h.event(Event::ModifiersChanged(modifiers));
    let before = h.state().engine.session_arc();
    let from = point(h, from);
    let to = point(h, to);
    h.event(Event::PointerMoved(from));
    h.step();
    h.event(Event::PointerButton { pos: from, button: PointerButton::Primary, pressed: true, modifiers });
    h.step();
    h.event(Event::PointerMoved(from.lerp(to, 0.5)));
    h.step();
    h.event(Event::PointerMoved(to));
    h.step();
    assert_eq!(h.state().engine.session(), before.as_ref());
    h.event(Event::PointerButton { pos: to, button: PointerButton::Primary, pressed: false, modifiers });
    h.run_steps(3);
    h.event(Event::ModifiersChanged(Modifiers::NONE));
}

#[test]
fn dragging_an_interior_warp_anchor_keeps_the_surrounding_anchors_fixed() {
    let (mut h, clip) = harness();
    h.state_mut().run("edit.tool", json!({"tool":"grabber"})).unwrap();
    h.state_mut().run("clip.warp_anchors", json!({"clip":clip.id,"anchors":[2000,4700,12_000]})).unwrap();
    h.run_steps(2);
    let before = h.state().engine.session_arc();
    drag_event(&mut h, 5700, 8300);
    let s = h.state().engine.session();
    let current = s.find_clip(clip.id).unwrap().1;
    let map = soundcraft_engine::cmd::warp_map(s, current).unwrap();
    assert_eq!(map.anchors.iter().map(|pin| pin.target).collect::<Vec<_>>(), [3000, 8300, 13_000]);
    assert!(map.timing_edited);
    assert_eq!(current.range(), clip.range());
    assert!(h.state_mut().engine.undo());
    assert_eq!(h.state().engine.session(), before.as_ref());
}

#[test]
fn an_analysis_event_can_be_promoted_and_dragged_as_a_warp_anchor() {
    let (mut h, clip) = harness();
    menu(&mut h, 7500, "Analyze Elastic Events");
    h.state_mut().run("edit.tool", json!({"tool":"grabber"})).unwrap();
    h.state_mut().run("clip.warp_anchors", json!({"clip":clip.id,"anchors":[12_000]})).unwrap();
    let before = h.state().engine.session_arc();
    let detected = elastic_events(&before, &clip).unwrap();
    menu(&mut h, detected[0].at, "Promote to Warp Anchor");
    let promoted = h.state().engine.session_arc();
    let map = soundcraft_engine::cmd::warp_map(&promoted, &clip).unwrap();
    assert_eq!(map.anchors.iter().map(|pin| pin.source).collect::<Vec<_>>(), [detected[0].source, 12_000]);

    drag_event(&mut h, detected[0].at, 7500);
    let s = h.state().engine.session();
    let current = s.find_clip(clip.id).unwrap().1;
    let map = soundcraft_engine::cmd::warp_map(s, current).unwrap();
    assert_eq!(map.anchors[0].target, 7500);
    assert!(map.timing_edited);
    let after = elastic_events(s, current).unwrap();
    assert_eq!(after[0].source, detected[0].source);
    assert_eq!((after[1].source, after[1].at), (detected[1].source, detected[1].at));
    assert!(h.state_mut().engine.undo());
    assert_eq!(h.state().engine.session(), promoted.as_ref());
    assert!(h.state_mut().engine.undo());
    assert_eq!(h.state().engine.session(), before.as_ref());
}

#[test]
fn alt_dragging_an_event_warps_only_the_selected_time_range() {
    let (mut h, clip) = harness();
    menu(&mut h, 7500, "Analyze Elastic Events");
    let track = h.state().engine.session().find_clip(clip.id).unwrap().0;
    h.state_mut().run("edit.tool", json!({"tool":"grabber"})).unwrap();
    h.state_mut().run("edit.select", json!({"track":track,"start":3500,"end":10_000})).unwrap();
    h.run_steps(2);
    let before = h.state().engine.session_arc();
    let detected = elastic_events(&before, &clip).unwrap();
    drag_with_modifiers(&mut h, detected[0].at, 7500, Modifiers::ALT);
    let s = h.state().engine.session();
    let current = s.find_clip(clip.id).unwrap().1;
    let map = soundcraft_engine::cmd::warp_map(s, current).unwrap();
    assert_eq!(map.anchors.iter().map(|pin| pin.target).collect::<Vec<_>>(), [3500, 7500, 10_000]);
    assert_eq!(elastic_events(s, current).unwrap()[1].at, detected[1].at);
    assert_eq!(s.edit.selection, before.edit.selection);
    assert!(h.state_mut().engine.undo());
    assert_eq!(h.state().engine.session(), before.as_ref());
}

#[test]
fn elastic_properties_can_follow_a_tempo_change_entered_in_the_conductor_dialog() {
    use egui::accesskit::Role;

    let (mut h, clip) = harness_with_samples(vec![0.0; 98_000], 96_000);
    let track = h.state().engine.session().find_clip(clip.id).unwrap().0;
    let app = h.state_mut();
    app.run("track.timebase", json!({"track":track,"ticks":true})).unwrap();
    app.run("track.elastic", json!({"track":track,"algorithm":"varispeed"})).unwrap();
    app.run("clip.warp_anchors", json!({"clip":clip.id,"anchors":[23_000,47_000,71_000]})).unwrap();
    app.run("edit.select", json!({"clips":[clip.id]})).unwrap();
    soundcraft_ui_egui::menus::invoke_menu(app, "clip.elastic_properties", "Clip > Elastic Properties");
    h.run_steps(3);
    h.get_by_role_and_label(Role::CheckBox, "Follow Session Tempo").click();
    h.run_steps(3);
    let before = h.state().engine.session_arc();
    assert!(soundcraft_engine::cmd::warp_map(&before, &clip).unwrap().follows_session_tempo);

    h.state_mut().dialogs.open_tempo_change(&before, 36_000);
    h.run_steps(3);
    let title = "Tempo Change (BPM)";
    h.get_by_role_and_label(Role::Window, title).get_by_role_and_label(Role::SpinButton, "Tempo (BPM)").set_value_accesskit(60.0);
    h.run_steps(2);
    h.get_by_role_and_label(Role::Window, title).get_by_role_and_label(Role::Button, "OK").click();
    h.run_steps(3);
    let s = h.state().engine.session();
    let current = s.find_clip(clip.id).unwrap().1;
    let map = soundcraft_engine::cmd::warp_map(s, current).unwrap();
    for (source, target) in [(23_000, 24_000), (35_000, 36_000), (47_000, 60_000), (71_000, 108_000)] {
        assert!(map.anchors.iter().any(|pin| pin.source == source && pin.target == target));
    }
    assert!(h.state_mut().engine.undo());
    assert_eq!(h.state().engine.session(), before.as_ref());
}

#[test]
fn the_elastic_track_menu_switches_between_realtime_and_rendered_sources() {
    let (mut h, clip) = harness_with_samples(vec![0.4; 32_000], 26_000);
    let track = h.state().engine.session().find_clip(clip.id).unwrap().0;
    let app = h.state_mut();
    app.run("track.height", json!({"track":track,"height":112})).unwrap();
    app.run("track.elastic", json!({"track":track,"algorithm":"polyphonic"})).unwrap();
    h.run_steps(3);
    let menu = |h: &mut Harness<SoundApp>, mode| {
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Elastic Audio for Transients").click();
        h.run_steps(2);
        h.get_by_label(mode).click();
        h.run_steps(2);
    };
    menu(&mut h, "Real-Time");
    assert!(soundcraft_model::elastic_playback::realtime(h.state().engine.session(), track));
    h.state_mut().run("clip.elastic_properties", json!({"clip":clip.id,"ratio":1.5})).unwrap();
    let live = h.state().engine.session_arc();
    assert_eq!(live.find_clip(clip.id).unwrap().1.source(), clip.source());
    menu(&mut h, "Rendered");
    let printed = h.state().engine.session();
    let updated = printed.find_clip(clip.id).unwrap().1;
    assert_eq!(updated.length, 39_000);
    assert_ne!(updated.source(), clip.source());
    assert!(!soundcraft_model::elastic_playback::realtime(printed, track));
    assert!(h.state_mut().engine.undo());
    assert_eq!(h.state().engine.session(), live.as_ref());
}
