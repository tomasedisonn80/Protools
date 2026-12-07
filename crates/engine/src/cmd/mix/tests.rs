use super::*;
use craft_audio::AudioBuffer;
use soundcraft_model::{ChannelFormat, Clip, SourceAudio, SourceId, TrackKind};
use soundcraft_time::Range;
use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn console_placement_saves_and_reopens_as_a_per_track_setting() {
    let mut e = Engine::default();
    let a = e.execute("track.new", &json!({"name": "Post"})).unwrap()["tracks"][0].clone();
    let b = e.execute("track.new", &json!({"name": "Pre"})).unwrap()["tracks"][0].clone();
    let command = "mix.console_placement";
    assert_eq!(e.execute(command, &json!({"track": a})).unwrap()["position"], "pre");
    e.execute(command, &json!({"track": a, "position": "post"})).unwrap();
    assert!(e.execute(command, &json!({"track": a, "position": "input"})).is_err());
    assert_eq!(e.execute(command, &json!({"track": a})).unwrap()["position"], "post");
    assert_eq!(e.execute(command, &json!({"track": b})).unwrap()["position"], "pre");

    let dir = std::env::temp_dir().join(format!("sc-console-placement-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Placement.scraft");
    e.execute("session.save_as", &json!({"path": path, "replace": true})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path": path})).unwrap();
    assert_eq!(reopened.execute(command, &json!({"track": a})).unwrap()["position"], "post");
    assert_eq!(reopened.execute(command, &json!({"track": b})).unwrap()["position"], "pre");
    reopened.execute("setup.reset_edit_state", &json!({})).unwrap();
    assert_eq!(reopened.execute(command, &json!({"track": a})).unwrap()["position"], "post");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn console_track_bypass_survives_global_bypass_and_edit_settings_reset() {
    let mut e = Engine::default();
    let track = e.execute("track.new", &json!({"name": "Bypassed"})).unwrap()["tracks"][0].clone();
    let global = "mix.console_coloration";
    let local = "mix.console_track_bypass";
    let configured = json!({"enabled": true, "bypass": false, "drive": 82.0, "tone": 37.0, "character": "firm"});
    e.execute(global, &configured).unwrap();
    e.execute(local, &json!({"track": track, "bypass": true})).unwrap();
    for _ in 0..2 {
        e.execute(global, &json!({"bypass": true})).unwrap();
        assert_eq!(e.execute(local, &json!({"track": track})).unwrap()["bypass"], true);
        assert_eq!(e.execute(global, &json!({"bypass": false})).unwrap(), configured);
        assert_eq!(e.execute(local, &json!({"track": track})).unwrap()["bypass"], true);
    }
    e.execute("setup.reset_edit_state", &json!({})).unwrap();
    assert_eq!(e.execute(local, &json!({"track": track})).unwrap()["bypass"], true);
    assert_eq!(e.execute(global, &json!({})).unwrap(), configured);
}

#[test]
fn console_commands_store_sessions_settings_and_reject_invalid_updates_atomically() {
    let mut e = Engine::default();
    let command = "mix.console_coloration";
    assert_eq!(e.execute(command, &json!({})).unwrap(), json!({"enabled": false, "bypass": false, "drive": 0.0, "tone": 0.0, "character": "soft"}));
    let settings = json!({"enabled": true, "bypass": false, "drive": 37.5, "tone": -40.0, "character": "firm"});
    assert_eq!(e.execute(command, &settings).unwrap(), settings);
    assert!(e.execute(command, &json!({"enabled": false, "bypass": false, "drive": 101})).is_err());
    assert_eq!(e.execute(command, &json!({})).unwrap(), settings);
    assert!(e.execute(command, &json!({"drive": 11, "tone": -101})).is_err());
    assert_eq!(e.execute(command, &json!({})).unwrap(), settings);

    let serialized = e.session().to_json().unwrap();
    let mut reopened = Engine::new(soundcraft_model::Session::from_json(&serialized).unwrap());
    assert_eq!(reopened.execute(command, &json!({})).unwrap(), settings);
    reopened.execute("setup.reset_edit_state", &json!({})).unwrap();
    assert_eq!(reopened.execute(command, &json!({})).unwrap(), settings);
    reopened.execute("options.analog_saturation", &json!({"value": false})).unwrap();
    assert_eq!(
        reopened.execute(command, &json!({})).unwrap(),
        json!({"enabled": false, "bypass": false, "drive": 37.5, "tone": -40.0, "character": "firm"})
    );
}

#[test]
fn disarm_can_release_only_the_stopped_tracks_input_monitor() {
    let (mut engine, track) = tone_session(&[]);
    let other = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Other"));
    engine.execute("mix.input_monitor", &json!({"track": other.0, "value": true})).unwrap();
    for (option, playing, expected) in [(false, false, true), (true, true, true), (true, false, false)] {
        engine.transport.playing = playing;
        engine.execute("mix.record_arm", &json!({"track": track.0, "value": true})).unwrap();
        engine.execute("mix.input_monitor", &json!({"track": track.0, "value": true})).unwrap();
        engine.execute("mix.record_arm", &json!({"track": track.0, "value": false, "release_input_on_disarm": option})).unwrap();
        let mixer = &engine.session().track(track).unwrap().mixer;
        assert!(!mixer.record_arm);
        assert_eq!(mixer.input_monitor, expected);
        assert!(engine.session().track(other).unwrap().mixer.input_monitor);
    }
}

fn rms_db(before: &[f32], after: &[f32]) -> f32 {
    let energy = |xs: &[f32]| xs.iter().map(|x| x * x).sum::<f32>() / xs.len().max(1) as f32;
    10.0 * (energy(after).max(1e-20) / energy(before).max(1e-20)).log10()
}

fn tone_session(points: &[(i64, f32)]) -> (Engine, TrackId) {
    let mut s = Session::default();
    let n = 8192;
    let tone: Vec<f32> = (0..n).map(|i| (i as f32 * 0.07).sin() * 0.25).collect();
    s.pool.insert(SourceId(910), Arc::new(SourceAudio::new(AudioBuffer { sample_rate: 48_000, channels: vec![tone] })));
    let t = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Tone"));
    let id = s.new_clip_id();
    s.track_mut(t).unwrap().playlist_mut().unwrap().clips.push(Clip::audio(id, "tone", SourceId(910), 0, 0, n));
    s.track_mut(t).unwrap().mixer.volume_db = -3.0;
    for &(at, value) in points {
        s.track_mut(t).unwrap().lane_mut(&AutoParam::Volume).set_point(at, value);
    }
    s.edit.selected_tracks = vec![t];
    s.edit.selection = Range::new(2048, 6144);
    (Engine::new(s), t)
}

fn rendered(s: &Session) -> Vec<f32> {
    soundcraft_mix::render_range(s, Range::new(0, 8192), 1024).into_iter().next().unwrap_or_default()
}

fn convert(e: &mut Engine, t: TrackId, start: i64, end: i64) {
    e.session_mut().edit.selection = Range::new(start, end);
    e.execute("automation.volume_to_clip_gain", &json!({"track": t.0, "start": start, "end": end})).unwrap();
}

#[test]
fn partial_volume_to_clip_gain_keeps_each_region() {
    let points = [(0, -6.0), (2048, -6.0), (4096, -6.0), (6144, -6.0), (8192, -6.0)];
    let (mut e, t) = tone_session(&points);
    let before = rendered(e.session());
    convert(&mut e, t, 2048, 6144);
    let after = rendered(e.session());
    for (start, end) in [(0, 2048), (2048, 6144), (6144, 8192)] {
        let delta = rms_db(&before[start..end], &after[start..end]);
        assert!(delta.abs() < 0.02, "constant {start}..{end} changed by {delta} dB");
    }
    let tr = e.session().track(t).unwrap();
    assert!((tr.mixer.volume_db + 3.0).abs() < 1e-5);
    let lane = tr.lane(&AutoParam::Volume).unwrap();
    assert!((lane.value_at(100, 0.0) + 6.0).abs() < 1e-3);
    assert!((lane.value_at(3000, 0.0) + 3.0).abs() < 1e-3);
    assert!((lane.value_at(7000, 0.0) + 6.0).abs() < 1e-3);

    let (mut e, t) = tone_session(&[]);
    let before = rendered(e.session());
    convert(&mut e, t, 2048, 6144);
    let after = rendered(e.session());
    let diff = before.iter().zip(&after).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
    assert!(diff < 1e-5, "no lane changed a sample by {diff}");

    let (mut e, t) = tone_session(&points);
    let before = rendered(e.session());
    convert(&mut e, t, 0, 8193);
    let after = rendered(e.session());
    let diff = before.iter().zip(&after).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
    assert!(diff < 1e-4, "full selection changed a sample by {diff}");
    assert!(e.session().track(t).unwrap().lane(&AutoParam::Volume).is_none_or(|l| l.points.is_empty()));

    for points in
        [[(0, -12.0), (2048, -9.0), (4096, -6.0), (6144, -3.0), (8192, 0.0)], [(0, -12.0), (2048, -6.0), (4096, -12.0), (6144, -6.0), (8192, -12.0)]]
    {
        let (mut e, t) = tone_session(&points);
        let before = rendered(e.session());
        convert(&mut e, t, 2048, 6144);
        let after = rendered(e.session());
        for (start, end) in [(0, 2048), (6144, 8192)] {
            let delta = rms_db(&before[start..end], &after[start..end]);
            assert!(delta.abs() < 0.02, "outside {start}..{end} changed by {delta} dB for {points:?}");
        }
        let delta = rms_db(&before[2048..6144], &after[2048..6144]);
        assert!(delta.abs() < 0.15, "inside changed by {delta} dB for {points:?}");
    }
}

#[test]
fn lane_points_all_inside_the_selection_keep_the_outside_level() {
    let (mut e, t) = tone_session(&[(2048, -9.0), (6143, -9.0)]);
    let before = rendered(e.session());
    convert(&mut e, t, 2048, 6144);
    let after = rendered(e.session());
    for (start, end) in [(0, 2000), (2048, 6144), (6200, 8192)] {
        let delta = rms_db(&before[start..end], &after[start..end]);
        assert!(delta.abs() < 0.05, "{start}..{end} changed by {delta} dB");
    }
}

#[test]
fn set_point_from_drops_the_points_in_between() {
    let (mut e, t) = tone_session(&[(100, -20.0), (150, -20.0), (200, -20.0), (250, -20.0), (300, -20.0)]);
    e.execute("automation.set_point", &json!({"track": t.0, "from": 100, "at": 250, "value": 0.0})).unwrap();
    // A loop wrap: `from` lies after `at`, so nothing goes.
    e.execute("automation.set_point", &json!({"track": t.0, "from": 400, "at": 50, "value": -6.0})).unwrap();
    let lane = e.session().track(t).unwrap().lane(&AutoParam::Volume).unwrap();
    let points: Vec<(i64, f32)> = lane.points.iter().map(|p| (p.at, p.value)).collect();
    assert_eq!(points, [(50, -6.0), (100, -20.0), (250, 0.0), (300, -20.0)]);
}

#[test]
fn constrained_breakpoints_copy_the_requested_neighbors_and_undo_individually() {
    let mut s = Session::default();
    let id = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Pan lane"));
    let empty = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Empty lane"));
    let tr = s.track_mut(id).unwrap();
    tr.view = "pan".into();
    let lane = tr.lane_mut(&AutoParam::Pan(0));
    lane.set_point(100, -0.75);
    lane.set_point(900, 0.5);
    let original = lane.clone();
    tr.lane_mut(&AutoParam::Volume).set_point(300, -18.0);
    let volume = tr.lane(&AutoParam::Volume).unwrap().clone();
    let mut e = Engine::new(s);
    e.execute("edit.select", &json!({"track": id.0, "start": 300})).unwrap();
    assert_eq!(e.execute("automation.insert_previous_value", &json!({})).unwrap(), json!({"at": 300, "points": 1}));
    assert_eq!(
        e.execute("automation.insert_next_value", &json!({"track": id.0, "param": "pan", "at": 600})).unwrap(),
        json!({"at": 600, "points": 1})
    );
    let tr = e.session().track(id).unwrap();
    let lane = tr.lane(&AutoParam::Pan(0)).unwrap();
    assert_eq!(lane.points.iter().map(|point| (point.at, point.value)).collect::<Vec<_>>(), [(100, -0.75), (300, -0.75), (600, 0.5), (900, 0.5)]);
    assert_eq!(tr.lane(&AutoParam::Volume), Some(&volume));
    assert_eq!(e.undo_history().len(), 2);

    let edited = e.session_arc();
    let rev = e.revision;
    for params in [
        json!({"tracks": [id.0, empty.0], "param": "pan", "at": 750}),
        json!({"track": id.0, "param": "pan", "at": 600}),
        json!({"track": id.0, "param": "pan", "at": 1000}),
    ] {
        assert!(e.execute("automation.insert_next_value", &params).is_err());
    }
    assert!(std::sync::Arc::ptr_eq(&edited, &e.session_arc()));
    assert_eq!(e.revision, rev);
    assert_eq!(e.undo_history().len(), 2);
    assert!(e.undo());
    let lane = e.session().track(id).unwrap().lane(&AutoParam::Pan(0)).unwrap();
    assert!(lane.points.iter().any(|point| point.at == 300));
    assert!(!lane.points.iter().any(|point| point.at == 600));
    assert!(e.undo());
    assert_eq!(e.session().track(id).unwrap().lane(&AutoParam::Pan(0)), Some(&original));
}

#[test]
fn clip_gain_points_inside_the_selection_are_kept() {
    let (mut e, t) = tone_session(&[(0, -6.0), (8192, -6.0)]);
    let clip = e.session().track(t).unwrap().clips()[0].id;
    e.session_mut().find_clip_mut(clip).unwrap().gain_env = vec![(3000, 0.0), (4000, -20.0), (5000, 0.0)];
    let before = rendered(e.session());
    convert(&mut e, t, 2048, 6144);
    let after = rendered(e.session());
    for (start, end) in [(2048, 3000), (3500, 4500), (5000, 6144)] {
        let delta = rms_db(&before[start..end], &after[start..end]);
        assert!(delta.abs() < 0.2, "{start}..{end} changed by {delta} dB");
    }
}

#[test]
fn clip_gain_to_volume_keeps_the_existing_lane() {
    let clip_gain_to_volume = |points: &[(i64, f32)], env: Vec<(i64, f32)>| {
        let (mut e, t) = tone_session(points);
        let clip = e.session().track(t).unwrap().clips()[0].id;
        let c = e.session_mut().find_clip_mut(clip).unwrap();
        c.gain_db = 6.0;
        c.gain_env = env;
        let before = rendered(e.session());
        e.execute("automation.clip_gain_to_volume", &json!({"track": t.0, "start": 0, "end": 8192})).unwrap();
        let after = rendered(e.session());
        assert!(e.session().find_clip(clip).unwrap().1.gain_db == 0.0);
        (before, after)
    };
    let (before, after) = clip_gain_to_volume(&[(0, -6.0), (8192, -6.0)], Vec::new());
    let delta = rms_db(&before, &after);
    assert!(delta.abs() < 0.02, "level changed by {delta} dB");

    // A moving lane keeps its shape, and its points inside the clip carry the gain.
    let (before, after) = clip_gain_to_volume(&[(0, -12.0), (4096, -6.0), (8192, -12.0)], Vec::new());
    for (start, end) in [(0, 2048), (2048, 4096), (4096, 6144), (6144, 8192)] {
        let delta = rms_db(&before[start..end], &after[start..end]);
        assert!(delta.abs() < 0.1, "{start}..{end} changed by {delta} dB");
    }

    // The clip's own gain envelope rides on the lane value as well.
    let (before, after) = clip_gain_to_volume(&[(0, -6.0), (8192, -6.0)], vec![(2000, 0.0), (6000, -10.0)]);
    for (start, end) in [(3900, 4100), (5000, 5200)] {
        let delta = rms_db(&before[start..end], &after[start..end]);
        assert!(delta.abs() < 0.2, "{start}..{end} changed by {delta} dB");
    }
}

#[test]
fn clip_gain_to_volume_holds_the_envelope_ends_out_to_the_clip_edges() {
    let (mut e, t) = tone_session(&[(0, -6.0), (8192, -6.0)]);
    let clip = e.session().track(t).unwrap().clips()[0].id;
    let c = e.session_mut().find_clip_mut(clip).unwrap();
    c.gain_db = 6.0;
    c.gain_env = vec![(2000, 0.0), (6000, -10.0)];
    let before = rendered(e.session());
    e.execute("automation.clip_gain_to_volume", &json!({"track": t.0, "start": 0, "end": 8192})).unwrap();
    let after = rendered(e.session());
    for (start, end) in [(0, 1000), (1000, 2000), (6000, 7000), (7000, 8192)] {
        let delta = rms_db(&before[start..end], &after[start..end]);
        assert!(delta.abs() < 0.2, "{start}..{end} changed by {delta} dB");
    }
}

#[test]
fn clip_gain_to_volume_leaves_audio_outside_the_clip_alone() {
    // Three clips in a row; only the middle one is converted, and the lane extends past it on both sides.
    let (mut e, t) = tone_session(&[(0, -6.0), (16384, -6.0)]);
    let (middle, last) = (e.session_mut().new_clip_id(), e.session_mut().new_clip_id());
    let pl = e.session_mut().track_mut(t).unwrap().playlist_mut().unwrap();
    if let Some(c) = pl.clips.first_mut() {
        c.length = 2048;
    }
    pl.clips.push(Clip::audio(middle, "mid", SourceId(910), 2048, 2048, 4096));
    pl.clips.push(Clip::audio(last, "end", SourceId(910), 6144, 6144, 2048));
    e.session_mut().find_clip_mut(middle).unwrap().gain_db = 6.0;
    let before = rendered(e.session());
    e.execute("automation.clip_gain_to_volume", &json!({"track": t.0, "start": 2048, "end": 6144})).unwrap();
    let after = rendered(e.session());
    assert!(e.session().find_clip(middle).unwrap().1.gain_db == 0.0);
    for (start, end) in [(0, 2040), (2056, 6136), (6152, 8192)] {
        let delta = rms_db(&before[start..end], &after[start..end]);
        assert!(delta.abs() < 0.1, "{start}..{end} changed by {delta} dB");
    }
}

#[test]
fn insert_params_rejects_unknown_and_non_numeric_keys() {
    let mut e = Engine::default();
    e.execute("track.new", &json!({})).unwrap();
    let t = e.session().tracks[0].id.0;
    e.execute("mix.insert", &json!({"track": t, "slot": 0, "plugin": "gain"})).unwrap();
    fn gain(e: &Engine) -> f32 {
        e.session().tracks[0].mixer.inserts[0].as_ref().unwrap().params["gain"]
    }

    // A typo names no parameter: the call fails and says which key.
    let err = e.execute("mix.insert_params", &json!({"track": t, "slot": 0, "params": {"gain_db": -14.0}})).unwrap_err();
    assert!(err.to_string().contains("gain_db"), "{err}");

    // Mixed keys fail as a whole and change nothing.
    let err = e.execute("mix.insert_params", &json!({"track": t, "slot": 0, "params": {"gain": -14.0, "width": 1.0}})).unwrap_err();
    assert!(err.to_string().contains("width"), "{err}");
    assert_eq!(gain(&e), 0.0);

    // Non-numeric and non-finite values are rejected too.
    assert!(e.execute("mix.insert_params", &json!({"track": t, "slot": 0, "params": {"gain": "loud"}})).is_err());
    assert!(e.execute("mix.insert_params", &json!({"track": t, "slot": 0, "params": {"gain": null}})).is_err());
    assert_eq!(gain(&e), 0.0);

    // Correct keys still apply, clamped to the parameter range.
    let r = e.execute("mix.insert_params", &json!({"track": t, "slot": 0, "params": {"gain": -14.0}})).unwrap();
    assert_eq!(r["set"], 1);
    assert_eq!(gain(&e), -14.0);
    e.execute("mix.insert_params", &json!({"track": t, "slot": 0, "params": {"gain": 999.0}})).unwrap();
    assert_eq!(gain(&e), 24.0);

    // Empty params with a preset name still recall (the rename path).
    e.execute("mix.insert_params", &json!({"track": t, "slot": 0, "params": {}, "preset": "Saved"})).unwrap();
    assert_eq!(e.session().tracks[0].mixer.inserts[0].as_ref().unwrap().preset, "Saved");
}

#[test]
fn copy_to_send_rejects_an_invalid_send_slot() {
    let mut e = crate::demo::demo_engine();
    let history = e.undo_history().len();
    let lanes = |e: &Engine| e.session().tracks.iter().filter(|t| t.lane(&AutoParam::SendLevel(0)).is_some_and(|l| !l.points.is_empty())).count();
    let before = lanes(&e);
    for bad_params in [json!({"track": "Kick", "send": 99}), json!({"track": "Kick", "send": "zz"})] {
        let r = e.execute("automation.copy_to_send", &bad_params);
        assert!(r.is_err(), "{bad_params} accepted: {r:?}");
        assert_eq!(e.undo_history().len(), history, "{bad_params} pushed an undo step");
        assert_eq!(lanes(&e), before, "{bad_params} edited Send A");
    }
    // No `send` (the menu item's call) still means Send A.
    e.execute("automation.copy_to_send", &json!({"track": "Kick"})).unwrap();
    assert_eq!(lanes(&e), before + 1);
    // A valid slot still copies.
    e.execute("automation.copy_to_send", &json!({"track": "Kick", "send": "a"})).unwrap();
    assert_eq!(lanes(&e), before + 1);
}

#[test]
fn an_inactive_send_stops_feeding_its_bus_and_reactivates_with_all_settings() {
    use soundcraft_model::Route;
    let (mut e, source) = tone_session(&[]);
    let s = e.session_mut();
    let bus = s.add_bus("Monitored Send", ChannelFormat::Mono);
    let return_track = s.add_track(TrackKind::Aux, ChannelFormat::Mono, Some("Return"));
    s.track_mut(return_track).unwrap().mixer.input = Route::Bus(bus);
    let track = s.track_mut(source).unwrap();
    track.mixer.output = Route::None;
    let mut send = SendSlot::new(Route::Bus(bus));
    send.level_db = -9.0;
    send.pre_fader = true;
    track.mixer.sends[0] = Some(send.clone());
    track.lane_mut(&AutoParam::SendLevel(0)).set_point(0, -6.0);
    track.lane_mut(&AutoParam::SendLevel(0)).set_point(512, -10.0);
    let automation = track.automation.clone();
    let mut mix = soundcraft_mix::MixEngine::new(48_000.0, 128);
    let mut render = |s: &Session| {
        let mut out = vec![vec![0.0; 128]; 2];
        mix.render(s, 0, 128, &mut out);
        out
    };
    let active = render(e.session());
    assert!(active.iter().flatten().any(|sample| sample.abs() > 0.01));
    assert_eq!(e.execute("mix.send_active", &json!({"track": source, "slot": "a"})).unwrap()["active"], true);
    let history = e.undo_history().len();

    e.execute("mix.send_active", &json!({"track": source, "slot": "a", "active": false})).unwrap();
    assert!(render(e.session()).iter().flatten().all(|sample| *sample == 0.0));
    let disabled = e.session().track(source).unwrap();
    assert_eq!(disabled.mixer.sends[0], Some(send));
    assert_eq!(disabled.automation, automation);
    let persisted: Session = serde_json::from_value(serde_json::to_value(e.session()).unwrap()).unwrap();
    assert!(persisted.edit.flag(&soundcraft_model::inactive_send_flag(source, 0)));
    assert_eq!(e.undo_history().len(), history + 1);
    assert!(e.undo());
    assert_eq!(render(e.session()), active);
    assert!(e.redo());
    e.execute("mix.send_active", &json!({"track": source, "slot": "a", "active": true})).unwrap();
    assert_eq!(render(e.session()), active);
}

#[test]
fn session_pan_depth_changes_center_gain_and_preserves_hard_panned_level() {
    use soundcraft_model::Route;
    let (mut e, track) = tone_session(&[]);
    let bus = e.session_mut().add_bus("Stereo Cue", ChannelFormat::Stereo);
    let mut send = SendSlot::new(Route::Bus(bus));
    send.level_db = 0.0;
    e.session_mut().track_mut(track).unwrap().mixer.sends[0] = Some(send);
    let range = Range::new(0, 1024);
    let main = |e: &Engine| soundcraft_mix::render_range(e.session(), range, 128);
    let cue = |e: &Engine| soundcraft_mix::render_bus(e.session(), bus, range, 128);

    assert_eq!(e.execute("setup.session", &json!({})).unwrap()["stereo_pan_depth_db"], -3.0);
    let center_main = main(&e);
    let center_cue = cue(&e);
    let before = e.session_arc();
    assert!(e.execute("setup.session", &json!({"stereo_pan_depth_db": -5.0, "name": "Rejected"})).is_err());
    assert!(std::sync::Arc::ptr_eq(&before, &e.session_arc()));
    e.execute("setup.session", &json!({"stereo_pan_depth_db": -6.0})).unwrap();
    for (reference, rendered) in [(center_main, main(&e)), (center_cue, cue(&e))] {
        for (before, after) in reference.iter().zip(&rendered) {
            assert!((rms_db(before, after) + 3.0).abs() < 0.01);
        }
    }

    e.execute("mix.pan", &json!({"track": track, "pan": -1.0})).unwrap();
    e.execute("mix.send_level", &json!({"track": track, "slot": "a", "pan": -1.0})).unwrap();
    let left_main = main(&e);
    let left_cue = cue(&e);
    e.execute("setup.session", &json!({"stereo_pan_depth_db": -3.0})).unwrap();
    assert_eq!(main(&e), left_main);
    assert_eq!(cue(&e), left_cue);
    assert!(e.undo());

    let reopened: Session = serde_json::from_value(serde_json::to_value(e.session()).unwrap()).unwrap();
    assert_eq!(soundcraft_model::stereo_pan_depth(&reopened.edit), Some(-6.0));
    e.execute("setup.reset_edit_state", &json!({})).unwrap();
    assert_eq!(soundcraft_model::stereo_pan_depth(&e.session().edit), Some(-6.0));
}

#[test]
fn a_send_can_target_an_existing_aux_without_changing_other_inputs() {
    use soundcraft_model::Route;
    let (mut e, source) = tone_session(&[]);
    let s = e.session_mut();
    s.track_mut(source).unwrap().mixer.output = Route::None;
    let existing = s.add_track(TrackKind::Aux, ChannelFormat::Mono, Some("Current Return"));
    let unassigned = s.add_track(TrackKind::Aux, ChannelFormat::Mono, Some("Spare Return"));
    let unrelated = s.add_track(TrackKind::Aux, ChannelFormat::Mono, Some("Unrelated"));
    let old_bus = s.add_bus("Current Return Input", ChannelFormat::Mono);
    let other_bus = s.add_bus("Spare Return Input", ChannelFormat::Mono);
    s.track_mut(existing).unwrap().mixer.input = Route::Bus(old_bus);
    s.track_mut(unrelated).unwrap().mixer.input = Route::Bus(other_bus);
    let before = e.session_arc();
    let history = e.undo_history().len();
    let range = Range::new(0, 1024);

    let first = e.execute("mix.send_to_aux", &json!({"track": source, "slot": "a", "aux": existing, "level_db": -6.0})).unwrap();
    assert_eq!(first["bus"], json!(old_bus));
    assert_eq!(e.session().busses, before.busses);
    let expected = soundcraft_mix::render_range(e.session(), range, 128);
    assert!(expected[0].iter().any(|sample| sample.abs() > 0.01));
    let assigned = e.session_arc();
    let second = e.execute("mix.send_to_aux", &json!({"track": source, "slot": "a", "aux": "Spare Return"})).unwrap();
    let new_bus: soundcraft_model::BusId = serde_json::from_value(second["bus"].clone()).unwrap();
    let s = e.session();
    assert_eq!(s.tracks.len(), before.tracks.len());
    assert_eq!(s.bus(new_bus).unwrap().name, "Spare Return Input 2");
    assert_eq!(s.track(unassigned).unwrap().mixer.input, Route::Bus(new_bus));
    assert_eq!(s.track(existing).unwrap().mixer.input, Route::Bus(old_bus));
    assert_eq!(s.track(unrelated).unwrap().mixer.input, Route::Bus(other_bus));
    let mut send = assigned.track(source).unwrap().mixer.sends[0].clone().unwrap();
    send.target = Route::Bus(new_bus);
    assert_eq!(s.track(source).unwrap().mixer.sends[0], Some(send));
    assert_eq!(soundcraft_mix::render_range(s, range, 128), expected);

    assert_eq!(e.undo_history().len(), history + 2);
    assert!(e.undo());
    assert_eq!(e.session(), assigned.as_ref());
    assert!(e.undo());
    assert_eq!(e.session(), before.as_ref());
}

#[test]
fn creating_a_send_return_connects_and_preserves_the_source_send_in_one_undo() {
    use soundcraft_model::Route;
    let (mut e, source) = tone_session(&[]);
    let old_bus = e.session_mut().add_bus("Previous destination", ChannelFormat::Mono);
    let tr = e.session_mut().track_mut(source).unwrap();
    tr.mixer.output = Route::None;
    let mut send = SendSlot::new(Route::Bus(old_bus));
    send.level_db = -9.0;
    send.pre_fader = true;
    tr.mixer.sends[0] = Some(send);
    tr.lane_mut(&AutoParam::SendLevel(0)).set_point(0, -6.0);
    tr.lane_mut(&AutoParam::SendLevel(0)).set_point(768, -12.0);
    let before = e.session_arc();
    let range = Range::new(0, 1024);
    let reference = soundcraft_mix::render_bus(&before, old_bus, range, 128);
    assert!(reference[0].iter().any(|sample| sample.abs() > 0.03));
    let history = e.undo_history().len();
    assert!(e.execute("mix.send_to_new_aux", &json!({"track": source, "slot": "a", "name": "Previous destination", "format": "mono"})).is_err());
    assert!(std::sync::Arc::ptr_eq(&e.session_arc(), &before));

    let result = e.execute("mix.send_to_new_aux", &json!({"track": source, "slot": "a", "name": "Cue Return", "format": "mono"})).unwrap();
    let bus: soundcraft_model::BusId = serde_json::from_value(result["bus"].clone()).unwrap();
    let aux: TrackId = serde_json::from_value(result["aux"].clone()).unwrap();
    let s = e.session();
    let return_track = s.track(aux).unwrap();
    let feed = s.track(source).unwrap();
    let old = before.track(source).unwrap();
    assert_eq!((return_track.name.as_str(), return_track.kind, return_track.format), ("Cue Return", TrackKind::Aux, ChannelFormat::Mono));
    assert_eq!(return_track.mixer.input, Route::Bus(bus));
    assert_eq!(s.bus(bus).unwrap().format, ChannelFormat::Mono);
    let mut expected = old.mixer.sends[0].clone().unwrap();
    expected.target = Route::Bus(bus);
    assert_eq!(feed.mixer.sends[0], Some(expected));
    assert_eq!(feed.automation, old.automation);
    assert_eq!(soundcraft_mix::render_bus(s, bus, range, 128), reference);
    assert!(soundcraft_mix::render_bus(s, old_bus, range, 128)[0].iter().all(|sample| *sample == 0.0));
    assert!(soundcraft_mix::render_range(s, range, 128)[0].iter().any(|sample| sample.abs() > 0.02));

    let loaded: Session = serde_json::from_value(serde_json::to_value(s).unwrap()).unwrap();
    assert_eq!(loaded.track(aux).unwrap().mixer.input, Route::Bus(bus));
    assert_eq!(loaded.track(source).unwrap().mixer.sends[0], feed.mixer.sends[0]);
    assert_eq!(loaded.track(source).unwrap().automation, feed.automation);
    assert_eq!(e.undo_history().len(), history + 1);
    assert!(e.undo());
    assert_eq!(e.session(), before.as_ref());
}

#[test]
fn retargeting_a_send_keeps_its_settings() {
    let mut e = Engine::default();
    e.execute("track.new", &json!({"count": 1, "name": "Gtr", "format": "mono"})).unwrap();
    e.execute("mix.new_bus", &json!({"name": "Verb"})).unwrap();
    e.execute("mix.send", &json!({"track": "Gtr", "slot": 0, "bus": "Verb", "level_db": -9.0, "pre_fader": true})).unwrap();
    e.execute("mix.send_level", &json!({"track": "Gtr", "slot": 0, "pan": 0.5, "mute": true})).unwrap();
    e.execute("mix.new_bus", &json!({"name": "Delay"})).unwrap();
    e.execute("mix.send", &json!({"track": "Gtr", "slot": 0, "bus": "Delay"})).unwrap();
    let sl = e.session().tracks[0].mixer.sends[0].clone().unwrap();
    let delay = e.session().busses.iter().find(|b| b.name == "Delay").unwrap().id;
    assert_eq!(sl.target, soundcraft_model::Route::Bus(delay));
    assert_eq!((sl.level_db, sl.pan, sl.mute, sl.pre_fader), (-9.0, 0.5, true, true));
}

#[test]
fn a_new_send_starts_at_the_documented_level() {
    let mut e = Engine::default();
    e.execute("track.new", &json!({"count": 1, "name": "Vox", "format": "mono"})).unwrap();
    e.execute("mix.new_bus", &json!({"name": "Rev"})).unwrap();
    e.execute("mix.send", &json!({"track": "Vox", "bus": "Rev"})).unwrap();
    let level = e.session().tracks[0].mixer.sends[0].as_ref().unwrap().level_db;
    assert_eq!(level, -144.0);
    let doc = crate::cmd::command_specs().iter().find(|c| c.id == "mix.send").unwrap().params;
    assert!(doc.contains("level_db?: -144..12, default -144 (silent;"), "{doc}");
}

fn grouped_demo() -> Engine {
    let mut e = crate::demo::demo_engine();
    e.execute("mix.volume", &json!({"tracks": [3], "db": 0.0})).unwrap();
    e.execute("mix.volume", &json!({"tracks": [6], "db": 0.0})).unwrap();
    e.execute("track.group", &json!({"tracks": [3, 6]})).unwrap();
    e
}

fn volumes(e: &Engine) -> Vec<f32> {
    [3, 6].iter().map(|id| e.session().track(TrackId(*id)).unwrap().mixer.volume_db).collect()
}

#[test]
fn volume_delta_on_a_whole_group_applies_once() {
    let mut e = grouped_demo();
    e.execute("mix.volume", &json!({"tracks": [3, 6], "delta_db": -3.0})).unwrap();
    assert_eq!(volumes(&e), [-3.0, -3.0]);

    let mut e = grouped_demo();
    e.execute("mix.volume", &json!({"tracks": [3], "delta_db": -3.0})).unwrap();
    assert_eq!(volumes(&e), [-3.0, -3.0]);
}

#[test]
fn volume_absolute_on_a_whole_group_keeps_offsets() {
    let mut e = grouped_demo();
    e.session_mut().track_mut(TrackId(6)).unwrap().mixer.volume_db = -2.0;
    e.execute("mix.volume", &json!({"tracks": [3, 6], "db": -10.0})).unwrap();
    assert_eq!(volumes(&e), [-10.0, -12.0]);
}

#[test]
fn linked_faders_recover_their_offset_and_pcm_after_hitting_the_ceiling() {
    let mut session = Session::default();
    let driver = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Linked left"));
    let follower = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Linked right"));
    let rate = session.sample_rate.hz();
    let source = crate::io::add_source(
        &mut session,
        "Generated group level",
        AudioBuffer { sample_rate: rate, channels: vec![vec![0.05; 1_024]] },
        None,
        soundcraft_model::FileFormat::Wav,
    );
    for track in [driver, follower] {
        let id = session.new_clip_id();
        crate::edit::place_clip(&mut session, track, Clip::audio(id, "Group tone", source, 0, 0, 1_024));
    }
    let mut e = Engine::new(session);
    e.execute("mix.pan", &json!({"track": driver, "pan": -1.0})).unwrap();
    e.execute("mix.pan", &json!({"track": follower, "pan": 1.0})).unwrap();
    e.execute("mix.volume", &json!({"track": follower, "db": 6.0})).unwrap();
    e.execute("track.group", &json!({"tracks": [driver, follower], "mix_controls": ["volume"]})).unwrap();
    let render = |e: &Engine| soundcraft_mix::render_range(e.session(), Range::new(0, 1_024), 128);
    let volume = |e: &Engine, id| e.session().track(id).unwrap().mixer.volume_db;
    let original = render(&e);
    assert!((original[0][200] - 0.05).abs() < 1e-6);
    assert!((original[1][200] - 0.05 * 10_f32.powf(6.0 / 20.0)).abs() < 1e-6);

    let r = e.execute("mix.volume", &json!({"track": driver, "db": 11.0})).unwrap();
    assert_eq!(r["clamped"], true);
    assert_eq!((volume(&e, driver), volume(&e, follower)), (11.0, 12.0));
    let limited = render(&e);
    assert!((limited[1][200] - 0.05 * 10_f32.powf(12.0 / 20.0)).abs() < 1e-6);
    e.execute("mix.volume", &json!({"track": driver, "db": 0.0})).unwrap();
    assert_eq!((volume(&e, driver), volume(&e, follower)), (0.0, 6.0));
    assert_eq!(render(&e), original);
    e.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(render(&e), limited);
    e.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(render(&e), original);
}

#[test]
fn overlapping_mix_groups_move_a_shared_fader_once_using_the_groups_own_priority() {
    let mut session = Session::default();
    let [a, b, shared, other] = ["First fader", "Second fader", "Shared audio", "Other member"]
        .map(|name| session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(name)));
    let audio = AudioBuffer { sample_rate: session.sample_rate.hz(), channels: vec![vec![0.10; 512]] };
    let source = crate::io::add_source(&mut session, "Shared audio fixture", audio, None, soundcraft_model::FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Shared tone", source, 0, 0, 512);
    crate::edit::place_clip(&mut session, shared, clip);
    let mut e = Engine::new(session);
    for (track, db) in [(a, -12.0), (b, -6.0), (shared, -18.0), (other, -20.0)] {
        e.execute("mix.volume", &json!({"track": track, "db": db})).unwrap();
    }
    for (name, tracks) in [("Unrelated highest", [a, other]), ("Earlier contender", [b, shared]), ("Later contender", [a, shared])] {
        e.execute("track.group", &json!({"name": name, "tracks": tracks, "mix_controls": ["volume"]})).unwrap();
    }
    let levels = |e: &Engine| [a, b, shared, other].map(|id| e.session().track(id).unwrap().mixer.volume_db);
    let render = |e: &Engine| soundcraft_mix::render_range(e.session(), Range::new(0, 512), 64);
    let apply = json!({"tracks": [a, b], "db": 0.0});
    e.execute("mix.volume", &apply).unwrap();
    assert_eq!(levels(&e), [0.0, 0.0, -12.0, -8.0]);
    let earlier = render(&e)[0][200];
    assert!(earlier > 0.0);
    e.execute("edit.undo", &json!({})).unwrap();
    let order = e.execute("track.group_prioritize", &json!({"group": "Later contender"})).unwrap();
    assert_eq!(order["priority"], 1);
    e.execute("mix.volume", &apply).unwrap();
    assert_eq!(levels(&e), [0.0, 0.0, -6.0, -8.0]);
    let later = render(&e)[0][200];
    assert!((later / earlier - 10_f32.powf(6.0 / 20.0)).abs() < 1e-6);
}

/// The fader stops at +12 dB; the reply says what each track got, and when a value was held at a stop.
#[test]
fn volume_held_at_the_fader_stop_is_reported() {
    let mut e = grouped_demo();
    let r = e.execute("mix.volume", &json!({"tracks": [3], "db": -6.0})).unwrap();
    assert_eq!((r["volumes"].clone(), r["clamped"].clone()), (json!([{"track": 3, "db": -6.0}]), json!(false)));
    let r = e.execute("mix.volume", &json!({"tracks": [3], "db": 15.0})).unwrap();
    assert_eq!((r["volumes"].clone(), r["clamped"].clone()), (json!([{"track": 3, "db": 12.0}]), json!(true)));
    assert_eq!(volumes(&e), [12.0, 12.0]);
    // A group member held at the stop counts too.
    let mut e = grouped_demo();
    e.session_mut().track_mut(TrackId(6)).unwrap().mixer.volume_db = 6.0;
    let r = e.execute("mix.volume", &json!({"tracks": [3], "db": 10.0})).unwrap();
    assert_eq!(r["clamped"], json!(true));
    assert_eq!(volumes(&e), [10.0, 12.0]);
    // Both grouped targets are listed, each at the value it ended with.
    let mut e = grouped_demo();
    e.session_mut().track_mut(TrackId(6)).unwrap().mixer.volume_db = -2.0;
    let r = e.execute("mix.volume", &json!({"tracks": [3, 6], "db": -10.0})).unwrap();
    assert_eq!(r["volumes"], json!([{"track": 3, "db": -10.0}, {"track": 6, "db": -12.0}]));
}

#[test]
fn clear_with_unknown_param_keeps_lanes() {
    let (mut e, t) = tone_session(&[(0, -6.0), (100, -3.0)]);
    e.session_mut().track_mut(t).unwrap().lane_mut(&AutoParam::Pan(0)).set_point(0, 0.5);
    e.session_mut().edit.selection = Range::new(0, 0);
    let count = |e: &Engine| e.session().track(t).unwrap().automation.iter().map(|l| l.points.len()).sum::<usize>();
    let r = e.execute("automation.clear", &json!({"track": t.0, "param": "volum"}));
    assert!(r.is_err(), "unknown param succeeded: {r:?}");
    assert_eq!(count(&e), 3, "unknown param changed the lanes");
    e.execute("automation.clear", &json!({"track": t.0, "param": "volume"})).unwrap();
    assert_eq!(count(&e), 1, "named param cleared the wrong lanes");
    e.execute("automation.clear", &json!({"track": t.0})).unwrap();
    assert_eq!(count(&e), 0, "absent param must still clear every lane");
}

#[test]
fn send_rejects_unknown_bus() {
    let mut e = Engine::default();
    e.execute("track.new", &json!({"count": 1, "name": "Gtr", "format": "mono"})).unwrap();
    e.execute("mix.new_bus", &json!({"name": "Verb"})).unwrap();
    let err = e.execute("mix.send", &json!({"track": "Gtr", "bus": "Nowhere"})).unwrap_err();
    assert!(err.to_string().contains("no bus named \"Nowhere\""), "{err}");
    assert_eq!(e.session().busses.len(), 1);
    assert!(e.session().tracks[0].mixer.sends.iter().all(Option::is_none));
    e.execute("mix.send", &json!({"track": "Gtr", "bus": "verb"})).unwrap();
    assert_eq!(e.session().busses.len(), 1);
}

#[test]
fn compressor_key_assignment_is_undoable_and_follows_its_insert_slot() {
    use soundcraft_model::{ChannelFormat, Session, TrackKind, sidechain};

    let mut engine = Engine::default();
    let track = engine.session_mut().add_track(TrackKind::Aux, ChannelFormat::Stereo, None);
    let key = engine.session_mut().add_bus("Detector", ChannelFormat::Mono);
    engine.execute("mix.insert", &json!({"track": track, "slot": 0, "plugin": sidechain::COMPRESSOR})).unwrap();
    let settings = engine.session().track(track).unwrap().mixer.inserts[0].clone();
    let assign = json!({"track": track, "slot": 0, "bus": key});
    assert!(engine.execute("mix.insert_key", &json!({"track": track, "slot": 0, "bus": u64::MAX})).is_err());
    engine.execute("mix.insert_key", &assign).unwrap();
    assert_eq!(engine.session().track(track).unwrap().mixer.inserts[0], settings);
    let saved = Session::from_json(&engine.session().to_json().unwrap()).unwrap();
    assert_eq!(sidechain::insert_key(&saved.edit, track, 0), Some(key));

    engine.execute("mix.insert_move", &json!({"track": track, "from": 0, "to": 1})).unwrap();
    assert_eq!(sidechain::insert_key(&engine.session().edit, track, 1), Some(key));
    assert_eq!(sidechain::insert_key(&engine.session().edit, track, 0), None);
    engine.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(sidechain::insert_key(&engine.session().edit, track, 0), Some(key));
    assert_eq!(sidechain::insert_key(&engine.session().edit, track, 1), None);
    engine.execute("mix.insert_remove", &json!({"track": track, "slot": 0})).unwrap();
    assert_eq!(sidechain::insert_key(&engine.session().edit, track, 0), None);
}

#[test]
fn insert_and_send_reject_invalid_slot() {
    let mut e = Engine::default();
    e.execute("track.new", &json!({"count": 1, "name": "Gtr", "format": "mono"})).unwrap();
    e.execute("mix.new_bus", &json!({"name": "Verb"})).unwrap();
    for slot in [json!(12), json!("k"), json!("x1")] {
        let r = e.execute("mix.insert", &json!({"track": "Gtr", "slot": slot, "plugin": "compressor"}));
        assert!(r.is_err(), "insert slot {slot} accepted: {r:?}");
    }
    for slot in [json!(12), json!("k")] {
        let r = e.execute("mix.send", &json!({"track": "Gtr", "slot": slot, "bus": "Verb"}));
        assert!(r.is_err(), "send slot {slot} accepted: {r:?}");
    }
    let mixer = &e.session().tracks[0].mixer;
    assert!(mixer.inserts.iter().all(Option::is_none));
    assert!(mixer.sends.iter().all(Option::is_none));

    // Leaving `slot` out still picks the first free slot.
    let r = e.execute("mix.insert", &json!({"track": "Gtr", "plugin": "compressor"})).unwrap();
    assert_eq!(r["slot"], 0);
    let r = e.execute("mix.send", &json!({"track": "Gtr", "bus": "Verb"})).unwrap();
    assert_eq!(r["slot"], 0);
}

#[test]
fn indexed_envelope_lookup_matches_the_walk() {
    let envs: [Vec<(i64, f32)>; 5] = [
        Vec::new(),
        vec![(100, -3.0)],
        vec![(0, 0.0), (100, -6.0), (100, 3.0), (250, -12.0), (900, 1.0)],
        // Out of order, as a hand-edited session file may hold.
        vec![(500, -1.0), (100, -6.0), (700, 4.0), (300, 2.0), (700, -9.0), (50, 0.5)],
        (0..200).map(|i| ((i * 37) % 1000, (i as f32 * 0.7).sin() * 12.0)).collect(),
    ];
    for env in &envs {
        let lookup = EnvLookup::new(env);
        for at in -20..1100 {
            assert_eq!(lookup.db(at).to_bits(), env_db(env, at).to_bits(), "{env:?} at {at}");
        }
    }
}

#[test]
fn clip_gain_to_volume_with_a_large_envelope_stays_fast() {
    let (mut e, t) = tone_session(&[]);
    let clip = e.session().track(t).unwrap().clips()[0].id;
    let n = 200_000i64;
    let c = e.session_mut().find_clip_mut(clip).unwrap();
    c.length = n * 5 + 10;
    c.gain_env = (0..n).map(|i| (i * 5, if i % 2 == 0 { -6.0 } else { 0.0 })).collect();
    let start = std::time::Instant::now();
    e.execute("automation.clip_gain_to_volume", &json!({"track": t.0, "start": 0, "end": n * 5 + 10})).unwrap();
    assert!(start.elapsed() < std::time::Duration::from_secs(10), "{:?}", start.elapsed());
    let lane = e.session().track(t).unwrap().lane(&AutoParam::Volume).unwrap();
    assert!(lane.points.len() as i64 >= n);
}

/// A stereo track has a panner per channel. `mix.pan` without `index` used to move only the left
/// one, which folded the left channel into the right.
#[test]
fn built_in_all_group_links_only_active_tracks_of_the_same_type() {
    let mut e = Engine::default();
    e.execute(
        "track.new",
        &json!({"rows": [
            {"name": "Lead"}, {"name": "Double"}, {"name": "Inactive audio"}, {"name": "Keys", "kind": "instrument"}
        ]}),
    )
    .unwrap();
    e.execute("track.make_inactive", &json!({"track": "Inactive audio"})).unwrap();
    e.execute("mix.volume", &json!({"track": "Double", "db": -6.0})).unwrap();
    let levels = |e: &Engine| ["Lead", "Double", "Inactive audio", "Keys"].map(|name| e.session().track_by_name(name).unwrap().mixer.volume_db);
    assert_eq!(levels(&e), [0.0, -6.0, 0.0, 0.0]);

    e.execute("track.group_all", &json!({"active": true})).unwrap();
    e.execute("mix.volume", &json!({"track": "Lead", "delta_db": -3.0})).unwrap();
    assert_eq!(levels(&e), [-3.0, -9.0, 0.0, 0.0]);
    assert!(e.session().groups.is_empty());

    assert!(e.execute("track.group_all", &json!({"active": 1})).is_err());
    assert!(e.session().edit.flag(soundcraft_model::ALL_MIX_GROUP_ACTIVE));
    e.execute("track.group_all", &json!({})).unwrap();
    e.execute("mix.volume", &json!({"track": "Lead", "delta_db": -3.0})).unwrap();
    assert_eq!(levels(&e), [-6.0, -9.0, 0.0, 0.0]);
}

#[test]
fn grouped_pan_can_preserve_offsets_or_align_values() {
    let mut e = Engine::default();
    e.execute("track.new", &json!({"rows": [{"name": "First", "format": "mono"}, {"name": "Second", "format": "mono"}]})).unwrap();
    e.execute("mix.pan", &json!({"track": "First", "pan": -0.5})).unwrap();
    e.execute("mix.pan", &json!({"track": "Second", "pan": 0.0})).unwrap();
    e.execute("track.group", &json!({"tracks": ["First", "Second"], "mix_controls": ["pan"]})).unwrap();
    let values = |e: &Engine| [e.session().tracks[0].mixer.pan[0], e.session().tracks[1].mixer.pan[0]];

    e.execute("mix.pan", &json!({"track": "First", "pan": -0.25})).unwrap();
    assert_eq!(values(&e), [-0.25, 0.25]);
    assert!(e.execute("mix.pan", &json!({"track": "First", "pan": 0.0, "absolute_group_pan": "false"})).is_err());
    assert_eq!(values(&e), [-0.25, 0.25]);

    e.execute("mix.pan", &json!({"track": "First", "pan": 0.0, "absolute_group_pan": true})).unwrap();
    assert_eq!(values(&e), [0.0, 0.0]);
    e.run("edit.undo").unwrap();
    assert_eq!(values(&e), [-0.25, 0.25]);

    e.execute("mix.pan", &json!({"tracks": ["First", "Second"], "pan": 0.5})).unwrap();
    assert_eq!(values(&e), [0.5, 0.5], "both explicitly targeted panners receive the requested value");
}

#[test]
fn grouped_panners_link_matching_channels_then_become_independent() {
    let mut e = Engine::default();
    e.execute(
        "track.new",
        &json!({"rows": [
            {"name": "First", "format": "stereo"},
            {"name": "Second", "format": "stereo"},
            {"name": "Mono member", "format": "mono"},
            {"name": "Outside", "format": "stereo"}
        ]}),
    )
    .unwrap();
    let group = e.execute("track.group", &json!({"tracks": ["First", "Second", "Mono member"], "mix_controls": ["pan"]})).unwrap();
    let id = group["group"].as_u64().unwrap();
    let snapshot = |e: &Engine, name| e.session().track_by_name(name).unwrap().mixer.pan.clone();

    e.execute("mix.pan", &json!({"track": "First", "pan": 0.25, "index": 1})).unwrap();
    assert_eq!(snapshot(&e, "First"), [-1.0, 0.25]);
    assert_eq!(snapshot(&e, "Second"), [-1.0, 0.25]);
    assert_eq!(snapshot(&e, "Mono member"), [0.0]);
    assert_eq!(snapshot(&e, "Outside"), [-1.0, 1.0]);

    e.execute("mix.pan", &json!({"track": "First", "pan": -0.5, "index": 0})).unwrap();
    assert_eq!(snapshot(&e, "Second"), [-0.5, 0.25]);
    assert_eq!(snapshot(&e, "Mono member"), [0.0]);

    assert!(e.execute("mix.pan", &json!({"tracks": ["First", "Mono member"], "pan": 0.9, "index": 1})).is_err());
    assert_eq!(snapshot(&e, "First"), [-0.5, 0.25]);
    assert_eq!(snapshot(&e, "Second"), [-0.5, 0.25]);

    e.execute("track.group_modify", &json!({"group": id, "mix_controls": []})).unwrap();
    e.execute("mix.pan", &json!({"track": "First", "pan": 0.75, "index": 1})).unwrap();
    assert_eq!(snapshot(&e, "First"), [-0.5, 0.75]);
    assert_eq!(snapshot(&e, "Second"), [-0.5, 0.25]);
}

#[test]
fn stereo_pan_link_moves_the_other_channel_together_or_opposite() {
    let mut e = Engine::default();
    e.execute("track.new", &json!({"name": "Pad", "format": "stereo"})).unwrap();
    let track = e.session().track_by_name("Pad").unwrap().id;
    let pans = |e: &Engine| e.session().track(track).unwrap().mixer.pan.clone();

    e.execute("mix.pan", &json!({"track": track, "index": 0, "pan": -0.5})).unwrap();
    assert_eq!(pans(&e), [-0.5, 1.0], "independent panners keep the other channel");

    e.execute("mix.pan_link", &json!({"track": track, "mode": "together"})).unwrap();
    e.execute("mix.pan", &json!({"track": track, "index": 1, "pan": 0.25})).unwrap();
    assert_eq!(pans(&e), [0.25, 0.25]);

    e.execute("mix.pan_link", &json!({"track": track, "mode": "opposite"})).unwrap();
    e.execute("mix.pan", &json!({"track": track, "index": 0, "pan": -0.75})).unwrap();
    assert_eq!(pans(&e), [-0.75, 0.75], "opposite linking mirrors the moved channel");
    assert_eq!(e.execute("mix.pan_link", &json!({"track": track})).unwrap()["mode"], "opposite");

    assert!(e.execute("mix.pan_link", &json!({"track": track, "mode": "sideways"})).is_err());
    e.execute("mix.pan_link", &json!({"track": track, "mode": "independent"})).unwrap();
    e.execute("mix.pan", &json!({"track": track, "index": 1, "pan": -0.2})).unwrap();
    assert_eq!(pans(&e), [-0.75, -0.2]);
}

#[test]
fn panning_a_stereo_track_names_the_channel() {
    let mut e = Engine::default();
    e.execute("track.new", &json!({"name": "Pad", "format": "stereo"})).unwrap();
    e.execute("track.new", &json!({"name": "Vox", "format": "mono"})).unwrap();
    let pans = |e: &Engine, name: &str| e.session().tracks.iter().find(|t| t.name == name).map(|t| t.mixer.pan.clone());
    assert!(e.execute("mix.pan", &json!({"tracks": ["Pad"], "pan": -0.3})).is_err());
    assert_eq!(pans(&e, "Pad"), Some(vec![-1.0, 1.0]), "a refused pan leaves the track alone");
    e.execute("mix.pan", &json!({"tracks": ["Pad"], "pan": -0.3, "index": 1})).unwrap();
    assert_eq!(pans(&e, "Pad"), Some(vec![-1.0, -0.3]));
    // A whole number written as a float counts; a fraction is an error (1.4 used to round to 1).
    assert!(e.execute("mix.pan", &json!({"tracks": ["Pad"], "pan": 0.9, "index": 1.4})).is_err());
    assert_eq!(pans(&e, "Pad"), Some(vec![-1.0, -0.3]));
    e.execute("mix.pan", &json!({"tracks": ["Pad"], "pan": 0.9, "index": 1.0})).unwrap();
    assert_eq!(pans(&e, "Pad"), Some(vec![-1.0, 0.9]));
    // `null` means no index, as with `slot`, so a stereo track still needs one.
    assert!(e.execute("mix.pan", &json!({"tracks": ["Pad"], "pan": 0.0, "index": null})).is_err());
    // A mono track has one panner: no index needed, and any other index is an error, not a no-op.
    e.execute("mix.pan", &json!({"tracks": ["Vox"], "pan": 0.25, "index": null})).unwrap();
    assert_eq!(pans(&e, "Vox"), Some(vec![0.25]));
    e.execute("mix.pan", &json!({"tracks": ["Vox"], "pan": 0.5})).unwrap();
    assert_eq!(pans(&e, "Vox"), Some(vec![0.5]));
    for index in [json!(1), json!(2), json!(-1), json!("1"), json!(0.4)] {
        assert!(e.execute("mix.pan", &json!({"tracks": ["Vox"], "pan": 0.0, "index": index})).is_err(), "index {index}");
    }
    // One stereo track without an index stops the whole command.
    assert!(e.execute("mix.pan", &json!({"tracks": ["Vox", "Pad"], "pan": 0.2})).is_err());
    assert_eq!(pans(&e, "Vox"), Some(vec![0.5]));
}

/// Live input toggles stay outside document history in both enabled and disabled states.
#[test]
fn live_input_states_are_transient_and_survive_document_history() {
    let mut e = Engine::default();
    e.execute("track.new", &json!({})).unwrap();
    let track = e.session().tracks[0].id;
    e.mark_clean();
    let history = e.undo_history();

    e.execute("mix.record_arm", &json!({"tracks": [track.0], "value": true})).unwrap();
    e.execute("track.set_record_to_input_only", &json!({})).unwrap();
    let mixer = &e.session().track(track).unwrap().mixer;
    assert!(mixer.record_arm && mixer.input_monitor);
    assert!(!e.is_dirty(), "live input state is not a document change");
    assert_eq!(e.undo_history(), history, "live input state has no Undo entry");

    // A later document edit captures a full Session snapshot. Undoing or redoing it must not
    // resurrect the live state that happened to be present when that snapshot was taken.
    e.execute("mix.volume", &json!({"tracks": [track.0], "db": -6.0})).unwrap();
    e.execute("mix.record_arm", &json!({"tracks": [track.0], "value": false})).unwrap();
    e.execute("mix.input_monitor", &json!({"tracks": [track.0], "value": false})).unwrap();
    assert!(e.is_dirty());

    assert!(e.undo());
    let mixer = &e.session().track(track).unwrap().mixer;
    assert!(!mixer.record_arm && !mixer.input_monitor);
    assert!(!e.is_dirty(), "undo returned to the saved document");

    assert!(e.redo());
    let mixer = &e.session().track(track).unwrap().mixer;
    assert!(!mixer.record_arm && !mixer.input_monitor);
    assert!(e.is_dirty());

    // Live states that are enabled after another document edit survive both directions too.
    e.execute("mix.volume", &json!({"tracks": [track.0], "db": -12.0})).unwrap();
    e.execute("mix.record_arm", &json!({"tracks": [track.0], "value": true})).unwrap();
    e.execute("mix.input_monitor", &json!({"tracks": [track.0], "value": true})).unwrap();

    assert!(e.undo());
    let mixer = &e.session().track(track).unwrap().mixer;
    assert!(mixer.record_arm && mixer.input_monitor);

    assert!(e.redo());
    let mixer = &e.session().track(track).unwrap().mixer;
    assert!(mixer.record_arm && mixer.input_monitor);
}

/// Returning to a saved point stays clean with independently enabled live flags on each track.
#[test]
fn live_input_states_keep_saved_history_points_clean() {
    let mut e = Engine::default();
    e.execute("track.new", &json!({"count": 2})).unwrap();
    let (a, b) = (e.session().tracks[0].id, e.session().tracks[1].id);
    e.mark_clean();
    e.execute("mix.volume", &json!({"tracks": [a.0], "db": -6.0})).unwrap();
    e.execute("mix.record_arm", &json!({"tracks": [a.0], "value": true})).unwrap();
    e.execute("mix.input_monitor", &json!({"tracks": [b.0], "value": true})).unwrap();
    assert!(e.undo());
    assert!(!e.is_dirty(), "live flags cannot dirty the saved point reached by Undo");
    for redo in [true, false, true] {
        assert!(if redo { e.redo() } else { e.undo() });
        let a = &e.session().track(a).unwrap().mixer;
        let b = &e.session().track(b).unwrap().mixer;
        assert!(a.record_arm && !a.input_monitor);
        assert!(!b.record_arm && b.input_monitor);
        assert_eq!(e.is_dirty(), redo);
    }
    e.mark_clean();
    e.execute("mix.record_arm", &json!({"tracks": [a.0], "value": false})).unwrap();
    e.execute("mix.input_monitor", &json!({"tracks": [b.0], "value": false})).unwrap();
    assert!(!e.is_dirty());
    assert!(e.undo());
    assert!(e.is_dirty());
    assert!(e.redo());
    assert!(!e.is_dirty(), "Redo to a saved armed snapshot stays clean after disarming");
}

/// Restoring a missing track never resurrects its historical arm or monitoring flags.
#[test]
fn live_input_states_of_restored_tracks_start_disabled() {
    let mut e = Engine::default();
    e.execute("track.new", &json!({"count": 2})).unwrap();
    let (a, b) = (e.session().tracks[0].id, e.session().tracks[1].id);
    e.execute("mix.record_arm", &json!({"tracks": [a.0], "value": true})).unwrap();
    e.execute("mix.input_monitor", &json!({"tracks": [b.0], "value": true})).unwrap();
    e.execute("track.delete", &json!({"tracks": [a.0]})).unwrap();
    assert!(e.undo());
    let mixer = &e.session().track(a).unwrap().mixer;
    assert!(!mixer.record_arm && !mixer.input_monitor);
    assert!(e.session().track(b).unwrap().mixer.input_monitor);
    assert!(e.redo());
    assert!(e.undo());
    assert!(!e.session().track(a).unwrap().mixer.record_arm);

    e.execute("track.new", &json!({})).unwrap();
    let c = e.session().tracks.last().unwrap().id;
    e.execute("mix.record_arm", &json!({"tracks": [c.0], "value": true})).unwrap();
    e.execute("mix.input_monitor", &json!({"tracks": [c.0], "value": true})).unwrap();
    assert!(e.undo());
    assert!(e.session().track(c).is_none());
    assert!(e.redo());
    let mixer = &e.session().track(c).unwrap().mixer;
    assert!(!mixer.record_arm && !mixer.input_monitor);
    assert!(e.session().track(b).unwrap().mixer.input_monitor);
}

#[test]
fn send_transfer_preserves_routing_settings_and_retargets_all_three_lanes() {
    let mut s = Session::default();
    let source = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Source"));
    let dest = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Destination"));
    let bus = s.add_bus("Effects", ChannelFormat::Stereo);
    let mut e = Engine::new(s);
    e.execute("mix.send", &json!({"track": source.0, "slot": "a", "bus": "Effects", "level_db": -8.5, "pre_fader": true})).unwrap();
    e.execute("mix.send_level", &json!({"track": source.0, "slot": "a", "pan": 0.4, "mute": true})).unwrap();
    for (param, first, last) in [("level", -11.0, -4.0), ("pan", -0.4, 0.2), ("mute", 0.0, 1.0)] {
        for (at, value) in [(10, first), (40, last)] {
            e.execute("automation.set_point", &json!({"track": source.0, "param": format!("send_a_{param}"), "at": at, "value": value})).unwrap();
        }
    }
    // An otherwise empty destination can still have an envelope from an earlier send.
    e.execute("automation.set_point", &json!({"track": dest.0, "param": "send_j_pan", "at": 20, "value": -0.6})).unwrap();
    let undo_before = e.undo_history().len();
    assert!(e.execute("mix.send_copy", &json!({"track": source.0, "slot": "a", "to_track": dest.0, "to_slot": "j"})).is_err());
    assert_eq!(e.undo_history().len(), undo_before);
    let original = e.session().track(source).unwrap().clone();
    assert_eq!(original.mixer.sends[0].as_ref().unwrap().target, soundcraft_model::Route::Bus(bus));

    e.execute("mix.send_copy", &json!({"track": source.0, "slot": "a", "to_track": dest.0, "to_slot": "b"})).unwrap();
    let copied = e.session().track(dest).unwrap().clone();
    assert_eq!(copied.mixer.sends[1], original.mixer.sends[0]);
    e.execute("mix.send_move", &json!({"track": dest.0, "slot": "b", "to_slot": "c"})).unwrap();
    let moved = e.session().track(dest).unwrap();
    assert!(moved.mixer.sends[1].is_none());
    assert_eq!(moved.mixer.sends[2], original.mixer.sends[0]);
    for (before, copy, after) in [
        (AutoParam::SendLevel(0), AutoParam::SendLevel(1), AutoParam::SendLevel(2)),
        (AutoParam::SendPan(0), AutoParam::SendPan(1), AutoParam::SendPan(2)),
        (AutoParam::SendMute(0), AutoParam::SendMute(1), AutoParam::SendMute(2)),
    ] {
        assert_eq!(copied.lane(&copy).unwrap().points, original.lane(&before).unwrap().points);
        assert_eq!(moved.lane(&after).unwrap().points, original.lane(&before).unwrap().points);
        assert!(moved.lane(&copy).is_none());
    }
    assert_eq!(moved.lane(&AutoParam::SendPan(9)), copied.lane(&AutoParam::SendPan(9)));
    assert_eq!(e.session().track(source).unwrap().automation, original.automation);
    assert_eq!(e.undo_history().len(), undo_before + 2);
    assert!(e.undo());
    assert_eq!(e.session().track(dest).unwrap().mixer.sends, copied.mixer.sends);
    assert_eq!(e.session().track(dest).unwrap().automation, copied.automation);
    assert!(e.undo());
    assert!(e.session().track(dest).unwrap().mixer.sends.iter().all(Option::is_none));
}

#[test]
fn captured_automation_writes_only_saved_controls_at_the_new_range() {
    let mut s = Session::default();
    let source = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Automated"));
    let other = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Other"));
    let tr = s.track_mut(source).unwrap();
    tr.mixer.automation_mode = AutomationMode::Read;
    tr.mixer.volume_db = -2.0;
    tr.mixer.pan[0] = 0.75;
    for (param, values) in [(AutoParam::Volume, [-18.0, -6.0, -24.0]), (AutoParam::Pan(0), [-0.5, 0.5, 1.0])] {
        let lane = tr.lane_mut(&param);
        for (at, value) in [100, 300, 1600].into_iter().zip(values) {
            lane.set_point(at, value);
        }
    }
    tr.lane_mut(&AutoParam::Mute).set_point(1200, 1.0);
    let mut e = Engine::new(s);
    e.transport.playing = true;
    e.transport.position = 200;
    let original = e.session_arc();
    let rev = e.revision;
    let capture = e.execute("automation.capture_current", &json!({"track": source.0, "parameters": ["volume", "pan"]})).unwrap();
    assert_eq!(capture, json!({"controls": 2, "at": 200}));
    assert!(std::sync::Arc::ptr_eq(&original, &e.session_arc()));
    assert_eq!(e.revision, rev);
    assert!(!e.can_undo());

    e.execute("mix.volume", &json!({"track": source.0, "db": -1.0})).unwrap();
    e.execute("mix.pan", &json!({"track": source.0, "pan": -0.75})).unwrap();
    e.transport.position = 1200;
    e.execute("edit.select", &json!({"track": other.0, "start": 1000, "end": 1400})).unwrap();
    let before = e.session_arc();
    let history = e.undo_history().len();
    assert_eq!(e.execute("automation.punch_capture", &json!({})).unwrap(), json!({"controls": 2}));
    let old = before.track(source).unwrap();
    assert_eq!(old.mixer.volume_db, -1.0);
    assert_eq!(old.mixer.pan[0], -0.75);
    let current = e.session().track(source).unwrap();
    for (param, captured) in [(AutoParam::Volume, -12.0), (AutoParam::Pan(0), 0.0)] {
        let lane = current.lane(&param).unwrap();
        let previous = old.lane(&param).unwrap();
        for at in [1000, 1399] {
            assert_eq!(lane.value_at(at, 0.0), captured);
        }
        for at in [999, 1400] {
            assert_eq!(lane.value_at(at, 0.0), previous.value_at(at, 0.0));
        }
    }
    assert_eq!(current.lane(&AutoParam::Mute), old.lane(&AutoParam::Mute));
    assert_eq!(e.session().track(other).unwrap().automation, before.track(other).unwrap().automation);
    assert_eq!(e.undo_history().len(), history + 1);
    assert!(e.undo());
    assert_eq!(e.session().track(source).unwrap().automation, old.automation);
    assert_eq!(e.captured_automation_count(), 2);

    e.execute("track.delete", &json!({"tracks": [source.0]})).unwrap();
    let after_delete = e.session_arc();
    let history = e.undo_history().len();
    assert!(e.execute("automation.punch_capture", &json!({"start": 1000, "end": 1400})).is_err());
    assert!(std::sync::Arc::ptr_eq(&after_delete, &e.session_arc()));
    assert_eq!(e.undo_history().len(), history);

    e.replace_session(Session::default());
    assert_eq!(e.captured_automation_count(), 0);
    assert!(e.execute("automation.punch_capture", &json!({"start": 1000, "end": 1400})).is_err());
}

#[test]
fn captured_values_stop_at_each_lanes_own_next_breakpoint() {
    let mut session = Session::default();
    let target = session.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
    let other = session.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
    let track = session.track_mut(target).unwrap();
    track.mixer.automation_mode = AutomationMode::Read;
    for (param, points) in [
        (AutoParam::Volume, [(0, -18.0), (100, -12.0), (300, -8.0), (900, -16.0)]),
        (AutoParam::Pan(0), [(0, 0.25), (100, 0.5), (700, -0.6), (1000, 0.8)]),
    ] {
        for (at, value) in points {
            track.lane_mut(&param).set_point(at, value);
        }
    }
    track.lane_mut(&AutoParam::Mute).set_point(50, 0.0);
    session.track_mut(other).unwrap().lane_mut(&AutoParam::Volume).set_point(500, -3.0);
    session.edit.selection = Range::new(1200, 1400);
    let mut engine = Engine::new(session);
    engine.execute("automation.capture_current", &json!({"track": target, "at": 0, "parameters": ["volume", "pan", "mute"]})).unwrap();
    engine.transport.playing = true;
    engine.transport.position = 100;
    let before = engine.session_arc();
    let history = engine.undo_history().len();
    let result = engine.execute("automation.punch_capture_to_next", &json!({})).unwrap();
    assert_eq!(
        result,
        json!({
            "start": 100, "controls": 2, "skipped": 1,
            "endpoints": [{"track": target, "param": "volume", "end": 300}, {"track": target, "param": "pan", "end": 700}]
        })
    );
    let old = before.track(target).unwrap();
    let updated = engine.session().track(target).unwrap();
    for (param, captured, end) in [(AutoParam::Volume, -18.0, 300), (AutoParam::Pan(0), 0.25, 700)] {
        let original = old.lane(&param).unwrap();
        let lane = updated.lane(&param).unwrap();
        for at in [100, 101, end - 1] {
            assert_eq!(lane.value_at(at, 0.0), captured);
        }
        for at in [0, 50, 99, end, end + 10, 1200] {
            assert!((lane.value_at(at, 0.0) - original.value_at(at, 0.0)).abs() < 1e-6);
        }
        let later = |lane: &AutomationLane| lane.points.iter().copied().filter(|point| point.at >= end).collect::<Vec<_>>();
        assert_eq!(later(lane), later(original));
    }
    assert_eq!(updated.lane(&AutoParam::Mute), old.lane(&AutoParam::Mute));
    assert_eq!(engine.session().track(other).unwrap().automation, before.track(other).unwrap().automation);
    assert_eq!(engine.undo_history().len(), history + 1);
    assert!(engine.undo());
    assert_eq!(engine.session().track(target).unwrap().automation, old.automation);
    assert_eq!(engine.captured_automation_count(), 3);
}

#[test]
fn captured_write_without_a_later_breakpoint_is_a_noop() {
    let mut session = Session::default();
    let target = session.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
    session.track_mut(target).unwrap().lane_mut(&AutoParam::Volume).set_point(100, -12.0);
    session.edit.selection = Range::point(100);
    let mut engine = Engine::new(session);
    engine.execute("automation.capture_current", &json!({"track": target, "parameters": ["volume"]})).unwrap();
    let before = engine.session_arc();
    assert!(engine.execute("automation.punch_capture_to_next", &json!({})).is_err());
    assert!(Arc::ptr_eq(&before, &engine.session_arc()));
    assert!(!engine.can_undo());

    // One writable sample: an explicit start just before the only existing point.
    assert_eq!(engine.execute("automation.punch_capture_to_next", &json!({"start": 99})).unwrap()["controls"], 1);
    let lane = engine.session().track(target).unwrap().lane(&AutoParam::Volume).unwrap();
    assert_eq!(lane.value_at(100, 0.0), -12.0);
    assert!(lane.points.iter().any(|point| point.at == 99));
}

#[test]
fn appending_shown_automation_replaces_only_the_same_saved_control() {
    let mut s = Session::default();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
    let tr = s.track_mut(track).unwrap();
    tr.mixer.volume_db = -5.0;
    tr.mixer.pan[0] = 0.75;
    tr.view = "pan".into();
    let mut e = Engine::new(s);
    assert_eq!(e.execute("automation.capture_current", &json!({"track": track.0})).unwrap()["controls"], 1);
    e.execute("mix.pan", &json!({"track": track.0, "pan": -0.75})).unwrap();
    assert_eq!(e.execute("automation.capture_current", &json!({"track": track.0, "append": true})).unwrap()["controls"], 1);
    assert_eq!(e.execute("automation.capture_current", &json!({"track": track.0, "parameters": ["volume"], "append": true})).unwrap()["controls"], 2);
    e.execute("automation.punch_capture", &json!({"start": 1000, "end": 1001})).unwrap();
    let tr = e.session().track(track).unwrap();
    assert_eq!(tr.lane(&AutoParam::Pan(0)).unwrap().value_at(1000, 0.0), -0.75);
    assert_eq!(tr.lane(&AutoParam::Volume).unwrap().value_at(1000, 0.0), -5.0);
}

#[test]
fn mix_groups_link_matching_plugin_controls_in_the_configured_slot() {
    let mut s = Session::default();
    let source = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Source"));
    let matching = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Matching"));
    let different = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Different"));
    let mut e = Engine::new(s);
    for (track, plugin, gain) in [(source, "gain", -12.0), (matching, "gain", -6.0), (different, "trim", 2.0)] {
        e.execute("mix.insert", &json!({"track": track, "slot": "a", "plugin": plugin, "params": {"gain": gain}})).unwrap();
    }
    e.execute("mix.insert", &json!({"track": matching, "slot": "b", "plugin": "gain", "params": {"gain": 6.0}})).unwrap();
    let gain = |e: &Engine, track: TrackId, slot: usize| e.session().track(track).unwrap().mixer.inserts[slot].as_ref().unwrap().params["gain"];
    let group = e.execute("track.group", &json!({"tracks": [source, matching, different], "insert_params": ["a"]})).unwrap()["group"].clone();
    let undo = e.undo_history().len();
    let different_insert = e.session().track(different).unwrap().mixer.inserts[0].clone();
    let other_slot = e.session().track(matching).unwrap().mixer.inserts[1].clone();
    e.execute("mix.insert_param", &json!({"track": source, "slot": "a", "param": "gain", "value": -9.0})).unwrap();
    assert_eq!(gain(&e, source, 0), -9.0);
    assert_eq!(gain(&e, matching, 0), -9.0);
    assert_eq!(e.session().track(different).unwrap().mixer.inserts[0], different_insert);
    assert_eq!(e.session().track(matching).unwrap().mixer.inserts[1], other_slot);
    assert_eq!(e.undo_history().len(), undo + 1);
    assert!(e.undo());
    assert_eq!(gain(&e, source, 0), -12.0);
    assert_eq!(gain(&e, matching, 0), -6.0);
    assert!(e.redo());
    assert_eq!(gain(&e, matching, 0), -9.0);

    e.execute("track.group_modify", &json!({"group": group, "insert_params": []})).unwrap();
    e.execute("mix.insert_param", &json!({"track": matching, "slot": "a", "param": "gain", "value": -3.0})).unwrap();
    assert_eq!(gain(&e, matching, 0), -3.0);
    assert_eq!(gain(&e, source, 0), -9.0);
}

#[test]
fn mix_groups_link_send_level_changes_by_slot_and_preserve_offsets() {
    use soundcraft_model::Route;
    let mut s = Session::default();
    let first = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("First"));
    let second = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Second"));
    let missing = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Unassigned"));
    let bus = s.add_bus("Send", ChannelFormat::Stereo);
    for (id, level) in [(first, -12.0), (second, -18.0)] {
        let track = s.track_mut(id).unwrap();
        track.mixer.volume_db = level / 2.0;
        for slot in 0..2 {
            let mut send = SendSlot::new(Route::Bus(bus));
            send.level_db = level + 3.0 * slot as f32;
            track.mixer.sends[slot] = Some(send);
            track.lane_mut(&AutoParam::SendLevel(slot as u8)).set_point(0, level);
        }
    }
    let before = s.clone();
    let mut e = Engine::new(s);
    let group = e.execute("track.group", &json!({"tracks": [first, second, missing], "send_levels": ["a"]})).unwrap()["group"].clone();
    let history = e.undo_history().len();
    e.execute("mix.send_level", &json!({"track": first, "slot": "a", "db": -7.0})).unwrap();
    let level = |e: &Engine, id: TrackId, slot: usize| {
        e.session().track(id).unwrap().mixer.sends.get(slot).and_then(Option::as_ref).map(|send| send.level_db)
    };
    assert_eq!(level(&e, first, 0), Some(-7.0));
    assert_eq!(level(&e, second, 0), Some(-13.0));
    assert_eq!(level(&e, missing, 0), None);
    for track in [first, second] {
        let now = e.session().track(track).unwrap();
        let old = before.track(track).unwrap();
        assert_eq!(now.mixer.volume_db, old.mixer.volume_db);
        assert_eq!(now.mixer.sends[1], old.mixer.sends[1]);
        assert_eq!(now.automation, old.automation);
    }
    assert_eq!(e.undo_history().len(), history + 1);
    assert!(e.undo());
    assert_eq!(level(&e, first, 0), Some(-12.0));
    assert_eq!(level(&e, second, 0), Some(-18.0));

    assert!(e.execute("track.group_modify", &json!({"group": group, "send_levels": ["k"]})).is_err());
    e.execute("track.group_modify", &json!({"group": group, "send_levels": ["b"]})).unwrap();
    e.execute("mix.send_level", &json!({"track": first, "slot": "a", "db": -7.0})).unwrap();
    assert_eq!(level(&e, second, 0), Some(-18.0));
    e.execute("mix.send_level", &json!({"track": second, "slot": "b", "db": -11.0})).unwrap();
    assert_eq!(level(&e, first, 1), Some(-5.0));
    e.execute("track.group_toggle", &json!({"group": group})).unwrap();
    e.execute("mix.send_level", &json!({"track": second, "slot": "b", "db": -6.0})).unwrap();
    assert_eq!(level(&e, first, 1), Some(-5.0));
}

#[test]
fn current_mix_snapshot_changes_only_selected_send_settings() {
    let mut s = Session::default();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
    let bus = s.add_bus("Shared", ChannelFormat::Stereo);
    let tr = s.track_mut(track).unwrap();
    for slot in 0..3 {
        let mut send = SendSlot::new(soundcraft_model::Route::Bus(bus));
        send.level_db = -3.0 - slot as f32;
        send.pan = 0.25;
        tr.mixer.sends[slot] = Some(send);
        tr.lane_mut(&AutoParam::SendLevel(slot as u8)).set_point(12, -25.0);
    }
    tr.mixer.volume_db = -2.0;
    tr.lane_mut(&AutoParam::Volume).set_point(10, -16.0);
    tr.lane_mut(&AutoParam::Volume).set_point(50, -8.0);
    tr.lane_mut(&AutoParam::Mute).set_point(0, 0.0);
    tr.lane_mut(&AutoParam::Mute).set_point(30, 1.0);
    let automation = tr.automation.clone();
    let previous = tr.mixer.sends.clone();
    let mut e = Engine::new(s);
    e.transport.playing = true;
    e.transport.position = 30;
    e.execute("mix.copy_current_to_sends", &json!({"track": track.0, "sends": ["a", "b"], "parameters": ["volume", "mute"]})).unwrap();
    let tr = e.session().track(track).unwrap();
    for slot in 0..2 {
        let send = tr.mixer.sends[slot].as_ref().unwrap();
        assert_eq!(send.level_db, -12.0);
        assert!(send.mute);
        assert_eq!(send.pan, 0.25);
    }
    assert_eq!(tr.mixer.sends[2], previous[2]);
    assert_eq!(tr.automation, automation);
    let history = e.undo_history().len();
    let current = tr.mixer.sends.clone();
    assert!(e.execute("mix.copy_current_to_sends", &json!({"track": track.0, "sends": ["a", "j"]})).is_err());
    assert_eq!(e.undo_history().len(), history);
    assert_eq!(e.session().track(track).unwrap().mixer.sends, current);
    assert!(e.undo());
    assert_eq!(e.session().track(track).unwrap().mixer.sends, previous);
}

#[test]
fn copy_to_send_replaces_pan_and_mute_curves_without_touching_level() {
    let mut s = Session::default();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Source"));
    let stereo = s.add_bus("Stereo", ChannelFormat::Stereo);
    let mono = s.add_bus("Mono", ChannelFormat::Mono);
    let tr = s.track_mut(track).unwrap();
    tr.mixer.sends[0] = Some(SendSlot::new(soundcraft_model::Route::Bus(stereo)));
    tr.mixer.sends[1] = Some(SendSlot::new(soundcraft_model::Route::Bus(mono)));
    for (param, points) in [
        (AutoParam::Pan(0), [(10, -0.75), (70, 0.5), (115, 0.1)]),
        (AutoParam::Mute, [(0, 0.0), (20, 1.0), (105, 0.0)]),
        (AutoParam::SendLevel(0), [(2, -18.0), (52, -11.0), (88, -14.0)]),
        (AutoParam::SendPan(0), [(1, 0.25), (22, 0.1), (140, -0.1)]),
        (AutoParam::SendMute(0), [(1, 1.0), (30, 0.0), (150, 1.0)]),
    ] {
        let lane = tr.lane_mut(&param);
        for (at, value) in points {
            lane.set_point(at, value);
        }
    }

    let original = tr.automation.clone();
    let sends = tr.mixer.sends.clone();
    let mut e = Engine::new(s);
    let undo_before = e.undo_history().len();
    assert!(e.execute("automation.copy_to_send", &json!({"track": track.0, "sends": ["a", "b"], "parameters": ["pan", "mute"]})).is_err());
    assert_eq!(e.session().track(track).unwrap().automation, original);
    assert_eq!(e.undo_history().len(), undo_before);

    e.execute("automation.copy_to_send", &json!({"track": track.0, "send": "a", "parameters": ["pan", "mute"]})).unwrap();
    let tr = e.session().track(track).unwrap();
    assert_eq!(tr.lane(&AutoParam::SendPan(0)).unwrap().points, tr.lane(&AutoParam::Pan(0)).unwrap().points);
    assert_eq!(tr.lane(&AutoParam::SendMute(0)).unwrap().points, tr.lane(&AutoParam::Mute).unwrap().points);
    let level = original.iter().find(|lane| lane.param == AutoParam::SendLevel(0)).unwrap();
    assert_eq!(tr.lane(&AutoParam::SendLevel(0)), Some(level));
    assert_eq!(tr.mixer.sends, sends);
    assert!(tr.lane(&AutoParam::SendPan(1)).is_none());
    assert!(e.undo());
    assert_eq!(e.session().track(track).unwrap().automation, original);
}

#[test]
fn copy_pan_to_send_rejects_a_stereo_source_with_two_panners() {
    let mut s = Session::default();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, None);
    let bus = s.add_bus("Stereo", ChannelFormat::Stereo);
    let tr = s.track_mut(track).unwrap();
    tr.mixer.sends[0] = Some(SendSlot::new(soundcraft_model::Route::Bus(bus)));
    tr.lane_mut(&AutoParam::Pan(0)).set_point(12, -0.75);
    tr.lane_mut(&AutoParam::Pan(1)).set_point(12, 0.5);
    let mut e = Engine::new(s);
    assert!(e.execute("automation.copy_to_send", &json!({"track": track.0, "send": "a", "parameters": ["pan"]})).is_err());
    assert!(e.session().track(track).unwrap().lane(&AutoParam::SendPan(0)).is_none());
}

#[test]
fn automation_track_safe_persists_independently_of_mode_and_explicit_lane_edits() {
    use soundcraft_model::{AUTOMATION_SUSPENDED, AutomationMode, ChannelFormat, Session, TrackKind, automation_write_safe};

    let mut engine = Engine::default();
    let first = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, None);
    let second = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, None);
    engine.execute("mix.automation_mode", &json!({"tracks": [first, second], "mode": "write"})).unwrap();
    engine.execute("automation.track_safe", &json!({"track": first, "value": true})).unwrap();
    let flags = engine.execute("automation.track_safe", &json!({"tracks": [first, second]})).unwrap();
    assert_eq!(flags["tracks"], json!([{"track": first, "safe": true}, {"track": second, "safe": false}]));
    engine.execute("automation.set_point", &json!({"track": first, "at": 0, "value": -12.0})).unwrap();
    let mute = json!({"track": first, "start": 0, "end": 100, "muted": true});
    assert!(engine.execute("automation.write_mute_run", &mute).is_err());
    engine.execute("setup.reset_edit_state", &json!({})).unwrap();
    let reopened = Session::from_json(&engine.session().to_json().unwrap()).unwrap();
    assert!(automation_write_safe(&reopened.edit, first));
    assert!(!automation_write_safe(&reopened.edit, second));
    assert!(!reopened.edit.flag(AUTOMATION_SUSPENDED));
    let track = reopened.track(first).unwrap();
    assert_eq!(track.mixer.automation_mode, AutomationMode::Write);
    assert_eq!(track.lane(&AutoParam::Volume).unwrap().value_at(0, 0.0), -12.0);
    assert!(track.lane(&AutoParam::Mute).is_none());
}

