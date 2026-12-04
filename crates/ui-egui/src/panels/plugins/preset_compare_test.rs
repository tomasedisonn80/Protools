use super::*;
use egui_kittest::{Harness, kittest::Queryable};
use soundcraft_model::{ChannelFormat, Clip, Session, SourceAudio, SourceId, TrackKind};
use soundcraft_time::Range;
use std::sync::Arc;

#[test]
fn recalled_and_working_presets_alternate_native_pcm_without_changing_undo_history() {
    let _palette = crate::theme::lock_test_palette();
    let mut session = Session::default();
    let range = Range::new(0, 16_000);
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Compare source"));
    let source = SourceId(90);
    session.pool.insert(
        source,
        Arc::new(SourceAudio::new(craft_audio::AudioBuffer { sample_rate: session.sample_rate.hz(), channels: vec![vec![0.2; 16_000]] })),
    );
    let clip = Clip::audio(session.new_clip_id(), "Generated signal", source, 0, 0, range.len());
    session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
    let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, crate::Services::default());
    let set = |app: &mut SoundApp, db: f32| {
        app.run("mix.insert_param", json!({"track": track, "slot": 0, "param": "gain", "value": db})).unwrap();
    };
    let save = |app: &mut SoundApp, name| {
        app.run("mix.session_preset_save", json!({"track": track, "slot": 0, "name": name})).unwrap();
    };
    let load = |app: &mut SoundApp, name| {
        app.run("mix.session_preset_load", json!({"track": track, "slot": 0, "name": name})).unwrap();
    };
    let render = |app: &SoundApp| soundcraft_mix::render_range(&app.playback_session(), range, 128);
    app.run("mix.insert", json!({"track": track, "slot": 0, "plugin": "gain"})).unwrap();
    set(&mut app, -12.0);
    save(&mut app, "Original");
    set(&mut app, -3.0);
    save(&mut app, "Next preset");
    load(&mut app, "Original");
    let original = render(&app);
    set(&mut app, -24.0);
    let working = render(&app);
    assert!(original[0][14_000] > working[0][14_000] * 3.0);
    let history = app.engine.undo_history();
    let persisted = app.engine.session_arc();
    let revision = app.engine.revision;
    app.ui.plugin_windows = vec![(track, 0)];

    let mut h = Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(vec2(1300.0, 720.0))
        .build_ui_state(|ui, app: &mut SoundApp| plugin_windows(app, ui.ctx()), app);
    h.run_steps(4);
    for expected in [&original, &working, &original, &working] {
        h.get_by_label("Compare Preset").click();
        h.run_steps(2);
        assert_eq!(&render(h.state()), expected);
        assert_eq!(h.state().engine.undo_history(), history);
        assert_eq!(h.state().engine.revision, revision);
        assert!(Arc::ptr_eq(&h.state().engine.session_arc(), &persisted));
    }

    h.get_by_label("Compare Preset").click();
    h.run_steps(2);
    load(h.state_mut(), "Next preset");
    assert!(!h.state().preset_is_auditioning(track, 0));
    let next_original = render(h.state());
    assert!(next_original[0][14_000] > original[0][14_000] * 2.0);
    set(h.state_mut(), -30.0);
    h.run_steps(2);
    h.get_by_label("Compare Preset").click();
    h.run_steps(2);
    assert_eq!(render(h.state()), next_original);
    h.state_mut().ui.plugin_windows.clear();
    h.run_steps(2);
    assert!(!h.state().preset_is_auditioning(track, 0));
}

#[test]
fn timed_preset_browser_previews_real_pcm_and_commits_only_the_chosen_preset() {
    use std::time::Duration;

    let _palette = crate::theme::lock_test_palette();
    let mut session = Session::default();
    let range = Range::new(0, 16_000);
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Audition source"));
    let source = SourceId(91);
    let rate = session.sample_rate.hz();
    let samples = (0..range.len()).map(|sample| 0.25 * (std::f32::consts::TAU * 440.0 * sample as f32 / rate as f32).sin()).collect();
    session.pool.insert(source, Arc::new(SourceAudio::new(craft_audio::AudioBuffer { sample_rate: rate, channels: vec![samples] })));
    let clip = Clip::audio(session.new_clip_id(), "Generated sine", source, 0, 0, range.len());
    session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
    let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, crate::Services::default());
    app.run("mix.insert", json!({"track": track, "slot": 0, "plugin": "gain"})).unwrap();
    let set = |app: &mut SoundApp, db: f32| {
        app.run("mix.insert_param", json!({"track": track, "slot": 0, "param": "gain", "value": db})).unwrap();
    };
    for (name, db) in [("Quiet", -18.0), ("Strong", -3.0)] {
        set(&mut app, db);
        app.run("mix.session_preset_save", json!({"track": track, "slot": 0, "name": name})).unwrap();
    }
    set(&mut app, -9.0);
    let render = |app: &SoundApp| soundcraft_mix::render_range(&app.playback_session(), range, 128);
    let peak = |pcm: &[Vec<f32>]| pcm[0][12_000..15_000].iter().map(|sample| sample.abs()).fold(0.0f32, f32::max);
    let working = render(&app);
    let history = app.engine.undo_history();
    let persisted = app.engine.session_arc();
    let revision = app.engine.revision;
    app.ui.plugin_windows = vec![(track, 0)];
    app.advance_test_clock(Duration::ZERO);

    let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1300.0, 720.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(ui.ctx());
            plugin_windows(app, ui.ctx());
        },
        app,
    );
    h.run_steps(4);
    h.get_by_label("Presets v").click();
    h.run_steps(2);
    h.get_by_label("Audition Presets").click();
    h.run_steps(2);
    let quiet = render(h.state());
    assert!(peak(&quiet) < peak(&working) * 0.5);
    h.state_mut().advance_test_clock(Duration::from_secs(1));
    h.run_steps(2);
    assert_eq!(render(h.state()), quiet);
    h.state_mut().advance_test_clock(Duration::from_secs(2));
    h.run_steps(2);
    let strong = render(h.state());
    assert!(peak(&strong) > peak(&working) * 1.8);
    h.get_by_label("Auditioning Strong");
    assert_eq!(h.state().engine.undo_history(), history);
    assert_eq!(h.state().engine.revision, revision);
    assert!(Arc::ptr_eq(&h.state().engine.session_arc(), &persisted));

    h.get_by_label("Use Auditioned Preset").click();
    h.run_steps(2);
    let insert = h.state().engine.session().track(track).unwrap().mixer.inserts[0].as_ref().unwrap();
    assert_eq!(insert.preset, "Strong");
    assert_eq!(h.state().engine.undo_history().len(), history.len() + 1);
    assert_eq!(render(h.state()), strong);
    h.state_mut().advance_test_clock(Duration::from_secs(5));
    h.run_steps(2);
    assert_eq!(render(h.state()), strong);
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(render(h.state()), working);

    h.state_mut().run("ui.preset_cycle_start", json!({"track": track, "slot": 0})).unwrap();
    h.run_steps(2);
    assert_eq!(render(h.state()), quiet);
    let history = h.state().engine.undo_history();
    h.get_by_label("Cancel Preset Audition").click();
    h.run_steps(2);
    assert_eq!(h.state().engine.undo_history(), history);
    assert_eq!(render(h.state()), working);
}
