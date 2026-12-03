use egui::accesskit::Role;
use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_ui_egui::{Services, SoundApp, menus};

/// Clip > Loop... opens Clip Looping instead of looping right away, and Loop Until End of Session
/// or Next Clip fills the gap up to the next clip, the last loop cut short to meet it.
#[test]
fn clip_looping_fills_up_to_the_next_clip() {
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    let kick = app.engine.session().track_by_name("Kick").unwrap();
    let (track, clip) = (kick.id, kick.clips()[0].clone());
    let after = kick.clips().iter().filter(|c| c.start >= clip.end()).min_by_key(|c| c.start).unwrap().clone();
    // Trim the next clip's start so the gap is not a whole number of loops.
    let next = after.start + clip.length / 2;
    assert!(next < after.end());
    app.run("edit.trim_clip", json!({"clip": after.id.0, "start": next})).unwrap();
    assert_ne!((next - clip.end()) % clip.length, 0);
    app.run("edit.select", json!({"clips": [clip.id.0]})).unwrap();
    let before = app.engine.session().track(track).unwrap().clips().len();
    menus::invoke_menu(&mut app, "clip.loop", "Clip > Loop...");
    assert_eq!(app.dialogs.open_name(), Some("clip_looping"));
    assert_eq!(app.engine.session().track(track).unwrap().clips().len(), before);

    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
    h.run_steps(3);
    h.get_by_role_and_label(Role::RadioButton, "Loop Until End of Session or Next Clip").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "OK").click();
    h.run_steps(2);

    assert!(h.state().dialogs.open_name().is_none());
    let clips = h.state().engine.session().track(track).unwrap().clips();
    let loops: Vec<_> = clips.iter().filter(|c| c.start >= clip.end() && c.start < next).collect();
    let whole = (next - clip.end()) / clip.length;
    assert_eq!(loops.len() as i64, whole + 1);
    assert!(loops.iter().all(|c| c.loop_id.is_some() && c.loop_id == loops[0].loop_id));
    assert!(loops.windows(2).all(|w| w[0].end() == w[1].start));
    let last = loops.last().unwrap();
    assert_eq!(last.end(), next);
    assert_eq!(last.length, (next - clip.end()) % clip.length);
}

#[test]
fn loop_crossfades_smooth_each_splice_without_moving_the_loop_end_and_undo_in_one_step() {
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};
    use soundcraft_time::Range;

    let mut s = Session::default();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Loop"));
    let rate = s.sample_rate.hz();
    let fade_frames = s.sample_rate.samples(0.001) as usize;
    let pcm: Vec<_> = (0..256).map(|i| if i < 112 { -0.5 } else { 0.75 }).collect();
    let source = soundcraft_engine::io::add_source(
        &mut s,
        "Mismatched endpoints",
        craft_audio::AudioBuffer { sample_rate: rate, channels: vec![pcm.clone()] },
        None,
        FileFormat::Wav,
    );
    let origin = Clip::audio(s.new_clip_id(), "Original", source, 32, 100, 160);
    let next = Clip::audio(s.new_clip_id(), "Next clip", source, 0, 491, 16);
    for clip in [&origin, &next] {
        soundcraft_engine::edit::place_clip(&mut s, track, clip.clone());
    }
    let mut app = SoundApp::new(soundcraft_engine::Engine::new(s), None, Services::default());
    app.run("edit.select", json!({"clips": [origin.id.0]})).unwrap();
    let undo_before = app.engine.undo_history();
    menus::invoke_menu(&mut app, "clip.loop", "Clip > Loop...");

    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
    h.run_steps(3);
    h.get_by_role_and_label(Role::RadioButton, "Loop Until End of Session or Next Clip").click();
    h.get_by_role_and_label(Role::CheckBox, "Enable Crossfade").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::SpinButton, "Crossfade length (ms)").set_value_accesskit(1.0);
    h.get_by_role_and_label(Role::ComboBox, "Crossfade shape").click();
    h.run_steps(2);
    h.get_by_label("Linear").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "OK").click();
    h.run_steps(2);

    let rendered = h.state().engine.session();
    let clips = rendered.track(track).unwrap().clips();
    assert_eq!(clips.iter().map(|c| (c.start, c.length)).collect::<Vec<_>>(), [(100, 160), (260, 160), (420, 71), (491, 16)]);
    let mut loop_origin = clips[0].clone();
    assert!(loop_origin.loop_id.is_some());
    loop_origin.loop_id = None;
    assert_eq!(loop_origin, origin);
    assert_eq!(clips[3], next);
    assert_ne!(clips[1].source(), Some(source));
    assert_eq!(clips[1].source(), clips[2].source());
    assert_eq!(rendered.pool.get(source).unwrap().buffer.channels[0], pcm);

    let frames = soundcraft_mix::render_clips(rendered, track, Range::new(origin.start, next.start));
    let frames = &frames[0];
    assert_eq!(frames.len(), 391);
    for boundary in [160, 320] {
        let transition = &frames[boundary - 1..=boundary + fade_frames];
        assert_eq!(transition[0], 0.75);
        assert_eq!(transition[1], transition[0]);
        assert_eq!(*transition.last().unwrap(), -0.5);
        assert!(transition.windows(2).all(|pair| (pair[1] - pair[0]).abs() < 0.04));
    }
    assert_eq!(h.state().engine.undo_history().len(), undo_before.len() + 1);
    assert!(h.state_mut().engine.undo());
    let restored = h.state().engine.session();
    assert_eq!(restored.track(track).unwrap().clips(), &[origin, next]);
    assert_eq!(restored.pool.get(source).unwrap().buffer.channels[0], pcm);
    assert_eq!(h.state().engine.undo_history(), undo_before);
}