#[test]
fn exclusive_audio_arming_disarms_other_audio_tracks_but_leaves_midi_armed() {
    let mut engine = Engine::default();
    let a = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("A"));
    let b = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("B"));
    let midi = engine.session_mut().add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Keys"));
    engine.execute("mix.record_arm", &json!({"tracks": [a, midi], "value": true})).unwrap();
    engine.execute("mix.record_arm", &json!({"tracks": [b], "value": true})).unwrap();
    let armed = |e: &Engine, id| e.session().track(id).unwrap().mixer.record_arm;
    assert!(armed(&engine, a) && armed(&engine, b), "latched arming leaves both audio tracks armed");
    engine.execute("options.record_arm_exclusive", &json!({"value": true})).unwrap();
    engine.execute("mix.record_arm", &json!({"tracks": [b], "value": true})).unwrap();
    let armed = |e: &Engine, id| e.session().track(id).unwrap().mixer.record_arm;
    assert!(!armed(&engine, a), "exclusive arming disarms the previous audio track");
    assert!(armed(&engine, b));
    assert!(armed(&engine, midi), "an armed MIDI track is not an audio track");
}

#[test]
fn overlap_preservation_preferences_are_independent_and_default_off() {
    let mut engine = Engine::default();
    assert_eq!(engine.execute("mix.overlap_to_playlist", &json!({})).unwrap(), json!({"editing":false,"recording":false}));
    engine.execute("mix.overlap_to_playlist", &json!({"editing":true})).unwrap();
    assert_eq!(engine.execute("mix.overlap_to_playlist", &json!({})).unwrap(), json!({"editing":true,"recording":false}));
    engine.execute("mix.overlap_to_playlist", &json!({"recording":true})).unwrap();
    assert_eq!(engine.execute("mix.overlap_to_playlist", &json!({})).unwrap(), json!({"editing":true,"recording":true}));
    assert!(engine.execute("mix.overlap_to_playlist", &json!({"editing": "yes"})).is_err());
}

#[test]
fn a_two_voice_limit_follows_track_order_and_releases_a_disabled_voice() {
    let mut session = Session::default();
    let mut tracks = Vec::new();
    for (index, (name, level)) in [("Low", 0.1f32), ("Mid", 0.2), ("High", 0.4)].into_iter().enumerate() {
        let source = SourceId(920 + index as u64);
        session.pool.insert(source, Arc::new(SourceAudio::new(AudioBuffer { sample_rate: 48_000, channels: vec![vec![level; 512]] })));
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(name));
        let clip = Clip::audio(session.new_clip_id(), name, source, 0, 0, 512);
        session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
        tracks.push(track);
    }
    let [low, mid, high] = tracks.as_slice() else { panic!("three tracks") };
    let mut engine = Engine::new(session);
    engine.execute("mix.voice_limit", &json!({"limit":2})).unwrap();
    let status = engine.execute("mix.voice_status", &json!({"at":0,"frames":128})).unwrap();
    assert_eq!(status["assigned"], json!([low, mid]));
    assert_eq!(status["waiting"], json!([high]));

    let peak = |engine: &mut Engine| {
        let out = soundcraft_mix::render_range(engine.session(), Range::new(0, 128), 128);
        out.iter().flatten().fold(0.0f32, |peak, sample| peak.max(sample.abs()))
    };
    let limited = peak(&mut engine);
    engine.execute("mix.voice_limit", &json!({"limit":0})).unwrap();
    let unlimited = peak(&mut engine);
    assert!(limited < unlimited, "the waitlisted track is silent: {limited} vs {unlimited}");
    engine.execute("mix.voice_limit", &json!({"limit":2})).unwrap();

    engine.execute("track.move", &json!({"track":high,"to":0})).unwrap();
    let status = engine.execute("mix.voice_status", &json!({"at":0,"frames":128})).unwrap();
    assert_eq!(status["assigned"], json!([high, low]));
    assert_eq!(status["waiting"], json!([mid]));

    let before = engine.session().track(*mid).unwrap().mixer.clone();
    engine.execute("mix.voice_off", &json!({"tracks":[low],"value":true})).unwrap();
    let status = engine.execute("mix.voice_status", &json!({"at":0,"frames":128})).unwrap();
    assert_eq!(status["off"], json!([low]));
    assert_eq!(status["assigned"], json!([high, mid]));
    assert_eq!(status["waiting"], json!([]));
    let after = engine.session().track(*mid).unwrap().mixer.clone();
    assert_eq!(
        (after.volume_db, after.input.clone(), after.output.clone(), after.inserts.len()),
        (before.volume_db, before.input, before.output, before.inserts.len())
    );
    assert_eq!(before.record_arm, after.record_arm, "voice allocation does not change record arming");
}
