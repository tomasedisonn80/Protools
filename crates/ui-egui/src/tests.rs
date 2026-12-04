use super::{Services, SoundApp, automation_step_due};
use serde_json::json;
use soundcraft_model::TrackId;

#[test]
fn new_session_stops_playback_and_the_old_clock() {
    for (command, params) in [
        ("session.new", json!({"name": "New project", "sample_rate": 96_000})),
        ("session.new", json!({"template": "demo"})),
        ("session.close", json!({})),
    ] {
        let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
        app.run("transport.play", json!({"from": 48_000})).unwrap();
        app.handle_transport(0.25);
        assert!(app.is_playing());
        assert!(app.position() > 48_000);
        app.run(command, params).unwrap();
        let insertion = app.engine.session().edit.selection.start;
        app.handle_transport(0.25);
        assert!(!app.is_playing(), "{command}");
        assert_eq!(app.position(), insertion, "{command}");
        assert_eq!(app.engine.transport.position, insertion, "{command}");
        app.handle_transport(0.25);
        assert_eq!(app.engine.transport.position, insertion, "the old clock must stay stopped");
        app.run("transport.play", json!({})).unwrap();
        app.handle_transport(0.25);
        assert!(app.is_playing());
        assert_eq!(app.position(), insertion + i64::from(app.engine.session().sample_rate.hz()) / 4);
    }
}

#[test]
fn the_status_names_a_plugin_the_engine_took_out() {
    use soundcraft_model::{ChannelFormat, Insert, TrackKind};
    let mut s = soundcraft_model::Session::default();
    let t = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Vox"));
    s.track_mut(t).unwrap().mixer.inserts[3] = Some(Insert::new("gain"));
    let msg = super::failed_plugin_status(&s, t, 3).unwrap();
    assert!(msg.starts_with("Gain on Vox put out invalid audio"), "{msg}");
    assert_eq!(super::failed_plugin_status(&s, t, 0), None);
    assert_eq!(super::failed_plugin_status(&s, t, soundcraft_mix::INSTRUMENT_SLOT), None);
}

#[test]
fn replacing_the_session_drops_the_midi_note_selection() {
    for command in ["session.new", "session.close"] {
        let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
        let clip = soundcraft_model::ClipId(1);
        app.midi.selected = [0, 1].map(|index| crate::midi_editor::NoteRef { clip, index }).to_vec();
        app.midi.clip = Some(clip);
        app.run(command, json!({})).unwrap();
        assert!(app.midi.selected.is_empty() && app.midi.clip.is_none(), "{command}");
    }
}

#[test]
fn new_session_cancels_play_queued_before_the_next_frame() {
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    app.run("transport.play", json!({})).unwrap();
    app.run("session.new", json!({})).unwrap();
    app.handle_transport(0.25);
    assert!(!app.is_playing());
    assert_eq!(app.engine.transport.position, 0);
}

#[test]
fn play_from_starts_at_from_regardless_of_the_selection() {
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    app.run("edit.select", json!({"tracks": ["Kick"], "start": 7_632_000, "end": 7_680_000})).unwrap();
    app.run("transport.play", json!({"from": 4_560_000})).unwrap();
    app.handle_transport(0.25);
    assert!(app.is_playing());
    assert_eq!(app.engine.transport.position, 4_560_000 + 12_000);

    app.run("transport.play", json!({"from": 96_000})).unwrap();
    app.handle_transport(0.25);
    assert!(app.is_playing());
    assert_eq!(app.engine.transport.position, 96_000 + 12_000);
}

#[test]
fn play_from_while_looping_drops_the_selection_loop() {
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    app.run("options.loop_playback", json!({"value": true})).unwrap();
    app.run("edit.select", json!({"tracks": ["Kick"], "start": 96_000, "end": 144_000})).unwrap();
    app.run("transport.play", json!({})).unwrap();
    app.handle_transport(0.25);
    assert!(app.is_playing());
    app.run("transport.play", json!({"from": 480_000})).unwrap();
    app.handle_transport(0.25);
    app.handle_transport(0.25);
    assert!(app.is_playing());
    assert_eq!(app.engine.transport.position, 480_000 + 24_000);
}

#[test]
fn record_with_nothing_armed_says_what_to_do() {
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    app.run("transport.record", json!({})).unwrap();
    app.handle_transport(0.25);
    assert!(!app.is_playing() && !app.engine.transport.recording);
    assert!(app.record_hint().is_some_and(|why| why.contains("Track › New")), "{:?}", app.record_hint());

    app.run("track.new", json!({"count": 1, "format": "mono"})).unwrap();
    app.run("transport.record", json!({})).unwrap();
    app.handle_transport(0.25);
    assert!(app.record_hint().is_some_and(|why| why.contains("R button")), "{:?}", app.record_hint());
    assert_eq!(Some(app.ui.status.as_str()), app.record_hint());
    app.last_frame = Some(5.0);
    assert_eq!(app.record_hint(), None, "the hint shows for a few seconds");

    app.last_frame = None;
    app.run("transport.record", json!({})).unwrap();
    app.handle_transport(0.25);
    app.run("mix.record_arm", json!({})).unwrap();
    assert_eq!(app.record_hint(), None, "arming a track answers the hint");
}

#[test]
fn a_hidden_window_still_autosaves() {
    let dir = std::env::temp_dir().join(format!("soundcraft-hidden-autosave-{}", std::process::id()));
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    app.autosave_dir = Some(dir.clone());
    app.run("track.new", json!({"count": 1, "format": "mono"})).unwrap();
    app.last_autosave = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(121));
    let hidden = egui::ViewportInfo { minimized: Some(true), ..Default::default() };
    let raw = egui::RawInput { viewports: [(egui::ViewportId::ROOT, hidden)].into_iter().collect(), ..Default::default() };
    let _ = egui::Context::default().run_logic(&raw, |ctx| app.logic(ctx));
    assert!(app.latest_autosave().is_some());
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn scheduled_checkpoints_keep_dirty_history_and_stop_when_disabled() {
    use soundcraft_engine::{Engine, autosave, io};
    use soundcraft_model::Session;
    use std::time::Duration;

    let dir = autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-checkpoints-test").unwrap();
    let ctx = egui::Context::default();
    let mut app = SoundApp::new(Engine::new(Session::default()), None, Services::default());
    app.autosave_dir = Some(dir.clone());
    let tick = |app: &mut SoundApp, seconds| {
        app.advance_test_clock(Duration::from_secs(seconds));
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.logic(ctx));
        if let Some(writer) = &app.autosaver {
            writer.flush().unwrap();
        }
    };
    let history = || {
        let root = dir.join("Checkpoints");
        if !root.is_dir() {
            return Vec::new();
        }
        let mut counts: Vec<_> = std::fs::read_dir(root)
            .unwrap()
            .map(|entry| {
                let path = entry.unwrap().path().join("session.scraft");
                let mut reopened = Engine::new(Session::default());
                assert!(io::open_session(&mut reopened, path).unwrap().is_empty());
                reopened.session().tracks.len()
            })
            .collect();
        counts.sort_unstable();
        counts
    };
    assert_eq!(app.run("ui.session_checkpoints", json!({})).unwrap(), json!({"enabled": false, "minutes": 5, "keep_backups": 10}));
    assert!(app.run("ui.session_checkpoints", json!({"enabled": true, "minutes": 0})).is_err());
    assert!(!app.ui.historical_checkpoints.enabled);
    app.run("ui.session_checkpoints", json!({"enabled": true, "minutes": 1})).unwrap();
    let saved: crate::UiState = serde_json::from_str(&serde_json::to_string(&app.ui).unwrap()).unwrap();
    assert_eq!(saved.historical_checkpoints, app.ui.historical_checkpoints);
    let starting_tracks = app.engine.session().tracks.len();
    app.run("track.new", json!({"name": "First checkpoint"})).unwrap();
    tick(&mut app, 0);
    tick(&mut app, 59);
    assert!(history().is_empty());
    tick(&mut app, 1);
    assert_eq!(history(), [starting_tracks + 1]);
    app.run("track.new", json!({"name": "Second checkpoint"})).unwrap();
    tick(&mut app, 60);
    assert_eq!(history(), [starting_tracks + 1, starting_tracks + 2]);
    tick(&mut app, 60);
    assert_eq!(history(), [starting_tracks + 1, starting_tracks + 2]);
    app.run("ui.session_checkpoints", json!({"enabled": false})).unwrap();
    app.run("track.new", json!({"name": "After disabling"})).unwrap();
    tick(&mut app, 120);
    assert_eq!(history(), [starting_tracks + 1, starting_tracks + 2]);
    assert!(app.engine.is_dirty());
    assert!(app.engine.path.is_none());
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn numbered_session_backups_keep_the_configured_latest_versions() {
    use soundcraft_engine::{Engine, autosave};
    use soundcraft_model::Session;

    let dir = autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-backup-retention-test").unwrap();
    let path = dir.join("Song.scraft");
    let backups = dir.join("Backups");
    std::fs::create_dir(&backups).unwrap();
    std::fs::write(backups.join("Other backup 1.scraft"), "other project").unwrap();
    std::fs::write(backups.join("Song backup 0001.scraft"), "unmanaged file").unwrap();
    let mut app = SoundApp::new(Engine::new(Session::default()), None, Services::default());
    assert_eq!(app.run("ui.session_checkpoints", json!({"keep_backups": 3})).unwrap()["keep_backups"], 3);
    assert!(app.run("ui.session_checkpoints", json!({"keep_backups": 0})).is_err());
    let saved: crate::UiState = serde_json::from_str(&serde_json::to_string(&app.ui).unwrap()).unwrap();
    assert_eq!(saved.historical_checkpoints.keep_backups, 3);

    app.run("session.save_as", json!({"path": path})).unwrap();
    let old = std::fs::read(&path).unwrap();
    let mut versions = vec![old];
    for number in 1..=5 {
        app.run("track.new", json!({"name": format!("Version {number}")})).unwrap();
        app.run("session.save", json!({})).unwrap();
        versions.push(std::fs::read(&path).unwrap());
    }

    for number in 2..=6 {
        let backup = backups.join(format!("Song backup {number}.scraft"));
        if number >= 4 {
            assert_eq!(std::fs::read(backup).unwrap(), versions[number - 2]);
        } else {
            assert!(!backup.exists());
        }
    }
    assert_eq!(std::fs::read_to_string(backups.join("Other backup 1.scraft")).unwrap(), "other project");
    assert_eq!(std::fs::read_to_string(backups.join("Song backup 0001.scraft")).unwrap(), "unmanaged file");
    std::fs::remove_dir_all(dir).unwrap();
}

/// A clean demo session with its autosave folder, and an editor gesture still open on Keys
/// when `gesture` is set (its state hasn't reached the session yet).
fn app_with_editor_gesture(name: &str, gesture: bool) -> (SoundApp, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("soundcraft-{name}-{}-{gesture}", std::process::id()));
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    app.autosave_dir = Some(dir.clone());
    if gesture {
        let keys = app.engine.session().track_by_name("Keys").unwrap().id;
        app.editor_states.push((keys, soundcraft_mix::INSTRUMENT_SLOT));
    }
    assert!(!app.engine.is_dirty());
    (app, dir)
}

#[test]
fn an_open_plugin_editor_gesture_is_autosaved() {
    for gesture in [false, true] {
        let (mut app, dir) = app_with_editor_gesture("gesture-autosave", gesture);
        app.last_autosave = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(121));
        app.autosave();
        assert_eq!(app.latest_autosave().is_some(), gesture);
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn closing_during_a_plugin_editor_gesture_keeps_the_autosave() {
    for gesture in [false, true] {
        let (mut app, dir) = app_with_editor_gesture("gesture-close", gesture);
        app.close_autosave();
        assert_eq!(app.latest_autosave().is_some(), gesture);
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn session_reset_does_not_apply_old_stop_edits_to_the_new_session() {
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    app.run("transport.play", json!({"from": 48_000})).unwrap();
    app.handle_transport(0.25);
    let mut session = soundcraft_model::Session::default();
    session.edit.selection = soundcraft_time::Range::new(12_000, 24_000);
    session.edit.insertion_follows_playback = true;
    session.edit.scrolling = "after_playback".into();
    let selection = session.edit.selection;
    app.engine.replace_session(session);
    app.handle_transport(0.25);
    assert!(!app.is_playing());
    assert_eq!(app.engine.session().edit.selection, selection);
    assert_eq!(app.position(), selection.start);
    assert_eq!(app.engine.session().edit.zoom.scroll, 0);
    assert!(!app.engine.is_dirty());
}

#[test]
fn clear_all_clip_indicators_clears_every_meter() {
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    let kick = app.engine.session().track_by_name("Kick").unwrap().id;
    app.meters.entry(kick).or_default().clip = true;
    app.main_meter.clip = true;
    app.run("track.clear_clip_indicators", json!({})).unwrap();
    assert!(!app.meters[&kick].clip && !app.main_meter.clip);
}

#[test]
fn automation_first_pass_after_start_is_due_without_overflow() {
    // `last_write_at` starts (and resets) at `i64::MIN`: the previous
    // `(pos - last).abs()` panicked here in debug builds.
    assert!(automation_step_due(0, i64::MIN, 960));
    assert!(automation_step_due(48_000, i64::MIN, 960));
}

#[test]
fn automation_write_throttles_to_step() {
    assert!(!automation_step_due(1_000, 900, 960));
    assert!(automation_step_due(2_000, 900, 960));
}

#[test]
fn automation_write_fires_after_loop_wrap() {
    assert!(automation_step_due(0, 1_000_000, 960));
}

/// Write-mode passes replace automation only along the stretches they play; skipped jumps keep the old ride, and
/// stop writes the last point.
#[test]
fn a_write_pass_replaces_the_automation_it_plays_over() {
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    let fader = app.engine.session().track_by_name("Kick").unwrap().mixer.volume_db;
    let q = i64::from(app.engine.session().sample_rate.hz()) / 4;
    // The old ride: a point every 10 ms for 3 s.
    for at in (0..12 * q).step_by(usize::try_from(q / 25).unwrap()) {
        app.run("automation.set_point", json!({"track": "Kick", "at": at, "value": -30.0})).unwrap();
    }
    app.run("mix.automation_mode", json!({"tracks": ["Kick"], "mode": "write"})).unwrap();
    app.run("transport.locate", json!({"at": 0})).unwrap();
    app.run("transport.play", json!({})).unwrap();
    // Passes a quarter second apart, sparse like a covered window's.
    let pass = |app: &mut SoundApp| {
        app.handle_transport(0.25);
        app.write_automation();
    };
    pass(&mut app);
    pass(&mut app);
    // Two jumps: the stretches they skip keep the old ride.
    app.run("transport.locate", json!({"at": 4 * q})).unwrap();
    pass(&mut app);
    app.run("edit.select", json!({"tracks": ["Kick"], "start": 7 * q, "end": 11 * q})).unwrap();
    app.run("transport.play_selection", json!({})).unwrap();
    pass(&mut app);
    app.handle_transport(0.25);
    app.run("transport.stop", json!({})).unwrap();
    app.handle_transport(0.0);
    app.write_automation();
    let lane = app.engine.session().track_by_name("Kick").unwrap().lane(&soundcraft_model::AutoParam::Volume).unwrap();
    let values = |from, to| lane.points.iter().filter(|p| (from..=to).contains(&p.at)).map(|p| p.value).collect::<Vec<_>>();
    assert_eq!(values(q, 2 * q), [fader; 2]);
    assert_eq!(lane.value_at(3 * q, 0.0), -30.0);
    assert_eq!(lane.value_at(6 * q, 0.0), -30.0);
    // Stop writes the last point, at 9q.
    assert_eq!(values(8 * q, 9 * q), [fader; 2]);
    assert_eq!(lane.value_at(10 * q, 0.0), -30.0);
}

/// Automation pass writes and the fader ride driving them collapse into one undo step.
#[test]
fn a_pass_and_the_fader_ride_driving_it_are_one_undo_step() {
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    let kick = app.engine.session().track_by_name("Kick").unwrap().id;
    app.run("mix.automation_mode", json!({"tracks": ["Kick"], "mode": "write"})).unwrap();
    app.run("transport.play", json!({})).unwrap();
    let steps = app.engine.undo_history().len();
    for frame in 0..60 {
        app.handle_transport(1.0 / 60.0);
        app.write_automation();
        // What the Mix window's fader sends while it is dragged.
        let db = -10.0 + frame as f32 / 10.0;
        app.engine.execute_merged("mix.volume", &json!({"track": kick.0, "db": db}), &format!("fader:{}", kick.0)).unwrap();
    }
    app.run("transport.stop", json!({})).unwrap();
    app.handle_transport(0.0);
    app.write_automation();
    assert_eq!(app.engine.undo_history().len(), steps + 1);
}

#[test]
fn automation_write_pass_switches_only_tracks_that_wrote() {
    use soundcraft_model::{AutoParam, AutomationMode};
    for (setting, expected) in [("touch", AutomationMode::Touch), ("latch", AutomationMode::Latch), ("no_change", AutomationMode::Write)] {
        let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
        app.run("ui.set", json!({"after_write": setting})).unwrap();
        app.run("mix.automation_mode", json!({"tracks": ["Kick", "Snare"], "mode": "write"})).unwrap();
        app.run("track.make_inactive", json!({"track": "Snare", "inactive": true})).unwrap();
        app.run("transport.play", json!({})).unwrap();
        let start = app.engine.undo_history().len();
        app.handle_transport(0.1);
        app.write_automation();
        app.run("transport.stop", json!({})).unwrap();
        app.handle_transport(0.0);
        let kick = app.engine.session().track_by_name("Kick").unwrap();
        let snare = app.engine.session().track_by_name("Snare").unwrap();
        assert_eq!(kick.mixer.automation_mode, expected);
        assert_eq!(snare.mixer.automation_mode, AutomationMode::Write);
        assert!(snare.lane(&AutoParam::Volume).is_none());
        assert_eq!(app.engine.undo_history().len(), start + 1);
    }
}

#[test]
fn automation_suspend_blocks_pass_writes_and_resumes_without_bridging_the_gap() {
    use soundcraft_model::{AutoParam, AutomationMode};
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    let kick = app.engine.session().track_by_name("Kick").unwrap().id;
    app.run("mix.automation_mode", json!({"track": kick.0, "mode": "touch"})).unwrap();
    let gap = app.engine.session().sample_rate.samples(0.2);
    app.run("automation.set_point", json!({"track": kick.0, "at": gap, "value": -20.0})).unwrap();
    app.run("transport.play", json!({})).unwrap();
    app.pointer_down = true;
    app.gesture = Some(super::Gesture::Fader { track: kick, start_db: 0.0 });
    app.handle_transport(0.1);
    app.write_automation();

    app.run("automation.suspend", json!({"value": true})).unwrap();
    let lane = app.engine.session().track(kick).unwrap().lane(&AutoParam::Volume).unwrap().clone();
    app.run("mix.volume", json!({"track": kick.0, "db": -6.0})).unwrap();
    app.handle_transport(0.2);
    app.write_automation();
    let track = app.engine.session().track(kick).unwrap();
    assert_eq!(track.lane(&AutoParam::Volume).unwrap(), &lane);
    assert_eq!(track.mixer.automation_mode, AutomationMode::Touch);
    assert_eq!(app.run("automation.suspend", json!({})).unwrap()["value"], true);

    app.run("automation.suspend", json!({"value": false})).unwrap();
    app.handle_transport(0.1);
    app.write_automation();
    let resumed = app.engine.session().track(kick).unwrap().lane(&AutoParam::Volume).unwrap();
    assert!(resumed.points.iter().any(|p| p.at > gap && p.value == -6.0));
    assert!(resumed.points.iter().any(|p| p.at == gap && p.value == -20.0));
}

#[test]
fn automation_write_enable_disarms_one_type_without_interleaving_or_stopping_the_other() {
    use soundcraft_model::AutoParam;
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    let lead = app.engine.session().track_by_name("Lead").unwrap().id;
    let gap = app.engine.session().sample_rate.samples(0.3);
    app.run("automation.set_point", json!({"track": lead.0, "param": "volume", "at": gap, "value": -23.0})).unwrap();
    app.run("mix.automation_mode", json!({"track": lead.0, "mode": "write"})).unwrap();
    app.run("transport.play", json!({})).unwrap();
    let step = |app: &mut SoundApp| {
        app.handle_transport(0.1);
        app.write_automation();
    };
    let lane = |app: &SoundApp, param: AutoParam| app.engine.session().track(lead).unwrap().lane(&param).unwrap().clone();
    step(&mut app);
    let volume = lane(&app, AutoParam::Volume);
    let send = lane(&app, AutoParam::SendLevel(0));
    let disabled_at = app.engine.transport.position;
    app.run("automation.write_enable", json!({"type": "volume", "value": false})).unwrap();
    assert_eq!(app.run("automation.write_enable", json!({"type": "volume"})).unwrap()["value"], false);
    step(&mut app);
    step(&mut app);
    step(&mut app);
    assert!(app.is_playing());
    assert!(app.engine.transport.position > disabled_at);
    assert_eq!(lane(&app, AutoParam::Volume), volume);
    assert!(lane(&app, AutoParam::SendLevel(0)).points.len() > send.points.len());

    app.run("automation.write_enable", json!({"type": "volume", "value": true})).unwrap();
    step(&mut app);
    let resumed_volume = lane(&app, AutoParam::Volume);
    assert!(resumed_volume.points.iter().any(|p| p.at > gap));
    assert!(resumed_volume.points.iter().any(|p| p.at == gap && p.value == -23.0));
}

#[test]
fn automation_thins_only_written_data_within_tolerance_and_one_undo() {
    use soundcraft_model::AutoParam;
    let tolerance = 0.12;
    let mut results = Vec::new();
    for enabled in [false, true] {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        app.run("track.new", json!({"format": "mono"})).unwrap();
        let track = app.engine.session().tracks[0].id;
        let sr = app.engine.session().sample_rate;
        for time in [0.0, 0.01, 0.04, 1.0, 1.1, 1.2] {
            app.run("automation.set_point", json!({"track": track.0, "param": "volume", "at": sr.samples(time), "value": -24.0})).unwrap();
        }
        for time in [0.1, 0.2, 0.3] {
            app.run("automation.set_point", json!({"track": track.0, "param": "pan", "at": sr.samples(time), "value": 0.5})).unwrap();
        }
        let lane = |app: &SoundApp, param: AutoParam| app.engine.session().track(track).unwrap().lane(&param).unwrap().clone();
        let old_volume = lane(&app, AutoParam::Volume);
        let old_pan = lane(&app, AutoParam::Pan(0));
        app.run("ui.set", json!({"thin_automation_after_pass": enabled, "automation_thin_tolerance": tolerance})).unwrap();
        app.run("mix.automation_mode", json!({"track": track.0, "mode": "write"})).unwrap();
        app.run("mix.volume", json!({"track": track.0, "db": -6.0})).unwrap();
        let history = app.engine.undo_history().len();
        app.run("transport.play", json!({})).unwrap();
        app.handle_transport(0.1);
        app.write_automation();
        let start = app.engine.transport.position;
        for db in [-6.0, -5.94, -6.02, -5.95, -6.0, -5.96, -6.0] {
            app.engine.execute_merged("mix.volume", &json!({"track": track.0, "db": db}), "fader").unwrap();
            app.handle_transport(0.05);
            app.write_automation();
        }
        let end = app.engine.transport.position;
        app.run("transport.stop", json!({})).unwrap();
        app.handle_transport(0.0);
        let volume = lane(&app, AutoParam::Volume);
        assert_eq!(lane(&app, AutoParam::Pan(0)), old_pan);
        assert!(old_volume.points.iter().filter(|point| point.at < start || point.at > end).all(|point| volume.points.contains(point)));
        assert_eq!(app.engine.undo_history().len(), history + 1);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(lane(&app, AutoParam::Volume), old_volume);
        results.push(volume);
    }
    let raw = &results[0];
    let thinned = &results[1];
    assert!(thinned.points.len() < raw.points.len());
    // Both curves are linear between breakpoints and thinning only removes points,
    // so checking every original breakpoint bounds the error everywhere.
    for point in &raw.points {
        let error = f64::from((thinned.value_at(point.at, 0.0) - point.value).abs());
        assert!(error <= tolerance, "curve error {error} at {}", point.at);
    }
}

#[test]
fn automation_auto_arm_applies_only_to_eligible_controls_in_new_inserts() {
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    app.run("track.new", json!({"format": "mono"})).unwrap();
    let track = app.engine.session().tracks[0].id;
    app.run("ui.set", json!({"auto_arm_plugin_automation": true})).unwrap();
    app.run("mix.insert", json!({"track": track.0, "slot": 0, "plugin": "eq_1band"})).unwrap();

    let armed = |app: &mut SoundApp, slot, param| {
        app.run("automation.plugin_arm", json!({"track": track.0, "slot": slot, "param": param})).unwrap()["value"] == true
    };
    assert!(armed(&mut app, 0, "output_gain"));
    assert!(armed(&mut app, 0, "q"));
    let discrete_flag = soundcraft_model::plugin_automation_arm_flag(track, 0, "type");
    assert!(!app.engine.session().edit.flag(&discrete_flag));

    app.run("ui.set", json!({"auto_arm_plugin_automation": false})).unwrap();
    app.run("mix.insert", json!({"track": track.0, "slot": 1, "plugin": "eq_1band"})).unwrap();
    assert!(!armed(&mut app, 1, "output_gain"));
    assert!(!armed(&mut app, 1, "q"));
    assert!(armed(&mut app, 0, "output_gain"));
    assert!(armed(&mut app, 0, "q"));
}

fn automation_plugin_test_track() -> (SoundApp, TrackId, soundcraft_time::SampleRate, i64) {
    use soundcraft_model::{Clip, FileFormat};
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    app.run("track.new", json!({"format": "mono"})).unwrap();
    let track = app.engine.session().tracks[0].id;
    let sr = app.engine.session().sample_rate;
    let duration = sr.samples(0.6);
    let s = app.engine.session_mut();
    let source = soundcraft_engine::io::add_source(
        s,
        "Test tone",
        craft_audio::AudioBuffer { sample_rate: sr.hz(), channels: vec![vec![0.25; duration as usize]] },
        None,
        FileFormat::Wav,
    );
    let clip = Clip::audio(s.new_clip_id(), "Test tone", source, 0, 0, duration);
    s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
    (app, track, sr, duration)
}

#[test]
fn automation_safe_track_keeps_playing_its_lane_while_another_track_writes() {
    use soundcraft_model::{AutoParam, AutomationMode, Clip, automation_write_safe};
    use soundcraft_time::Range;

    let (mut app, protected, sr, duration) = automation_plugin_test_track();
    let source = app.engine.session().track(protected).unwrap().clips()[0].source().unwrap();
    app.run("track.new", json!({"format": "mono", "name": "Writer"})).unwrap();
    let writer = app.engine.session().track_by_name("Writer").unwrap().id;
    let session = app.engine.session_mut();
    let clip = Clip::audio(session.new_clip_id(), "Same test tone", source, 0, 0, duration);
    session.track_mut(writer).unwrap().playlist_mut().unwrap().clips.push(clip);
    session.track_mut(protected).unwrap().mixer.pan = vec![-1.0];
    session.track_mut(writer).unwrap().mixer.pan = vec![1.0];
    app.run("mix.automation_mode", json!({"tracks": [protected, writer], "mode": "write"})).unwrap();
    for (at, value) in [(0, -18.0), (sr.samples(0.5), -6.0)] {
        app.run("automation.set_point", json!({"track": protected, "at": at, "value": value})).unwrap();
    }
    let lane = |app: &SoundApp, id| app.engine.session().track(id).unwrap().lane(&AutoParam::Volume).cloned();
    let original = lane(&app, protected).unwrap();
    app.run("automation.track_safe", json!({"track": protected, "value": true})).unwrap();
    app.run("transport.play", json!({"from": 0})).unwrap();
    for level in [-7.0, -11.0] {
        app.handle_transport(0.1);
        app.run("mix.volume", json!({"track": writer, "db": level})).unwrap();
        app.write_automation();
        let protected_track = app.engine.session().track(protected).unwrap();
        let expected = original.value_at(app.position(), protected_track.mixer.volume_db);
        assert_eq!(app.displayed_volume(protected_track), expected);
    }
    app.run("transport.stop", json!({})).unwrap();
    app.handle_transport(0.0);
    assert_eq!(lane(&app, protected).unwrap(), original);
    let written = lane(&app, writer).unwrap();
    assert!(written.points.iter().any(|p| p.value == -7.0));
    assert!(written.points.iter().any(|p| p.value == -11.0));
    let session = app.engine.session();
    assert!(automation_write_safe(&session.edit, protected));
    assert_eq!(session.track(protected).unwrap().mixer.automation_mode, AutomationMode::Write);
    let rendered = soundcraft_mix::render_range(session, Range::new(0, duration), 257);
    for at in [sr.samples(0.05), sr.samples(0.25), sr.samples(0.5)] {
        let expected = 0.25 * soundcraft_dsp::db_to_gain(original.value_at(at, 0.0));
        assert!((rendered[0][at as usize] - expected).abs() < 1e-6, "the stored lane must remain audible in Write");
    }
}

#[test]
fn releasing_automation_safe_does_not_bridge_across_the_protected_interval() {
    use soundcraft_model::AutoParam;

    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    let first = app.engine.session().tracks[0].id;
    let second = app.engine.session().tracks[1].id;
    let sr = app.engine.session().sample_rate;
    let marker = sr.samples(0.15);
    app.run("mix.automation_mode", json!({"tracks": [first, second], "mode": "write"})).unwrap();
    for id in [first, second] {
        app.run("automation.set_point", json!({"track": id, "at": marker, "value": -30.0})).unwrap();
    }
    app.run("transport.play", json!({"from": 0})).unwrap();
    app.handle_transport(0.1);
    app.write_automation();
    app.run("automation.track_safe", json!({"track": first, "value": true})).unwrap();
    app.handle_transport(0.1);
    app.write_automation();
    app.run("automation.track_safe", json!({"track": first, "value": false})).unwrap();
    app.handle_transport(0.1);
    app.write_automation();
    let contains_marker = |id| {
        let lane = app.engine.session().track(id).unwrap().lane(&AutoParam::Volume).unwrap();
        lane.points.iter().any(|point| point.at == marker && point.value == -30.0)
    };
    assert!(contains_marker(first));
    assert!(!contains_marker(second));
}

#[test]
fn automation_protect_keeps_the_curve_playing_while_another_insert_writes() {
    use soundcraft_model::AutoParam;
    use soundcraft_time::Range;
    let (mut app, track, _, duration) = automation_plugin_test_track();
    for slot in [0, 1] {
        app.run("mix.insert", json!({"track": track.0, "slot": slot, "plugin": "eq_1band", "auto_arm": true})).unwrap();
    }
    let protected = AutoParam::Plugin { slot: 0, param: "output_gain".into() };
    let other = AutoParam::Plugin { slot: 1, param: "output_gain".into() };
    app.run("automation.set_point", json!({"track": track.0, "param": "plugin:a:output_gain", "at": 0, "value": -18.0})).unwrap();
    app.run("automation.plugin_protect", json!({"track": track.0, "slot": 0, "value": true})).unwrap();
    app.run("mix.automation_mode", json!({"track": track.0, "mode": "touch"})).unwrap();
    let original = app.engine.session().track(track).unwrap().lane(&protected).unwrap().clone();

    app.run("transport.play", json!({})).unwrap();
    app.handle_transport(0.1);
    app.move_insert_parameter(track, 0, "output_gain", 6.0, true);
    app.move_insert_parameter(track, 1, "output_gain", -3.0, true);
    app.handle_transport(0.1);
    app.move_insert_parameter(track, 1, "output_gain", -6.0, true);
    app.run("transport.stop", json!({})).unwrap();
    app.handle_transport(0.0);

    let s = app.engine.session();
    let tr = s.track(track).unwrap();
    assert_eq!(tr.lane(&protected).unwrap(), &original);
    assert_eq!(tr.lane(&other).unwrap().points.iter().map(|p| p.value).collect::<Vec<_>>(), [-3.0, -6.0]);
    let render = |s: &soundcraft_model::Session| soundcraft_mix::render_range(s, Range::new(0, duration), 128);
    let observed = render(s);
    let mut unprotected = s.clone();
    unprotected.edit.set_flag(&soundcraft_model::plugin_automation_protected_flag(track, 0), false);
    assert_eq!(observed, render(&unprotected));
    unprotected.track_mut(track).unwrap().automation.retain(|lane| lane.param != protected);
    assert_ne!(observed, render(&unprotected), "the protected curve still affects playback");
}

#[test]
fn automation_armed_insert_gesture_records_and_replays_after_reopen() {
    use soundcraft_model::AutoParam;
    use soundcraft_time::Range;
    let (mut app, track, sr, duration) = automation_plugin_test_track();
    app.run("mix.insert", json!({"track": track.0, "slot": 0, "plugin": "eq_1band"})).unwrap();
    app.run("mix.automation_mode", json!({"track": track.0, "mode": "touch"})).unwrap();
    app.run("automation.plugin_arm", json!({"track": track.0, "slot": 0, "param": "output_gain", "value": true})).unwrap();
    app.run("transport.play", json!({})).unwrap();
    app.handle_transport(0.1);
    app.move_insert_parameter(track, 0, "output_gain", -18.0, true);
    app.move_insert_parameter(track, 0, "q", 3.0, true);
    app.handle_transport(0.25);
    app.move_insert_parameter(track, 0, "output_gain", 6.0, true);
    app.run("transport.stop", json!({})).unwrap();
    app.handle_transport(0.0);
    // Make the static value different at both ends to distinguish curve playback from a preset.
    app.run("mix.insert_param", json!({"track": track.0, "slot": 0, "param": "output_gain", "value": 0.0})).unwrap();

    let (bytes, _) = soundcraft_engine::io::session_bundle(app.engine.session()).unwrap();
    let mut reopened = soundcraft_engine::Engine::default();
    assert!(soundcraft_engine::io::open_session_bytes(&mut reopened, "Automation", &bytes).unwrap().is_empty());
    assert_eq!(reopened.execute("automation.plugin_arm", &json!({"track": track.0, "slot": 0, "param": "output_gain"})).unwrap()["value"], true);
    let tr = reopened.session().track(track).unwrap();
    assert!(tr.lane(&AutoParam::Plugin { slot: 0, param: "q".into() }).is_none());
    let gain = tr.lane(&AutoParam::Plugin { slot: 0, param: "output_gain".into() }).unwrap();
    assert_eq!(gain.points.iter().map(|p| p.value).collect::<Vec<_>>(), [-18.0, 6.0]);

    let render = |e: &soundcraft_engine::Engine| {
        let pcm = soundcraft_mix::render_range(e.session(), Range::new(0, duration), 128);
        let mean = |first, last| {
            pcm[0][sr.samples(first) as usize..sr.samples(last) as usize].iter().map(|v| v.abs()).sum::<f32>()
                / (sr.samples(last) - sr.samples(first)) as f32
        };
        (mean(0.05, 0.09), mean(0.45, 0.5))
    };
    let (early, late) = render(&reopened);
    assert!(early > 0.0 && 2.0 * early < late);
    reopened.execute("mix.insert_bypass", &json!({"track": track.0, "slot": 0, "value": true})).unwrap();
    let (early, late) = render(&reopened);
    assert!(early > 0.0 && (early - late).abs() < 0.001);
}

#[test]
fn automation_touch_release_matches_the_old_curve_over_the_configured_time() {
    use soundcraft_model::AutoParam;
    for ms in [80, 250] {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        app.run("track.new", json!({"format": "mono"})).unwrap();
        let track = app.engine.session().tracks[0].id;
        let sr = app.engine.session().sample_rate;
        for (time, value) in [(0.0, -24.0), (0.14, -25.0), (0.3, -30.0), (0.5, -36.0), (0.8, -42.0)] {
            app.run("automation.set_point", json!({"track": track.0, "at": sr.samples(time), "value": value})).unwrap();
        }
        let before = app.engine.session().track(track).unwrap().lane(&AutoParam::Volume).unwrap().clone();
        app.run("ui.set", json!({"automation_match_ms": ms})).unwrap();
        app.run("mix.automation_mode", json!({"track": track.0, "mode": "touch"})).unwrap();
        app.run("transport.play", json!({})).unwrap();
        app.pointer_down = true;
        app.gesture = Some(super::Gesture::Fader { track, start_db: -24.0 });
        app.run("mix.volume", json!({"track": track.0, "db": -6.0})).unwrap();
        app.handle_transport(0.1);
        app.write_automation();
        app.handle_transport(0.05);
        app.write_automation();

        app.pointer_down = false;
        app.gesture = None;
        app.handle_transport(0.006);
        let release = app.engine.transport.position;
        app.write_automation();
        let end = release + sr.samples(f64::from(ms) / 1000.0);
        let after = app.engine.session().track(track).unwrap().lane(&AutoParam::Volume).unwrap();
        let goal = before.value_at(end, 0.0);
        assert_eq!(after.value_at(release, 0.0), -6.0);
        assert_eq!(after.value_at(end, 0.0), goal);
        let mid = after.value_at((release + end) / 2, 0.0);
        assert!((goal..-6.0).contains(&mid));
        assert!(before.points.iter().filter(|p| p.at > end).all(|p| after.points.contains(p)));
        assert_eq!(after.value_at(sr.samples(0.45), 0.0), before.value_at(sr.samples(0.45), 0.0));
        app.engine.transport.position = (release + end) / 2;
        assert_eq!(app.displayed_volume(app.engine.session().track(track).unwrap()), mid);
    }
}

#[test]
fn automation_touch_latch_releases_main_fader_while_send_writes_to_stop() {
    use soundcraft_model::{AutoParam, AutomationMode, ChannelFormat, Route, SendSlot, Session, TrackKind};
    let mut s = Session::default();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Touch/Latch source"));
    let bus = s.add_bus("Send", ChannelFormat::Stereo);
    let tr = s.track_mut(track).unwrap();
    tr.mixer.automation_mode = AutomationMode::TouchLatch;
    tr.mixer.sends[0] = Some(SendSlot::new(Route::Bus(bus)));
    tr.lane_mut(&AutoParam::Volume).set_point(0, -18.0);
    tr.lane_mut(&AutoParam::Volume).set_point(48_000, -18.0);
    tr.lane_mut(&AutoParam::SendLevel(0)).set_point(48_000, -30.0);
    let mut app = SoundApp::new(soundcraft_engine::Engine::new(s), None, Services::default());
    app.run("ui.set", json!({"automation_match_ms": 50, "allow_latch_prime_in_stop": true})).unwrap();
    assert!(app.run("automation.latch_prime", json!({"action": "prime", "track": track.0, "param": "volume"})).is_err());
    app.run("transport.play", json!({"from": 1200})).unwrap();
    app.handle_transport(0.0);

    app.pointer_down = true;
    app.move_track_fader(track, -6.0, true);
    app.handle_transport(0.05);
    app.write_automation();
    let touched = app.engine.transport.position;
    assert_eq!(app.engine.session().track(track).unwrap().lane(&AutoParam::Volume).unwrap().value_at(touched, 0.0), -6.0);

    // The main fader is released while the send fader takes over.
    app.gesture = Some(super::Gesture::SendFader { track, slot: 0 });
    app.run("mix.send_level", json!({"track": track.0, "slot": 0, "db": -9.0})).unwrap();
    app.handle_transport(0.05);
    let release = app.engine.transport.position;
    app.write_automation();
    let match_at = release + app.engine.session().sample_rate.samples(0.05);
    let main = app.engine.session().track(track).unwrap().lane(&AutoParam::Volume).unwrap().clone();
    assert_eq!(main.value_at(release, 0.0), -6.0);
    assert_eq!(main.value_at(match_at, 0.0), -18.0);

    app.pointer_down = false;
    app.gesture = None;
    app.handle_transport(0.12);
    app.write_automation();
    let after_release = app.engine.transport.position;
    let tr = app.engine.session().track(track).unwrap();
    assert_eq!(app.displayed_volume(tr), -18.0);
    assert_eq!(tr.lane(&AutoParam::Volume), Some(&main));
    let send = tr.lane(&AutoParam::SendLevel(0)).unwrap();
    assert_eq!(send.value_at(after_release, 0.0), -9.0);
    assert!(send.points.iter().any(|point| point.at == after_release && point.value == -9.0));

    app.handle_transport(0.05);
    let stop = app.engine.transport.position;
    app.run("transport.stop", json!({})).unwrap();
    app.handle_transport(0.0);
    let tr = app.engine.session().track(track).unwrap();
    let send = tr.lane(&AutoParam::SendLevel(0)).unwrap().clone();
    assert!(send.points.iter().any(|point| point.at == stop && point.value == -9.0));
    assert_eq!(tr.lane(&AutoParam::Volume), Some(&main));

    app.run("transport.play", json!({"from": stop + 4800})).unwrap();
    app.handle_transport(0.05);
    app.write_automation();
    let tr = app.engine.session().track(track).unwrap();
    assert_eq!(tr.lane(&AutoParam::SendLevel(0)), Some(&send));
    assert_eq!(tr.lane(&AutoParam::Volume), Some(&main));
}

/// #1146: a send's level writes its own automation lane, by the track's mode like its fader: Touch
/// while the send is dragged, Latch from the first drag until stop, Write throughout. The track's
/// volume lane is left alone.
#[test]
fn a_dragged_send_level_writes_send_automation() {
    use soundcraft_model::AutoParam;
    let points = |app: &SoundApp, param: &AutoParam| app.engine.session().track_by_name("Lead").unwrap().lane(param).map_or(0, |l| l.points.len());
    let level = |app: &SoundApp| app.engine.session().track_by_name("Lead").unwrap().lane(&AutoParam::SendLevel(0)).map(|l| l.points.clone());
    let pass = |app: &mut SoundApp| {
        app.handle_transport(0.1);
        app.write_automation();
    };
    for mode in ["touch", "latch", "write"] {
        let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
        let lead = app.engine.session().track_by_name("Lead").unwrap().id;
        assert!(app.engine.session().track(lead).unwrap().mixer.sends[0].is_some(), "the demo's Lead sends to the reverb");
        let volume = points(&app, &AutoParam::Volume);
        app.run("mix.automation_mode", json!({"tracks": ["Lead"], "mode": mode})).unwrap();
        app.run("transport.play", json!({})).unwrap();
        for _ in 0..3 {
            pass(&mut app);
        }
        let before_drag = points(&app, &AutoParam::SendLevel(0));
        if mode == "write" {
            assert!(before_drag > 0, "Write writes the send without a drag");
        } else {
            assert_eq!(before_drag, 0, "{mode}: nothing written before the send is touched");
        }
        // What the send's slot and its floating window do while the level is dragged.
        app.pointer_down = true;
        app.gesture = Some(super::Gesture::SendFader { track: lead, slot: 0 });
        for frame in 0..4 {
            pass(&mut app);
            let db = -12.0 + frame as f32;
            app.engine.execute_merged("mix.send_level", &json!({"track": lead.0, "slot": 0, "db": db}), &format!("send:{}:0", lead.0)).unwrap();
        }
        let dragged = points(&app, &AutoParam::SendLevel(0));
        assert!(dragged >= before_drag + 3, "{mode}: the drag is written ({before_drag} -> {dragged})");
        assert!(level(&app).unwrap().iter().any(|p| (p.value - (-10.0)).abs() < 1e-6), "{mode}: the points follow the send level");
        // Released.
        app.pointer_down = false;
        app.gesture = None;
        for _ in 0..3 {
            pass(&mut app);
        }
        let released = points(&app, &AutoParam::SendLevel(0));
        if mode == "touch" {
            assert_eq!(released, dragged, "Touch stops writing when the send is let go");
        } else {
            assert!(released > dragged, "{mode}: keeps writing after the release");
        }
        app.run("transport.stop", json!({})).unwrap();
        app.handle_transport(0.0);
        app.write_automation();
        if mode != "write" {
            assert_eq!(points(&app, &AutoParam::Volume), volume, "{mode}: the track's volume lane is left alone");
        }
        assert!(app.touched_sends.is_empty(), "{mode}: stop ends the pass");
    }
}

#[test]
fn plugin_states_read_during_a_drag_keep_it_one_undo_step() {
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    let kick = app.engine.session().track_by_name("Kick").unwrap().id;
    app.run("mix.insert", json!({"track": kick.0, "plugin": "gain", "slot": 0})).unwrap();
    let steps = app.engine.undo_history().len();
    for frame in 0..60u8 {
        // What a plugin editor reports each frame of a drag, and the state the plugin marked dirty.
        let gain = -10.0 + f32::from(frame) / 10.0;
        app.engine.execute_merged("mix.insert_param", &json!({"track": kick.0, "slot": 0, "param": "gain", "value": gain}), "param:drag").unwrap();
        app.store_plugin_states(vec![(kick, 0, vec![frame, 1])]);
    }
    assert_eq!(app.engine.undo_history().len(), steps + 1);
    assert_eq!(app.engine.session().track(kick).unwrap().mixer.inserts[0].as_ref().unwrap().state_bytes(), Some(vec![59, 1]));
}

/// One UI frame of plugin editors: the instruments edited in theirs, the plugins that said
/// their state changed, the editors closed, and the state every plugin has now. Returns the
/// plugins whose state was read.
fn editor_frame(app: &mut SoundApp, edited: &[TrackId], changed: &[(TrackId, usize)], closed: &[TrackId], now: u8) -> Vec<(TrackId, usize)> {
    let slot = soundcraft_mix::INSTRUMENT_SLOT;
    let edits: Vec<_> = edited.iter().map(|&t| (t, slot, "cutoff".to_string(), f32::from(now))).collect();
    let due = super::editor_states_due(&mut app.editor_states, &edits, changed.to_vec(), |(t, _)| closed.contains(&t));
    let states = due.iter().map(|&(t, slot)| (t, slot, vec![now, 1])).collect();
    app.store_editor_changes(edits, states);
    due
}

fn instrument_state(app: &SoundApp, t: TrackId) -> Option<Vec<u8>> {
    app.engine.session().track(t).unwrap().instrument.as_ref().unwrap().state_bytes()
}

#[test]
fn an_instrument_editor_drag_reads_and_stores_its_state_once() {
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    let keys = app.engine.session().track_by_name("Keys").unwrap().id;
    let mut reads = Vec::new();
    let mut revisions = Vec::new();
    for now in 0..60 {
        reads.extend(editor_frame(&mut app, &[keys], &[], &[], now));
        revisions.push(app.engine.revision);
    }
    reads.extend(editor_frame(&mut app, &[], &[], &[], 59));
    revisions.push(app.engine.revision);
    assert_eq!(reads, [(keys, soundcraft_mix::INSTRUMENT_SLOT)]);
    // The session goes to the audio thread on each new revision: once, not every frame.
    revisions.dedup();
    assert_eq!(revisions.len(), 2, "{revisions:?}");
    assert_eq!(instrument_state(&app, keys), Some(vec![59, 1]));
}

#[test]
fn two_instrument_editor_drags_store_its_state_twice() {
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    let keys = app.engine.session().track_by_name("Keys").unwrap().id;
    let mut reads = Vec::new();
    for now in 0..10 {
        reads.extend(editor_frame(&mut app, &[keys], &[], &[], now));
    }
    reads.extend(editor_frame(&mut app, &[], &[], &[], 9));
    assert_eq!(instrument_state(&app, keys), Some(vec![9, 1]));
    for now in 20..30 {
        reads.extend(editor_frame(&mut app, &[keys], &[], &[], now));
    }
    reads.extend(editor_frame(&mut app, &[], &[], &[], 29));
    assert_eq!(reads.len(), 2);
    assert_eq!(instrument_state(&app, keys), Some(vec![29, 1]));
}

#[test]
fn closing_an_instrument_editor_mid_gesture_still_stores_its_state() {
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    let keys = app.engine.session().track_by_name("Keys").unwrap().id;
    let lead = app.engine.session().track_by_name("Lead").unwrap().id;
    let lead_before = instrument_state(&app, lead);
    for now in 0..10 {
        editor_frame(&mut app, &[keys, lead], &[], &[], now);
    }
    // Keys' editor closes on a frame it still reports a change in.
    let reads = editor_frame(&mut app, &[keys, lead], &[], &[keys], 10);
    assert_eq!(reads, [(keys, soundcraft_mix::INSTRUMENT_SLOT)]);
    assert_eq!(instrument_state(&app, keys), Some(vec![10, 1]));
    assert_eq!(instrument_state(&app, lead), lead_before);
}

#[test]
fn a_plugin_that_keeps_changing_does_not_hold_back_another_ones_state() {
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    let keys = app.engine.session().track_by_name("Keys").unwrap().id;
    let kick = app.engine.session().track_by_name("Kick").unwrap().id;
    app.run("mix.insert", json!({"track": kick.0, "plugin": "gain", "slot": 0})).unwrap();
    // A plugin on Kick marks its state changed on every frame while Keys is dragged, then
    // keeps doing it after the drag.
    for now in 0..10 {
        editor_frame(&mut app, &[keys], &[(kick, 0)], &[], now);
    }
    let reads = editor_frame(&mut app, &[], &[(kick, 0)], &[], 10);
    assert_eq!(reads, [(keys, soundcraft_mix::INSTRUMENT_SLOT)]);
    assert_eq!(instrument_state(&app, keys), Some(vec![10, 1]));
    assert_eq!(app.editor_states, [(kick, 0)]);
}

#[test]
fn a_preset_changed_in_an_effect_editor_is_stored_once() {
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    let kick = app.engine.session().track_by_name("Kick").unwrap().id;
    app.run("mix.insert", json!({"track": kick.0, "plugin": "gain", "slot": 0})).unwrap();
    // No parameter edits: the plugin only says its state changed, frame after frame.
    let mut reads = Vec::new();
    for now in 0..5 {
        reads.extend(editor_frame(&mut app, &[], &[(kick, 0)], &[], now));
    }
    reads.extend(editor_frame(&mut app, &[], &[], &[], 4));
    assert_eq!(reads, [(kick, 0)]);
    let state = app.engine.session().track(kick).unwrap().mixer.inserts[0].as_ref().unwrap().state_bytes();
    assert_eq!(state, Some(vec![4, 1]));
}

#[test]
fn preferences_saved_before_the_window_was_remembered_keep_full_scale() {
    let ui: super::UiState = serde_json::from_value(json!({"show_transport": true})).unwrap();
    assert_eq!((ui.window_size, ui.window_maximized, ui.ui_scale), ([1600.0, 1000.0], false, 1.0));
    assert_eq!(ui.reduce_visual_effects, crate::preferences::ReduceVisualEffects::Never);
    assert_eq!(ui.undo_levels, 64);
    assert_eq!(ui.sends_default, crate::preferences::SendsDefault::NegativeInfinity);
}

#[test]
fn a_window_bigger_than_its_screen_opens_maximized() {
    let maximizes = |w: f32, frames: usize| {
        let ctx = egui::Context::default();
        let info = egui::ViewportInfo {
            inner_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, 1000.0))),
            monitor_size: Some(egui::vec2(1728.0, 1117.0)),
            ..Default::default()
        };
        let mut maximized = false;
        for _ in 0..frames {
            let raw = egui::RawInput { viewports: [(egui::ViewportId::ROOT, info.clone())].into_iter().collect(), ..Default::default() };
            let mut out = ctx.run_ui(raw, |ui| super::fit_window_to_screen(ui.ctx()));
            out.textures_delta.clear();
            maximized = out.viewport_output[&egui::ViewportId::ROOT].commands.contains(&egui::ViewportCommand::Maximized(true));
        }
        maximized
    };
    assert!(maximizes(2400.0, 1));
    assert!(!maximizes(1600.0, 1));
    assert!(!maximizes(2400.0, 2));
}

#[test]
fn ordinary_play_after_stop_is_full_speed() {
    use serde_json::json;
    let engine = soundcraft_engine::Engine::default();
    let player = soundcraft_playback::Player::new(engine.session_arc());
    let mut app = super::SoundApp::new(engine, Some(player), super::Services::default());
    app.engine.execute("edit.select", &json!({"start": 0, "end": 48000})).unwrap();
    app.engine.execute("options.loop_playback", &json!({"value": true})).unwrap();
    app.engine.execute("options.pre_post_roll", &json!({"value": false})).unwrap();
    let speed = |app: &super::SoundApp| app.player.as_ref().map(|p| p.speed()).unwrap_or(0.0);
    assert!((speed(&app) - 1.0).abs() < 1e-3);

    app.engine.execute("transport.half_speed", &json!({})).unwrap();
    app.handle_transport(1.0 / 60.0);
    assert!(app.is_playing());
    assert!((speed(&app) - 0.5).abs() < 1e-3, "half-speed playback");

    app.engine.execute("transport.stop", &json!({})).unwrap();
    app.handle_transport(1.0 / 60.0);
    assert!(!app.is_playing());
    assert!((speed(&app) - 1.0).abs() < 1e-3, "stop restores full speed");

    app.engine.execute("transport.play", &json!({})).unwrap();
    app.handle_transport(1.0 / 60.0);
    assert!(app.is_playing());
    assert!((speed(&app) - 1.0).abs() < 1e-3, "ordinary play stays at full speed");

    app.engine.execute("transport.stop", &json!({})).unwrap();
    app.handle_transport(1.0 / 60.0);
    app.engine.execute("options.loop_playback", &json!({"value": false})).unwrap();
    app.engine.execute("transport.half_speed", &json!({})).unwrap();
    app.handle_transport(1.0 / 60.0);
    assert!((speed(&app) - 0.5).abs() < 1e-3);
    app.player.as_ref().unwrap().stop();
    app.handle_transport(1.0 / 60.0);
    assert!(!app.is_playing());
    assert!((speed(&app) - 1.0).abs() < 1e-3, "a half-speed pass that ends on its own restores full speed");
}
/// A synthetic batch survives hidden logic-only ticks and is applied exactly once by a real
/// UI pass; hidden ticks never re-inject or discard it.
#[test]
fn one_synthetic_batch_survives_hidden_ticks_and_applies_once() {
    let ctx = egui::Context::default();
    crate::framework::install_headless(&ctx);
    let mut app = super::SoundApp::new(soundcraft_engine::demo::demo_engine(), None, super::Services::default());
    let raw = |w: f32| {
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, 900.0));
        egui::RawInput { screen_rect: Some(rect), ..Default::default() }
    };
    for _ in 0..4 {
        let mut r = raw(1400.0);
        app.raw_input_hook(&ctx, &mut r);
        let mut out = ctx.run_ui(r, |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
        });
        out.textures_delta.clear();
    }
    // Synthetic pointer input is delivered one event per host frame, like a real drag.
    let pos = egui::pos2(40.0, 40.0);
    app.synthetic.push(egui::Event::PointerMoved(pos));
    for _ in 0..3 {
        let mut r = raw(1400.0);
        app.raw_input_hook(&ctx, &mut r);
        let _ = ctx.run_logic(&r, |ctx| app.logic(ctx));
        assert_eq!(app.synthetic.len(), 0, "the batch was taken from the queue once");
        assert_eq!(app.synthetic_batch.as_ref().map(Vec::len), Some(1), "the batch stays pending across hidden ticks");
        assert_eq!(app.synthetic_applied_batches, 0, "hidden ticks do not acknowledge the batch");
    }
    let mut r = raw(1400.0);
    app.raw_input_hook(&ctx, &mut r);
    let mut out = ctx.run_ui(r, |ui| {
        app.logic(ui.ctx());
        app.ui(ui);
    });
    out.textures_delta.clear();
    assert_eq!(app.synthetic_applied_batches, 1);
    assert!(app.synthetic_batch.is_none());
}

#[derive(Debug)]
struct TestDrop(std::path::PathBuf);

impl egui::DroppedFile for TestDrop {
    /// The test drop's file path; its bytes are empty because these tests only need a name.
    fn path(&self) -> &std::path::Path {
        &self.0
    }
    /// Test drops carry no bytes; native imports only need the path in these tests.
    #[cfg(not(target_arch = "wasm32"))]
    fn bytes(&self) -> Result<Vec<u8>, String> {
        Ok(Vec::new())
    }
    /// Test drops carry no bytes; the browser path only needs a name in these tests.
    #[cfg(target_arch = "wasm32")]
    fn bytes_async(&self) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<u8>, String>> + '_>> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

/// A drop captured on the font-gated first frame survives to the first laid-out pass and is
/// handed to the shell exactly once.
#[test]
fn a_drop_before_fonts_are_ready_is_imported_once_after_layout() {
    let ctx = egui::Context::default();
    crate::framework::install_headless(&ctx);
    let mut app = super::SoundApp::new(soundcraft_engine::Engine::default(), None, super::Services::default());
    let mut first =
        egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0))), ..Default::default() };
    first.dropped_files.push(std::sync::Arc::new(TestDrop(std::path::PathBuf::from("/tmp/soundcraft-drop.scraft"))));
    let mut out = ctx.run_ui(first, |ui| app.ui(ui));
    out.textures_delta.clear();
    assert!(app.take_dropped_files().is_empty(), "the drop is queued, not dropped on the font gate");
    for _ in 0..3 {
        let mut r =
            egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0))), ..Default::default() };
        app.raw_input_hook(&ctx, &mut r);
        let mut out = ctx.run_ui(r, |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
        });
        out.textures_delta.clear();
    }
    let dropped = app.take_dropped_files();
    assert_eq!(dropped.len(), 1, "the session file reached the shell once");
    assert!(dropped.first().is_some_and(|f| f.path().ends_with("soundcraft-drop.scraft")));
    assert!(app.take_dropped_files().is_empty(), "later ticks do not replay the drop");
}

/// eframe keeps the hook-mutated `RawInput` for the next hidden tick and appends new host
/// events to it. Re-injecting the batch must replace that copy, not add another: a restored
/// click or key must run once, not once per hidden tick.
#[test]
fn a_retained_host_input_holds_one_copy_of_a_pending_batch() {
    let ctx = egui::Context::default();
    crate::framework::install_headless(&ctx);
    let mut app = super::SoundApp::new(soundcraft_engine::demo::demo_engine(), None, super::Services::default());
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
    let hidden = egui::ViewportInfo { minimized: Some(true), ..Default::default() };
    let host_input = || egui::RawInput {
        screen_rect: Some(rect),
        viewports: [(egui::ViewportId::ROOT, hidden.clone())].into_iter().collect(),
        ..Default::default()
    };
    // Let fonts install and the palette settle first: the first pass draws nothing.
    for _ in 0..3 {
        let mut r = host_input();
        app.raw_input_hook(&ctx, &mut r);
        let mut out = ctx.run_ui(r, |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
        });
        out.textures_delta.clear();
    }
    // A click is three queued pointer events; each becomes one batch on its own host frame.
    let pos = egui::pos2(40.0, 40.0);
    app.synthetic.push(egui::Event::PointerMoved(pos));
    for pressed in [true, false] {
        app.synthetic.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
    }
    let mut retained = host_input();
    for tick in 0..5 {
        // `prepare_raw_input`: newer host input appended to the retained, hook-mutated input.
        let mut newer = host_input();
        newer.events.push(egui::Event::PointerMoved(egui::pos2(tick as f32, 0.0)));
        retained.append(newer);
        app.raw_input_hook(&ctx, &mut retained);
        let batch = app.synthetic_batch.clone().expect("the first pointer event is pending");
        assert_eq!(batch.len(), 1, "one pointer event per host frame");
        let copies = retained.events.iter().filter(|e| batch.contains(*e)).count();
        assert_eq!(copies, 2, "the pending event and its hover copy appear exactly once, not once per tick");
        let _ = ctx.run_logic(&retained, |ctx| app.logic(ctx));
        assert!(app.synthetic_batch.is_some(), "hidden ticks never apply the batch");
        assert_eq!(app.synthetic_applied_batches, 0);
    }
    // A settled UI pass applies each queued pointer event exactly once.
    for applied in 1..=3 {
        let mut raw = host_input();
        app.raw_input_hook(&ctx, &mut raw);
        let mut out = ctx.run_ui(raw, |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
        });
        out.textures_delta.clear();
        assert_eq!(app.synthetic_applied_batches, applied);
    }
    assert!(app.synthetic_batch.is_none(), "every queued event was delivered once");
    assert!(app.synthetic.is_empty());
}

/// A batch waiting for a UI pass under a hidden window asks the host for a real paint, so it is
/// delivered instead of spinning forever on logic ticks.
#[test]
fn a_pending_synthetic_batch_asks_a_hidden_window_for_a_paint() {
    let ctx = egui::Context::default();
    let mut app = super::SoundApp::new(soundcraft_engine::demo::demo_engine(), None, super::Services::default());
    app.synthetic.push(egui::Event::Text("x".into()));
    let hidden = egui::ViewportInfo { minimized: Some(true), ..Default::default() };
    let mut raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0))),
        viewports: [(egui::ViewportId::ROOT, hidden)].into_iter().collect(),
        ..Default::default()
    };
    app.raw_input_hook(&ctx, &mut raw);
    assert!(app.synthetic_batch.is_some());
    let out = ctx.run_logic(&raw, |ctx| app.logic(ctx));
    let commands = out.viewport_commands.get(&egui::ViewportId::ROOT).cloned().unwrap_or_default();
    assert!(commands.contains(&egui::ViewportCommand::RequestPaintWhileHidden), "{commands:?}");
    assert_eq!(app.synthetic_applied_batches, 0, "logic alone does not apply the gesture");
}

/// A frame that discards and lays out a second pass is still one rendered frame: frame
/// statistics must not sample the extra pass's near-zero delta.
#[test]
fn frame_time_counts_a_multi_pass_frame_once() {
    let ctx = egui::Context::default();
    crate::framework::install_headless(&ctx);
    let mut app = super::SoundApp::new(soundcraft_engine::demo::demo_engine(), None, super::Services::default());
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
    let raw = || egui::RawInput { screen_rect: Some(rect), ..Default::default() };
    for _ in 0..4 {
        let mut out = ctx.run_ui(raw(), |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
        });
        out.textures_delta.clear();
    }
    for _ in 0..90 {
        app.advance_test_clock(std::time::Duration::from_secs_f64(1.0 / 60.0));
        let mut discard = true;
        let mut out = ctx.run_ui(raw(), |ui| {
            app.logic(ui.ctx());
            if discard {
                // A widget that needs another layout pass (Grid, a timeline measurement) asks
                // for the discard during this pass, before `ui` settles.
                discard = false;
                ui.ctx().request_discard("two-pass frame test");
            }
            app.ui(ui);
        });
        out.textures_delta.clear();
    }
    let ms = app.frame_ms;
    assert!((ms - 1000.0 / 60.0).abs() < 0.5, "{ms} ms/frame across two-pass frames");
}

/// Scripted input is automation, not a user clipboard action: a synthetic copy/selection in a
/// text widget must not reach the OS clipboard or PRIMARY selection through platform output.
#[test]
fn a_synthetic_pass_does_not_publish_os_clipboard_commands() {
    let ctx = egui::Context::default();
    crate::framework::install_headless(&ctx);
    let mut app = super::SoundApp::new(soundcraft_engine::demo::demo_engine(), None, super::Services::default());
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
    let raw = || egui::RawInput { screen_rect: Some(rect), ..Default::default() };
    for _ in 0..4 {
        let mut out = ctx.run_ui(raw(), |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
        });
        out.textures_delta.clear();
    }
    // Control: the same command from a pass without synthetic input still reaches the host.
    let mut out = ctx.run_ui(raw(), |ui| {
        app.logic(ui.ctx());
        ui.ctx().copy_text("real user copy".into());
        app.ui(ui);
    });
    assert!(
        out.platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(text) if text.as_str() == "real user copy")),
        "the host still receives real copy commands"
    );
    out.textures_delta.clear();

    app.synthetic.push(egui::Event::Text("x".into()));
    let mut input = raw();
    app.raw_input_hook(&ctx, &mut input);
    let mut out = ctx.run_ui(input, |ui| {
        app.logic(ui.ctx());
        // Stand in for a TextEdit/widget that emits clipboard commands during the pass.
        ui.ctx().copy_text("scripted copy".into());
        ui.ctx().output_mut(|o| o.commands.push(egui::OutputCommand::TextSelectionSettled("scripted selection".into())));
        app.ui(ui);
    });
    out.textures_delta.clear();
    assert_eq!(app.synthetic_applied_batches, 1, "the pass delivered the synthetic event");
    assert!(
        !out.platform_output.commands.iter().any(|c| matches!(
            c,
            egui::OutputCommand::CopyText(_) | egui::OutputCommand::CopyImage(_) | egui::OutputCommand::TextSelectionSettled(_)
        )),
        "scripted input must not publish clipboard or PRIMARY commands: {:?}",
        out.platform_output.commands
    );
}

/// egui rewrites a key press's `repeat` flag from the keys held in the previous pass. A scripted
/// press must still run its shortcut even while the same physical key is held, a same-frame host
/// auto-repeat with the same chord must not make it run twice, and the host's held state must
/// survive the scripted press and release.
#[test]
fn a_held_key_does_not_turn_a_scripted_press_into_a_repeat() {
    let ctx = egui::Context::default();
    crate::framework::install_headless(&ctx);
    let mut app = super::SoundApp::new(soundcraft_engine::demo::demo_engine(), None, super::Services::default());
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
    let raw = || egui::RawInput { screen_rect: Some(rect), ..Default::default() };
    for _ in 0..4 {
        let mut out = ctx.run_ui(raw(), |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
        });
        out.textures_delta.clear();
    }
    for _ in 0..2 {
        app.run("track.new", json!({"count": 1, "format": "stereo"})).unwrap();
    }
    let depth = app.engine.undo_history().len();
    assert!(depth >= 2, "the test needs two undoable edits");
    let modifiers = egui::Modifiers { command: true, ..egui::Modifiers::NONE };
    // The user presses and holds Cmd+Z. That real press is one undo and leaves Z physically
    // down; a later same-chord press is rewritten to a repeat.
    let mut held = raw();
    held.events.push(egui::Event::Key { key: egui::Key::Z, physical_key: Some(egui::Key::Z), pressed: true, repeat: false, modifiers });
    let mut out = ctx.run_ui(held, |ui| {
        app.logic(ui.ctx());
        app.ui(ui);
    });
    out.textures_delta.clear();
    assert!(ctx.input(|i| i.keys_down.contains(&egui::Key::Z)), "the host is still holding Z");
    assert_eq!(app.engine.undo_history().len(), depth - 1, "the real host press ran one undo");
    let held_depth = app.engine.undo_history().len();
    // Cmd+Z from the control channel while that chord is held, with the host's same-frame
    // auto-repeat already in the raw input ahead of the appended synthetic batch. Both events
    // have the same key, physical key and modifiers; only the host one is a repeat.
    for pressed in [true, false] {
        app.synthetic.push(egui::Event::Key { key: egui::Key::Z, physical_key: Some(egui::Key::Z), pressed, repeat: false, modifiers });
    }
    let mut input = raw();
    input.events.push(egui::Event::Key { key: egui::Key::Z, physical_key: Some(egui::Key::Z), pressed: true, repeat: true, modifiers });
    app.raw_input_hook(&ctx, &mut input);
    let mut out = ctx.run_ui(input, |ui| {
        app.logic(ui.ctx());
        app.ui(ui);
    });
    out.textures_delta.clear();
    assert!(app.synthetic_batch.is_none(), "the pass that received the rewritten press acknowledged it");
    assert!(ctx.input(|i| i.key_down(egui::Key::Z)), "the scripted release did not report the physically held key as up");
    assert_eq!(app.engine.undo_history().len(), held_depth - 1, "the scripted Cmd+Z ran exactly once despite the identical host repeat");
    // The following host frame must not replay the same key.
    let mut input = raw();
    input.events.push(egui::Event::Key { key: egui::Key::Z, physical_key: Some(egui::Key::Z), pressed: true, repeat: true, modifiers });
    app.raw_input_hook(&ctx, &mut input);
    let mut out = ctx.run_ui(input, |ui| {
        app.logic(ui.ctx());
        app.ui(ui);
    });
    out.textures_delta.clear();
    assert_eq!(app.engine.undo_history().len(), held_depth - 1, "a later host auto-repeat must not undo a second time");
    assert!(ctx.input(|i| i.key_down(egui::Key::Z)), "the host still holds Z after the repeat");
}

/// Runs one input pass of `app` carrying host key `events` (no scripted input).
fn key_pass(ctx: &egui::Context, app: &mut SoundApp, events: Vec<egui::Event>) {
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
    let mut input = egui::RawInput { screen_rect: Some(rect), events, ..Default::default() };
    app.raw_input_hook(ctx, &mut input);
    let mut out = ctx.run_ui(input, |ui| {
        app.logic(ui.ctx());
        app.ui(ui);
    });
    out.textures_delta.clear();
}

/// The demo app after a few idle passes, ready for keyboard input.
fn app_for_keys() -> (egui::Context, SoundApp) {
    let ctx = egui::Context::default();
    crate::framework::install_headless(&ctx);
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    for _ in 0..4 {
        key_pass(&ctx, &mut app, Vec::new());
    }
    (ctx, app)
}

/// A host press of `key` and then two host auto-repeats of it, each in its own pass, as holding the key gives.
fn hold_key(ctx: &egui::Context, app: &mut SoundApp, key: egui::Key, modifiers: egui::Modifiers) {
    for repeat in [false, true, true] {
        key_pass(ctx, app, vec![egui::Event::Key { key, physical_key: Some(key), pressed: true, repeat, modifiers }]);
    }
    key_pass(ctx, app, vec![egui::Event::Key { key, physical_key: Some(key), pressed: false, repeat: false, modifiers }]);
}

/// #1377: holding a zoom key keeps zooming, one step per auto-repeat.
#[test]
fn holding_t_or_r_keeps_zooming_the_timeline() {
    let (ctx, mut app) = app_for_keys();
    let start = app.engine.session().edit.zoom.samples_per_px;
    hold_key(&ctx, &mut app, egui::Key::T, egui::Modifiers::NONE);
    assert_eq!(app.engine.session().edit.zoom.samples_per_px, start / 8.0, "T and two repeats zoom in three steps");
    hold_key(&ctx, &mut app, egui::Key::R, egui::Modifiers::NONE);
    assert_eq!(app.engine.session().edit.zoom.samples_per_px, start, "R and two repeats zoom back out three steps");
}

/// #1377: the registry's Cmd+[ / Cmd+] and the Cmd+Alt+[ / ] waveform zoom repeat too.
#[test]
fn holding_a_zoom_chord_keeps_zooming() {
    let (ctx, mut app) = app_for_keys();
    let cmd = egui::Modifiers { command: true, ..egui::Modifiers::NONE };
    let start = app.engine.session().edit.zoom.samples_per_px;
    hold_key(&ctx, &mut app, egui::Key::OpenBracket, cmd);
    assert_eq!(app.engine.session().edit.zoom.samples_per_px, start * 8.0, "Cmd+[ and two repeats zoom out three steps");
    hold_key(&ctx, &mut app, egui::Key::CloseBracket, cmd);
    assert_eq!(app.engine.session().edit.zoom.samples_per_px, start, "Cmd+] and two repeats zoom in three steps");
    let waveform = app.engine.session().edit.zoom.waveform_zoom;
    hold_key(&ctx, &mut app, egui::Key::CloseBracket, egui::Modifiers { alt: true, ..cmd });
    assert_eq!(app.engine.session().edit.zoom.waveform_zoom, waveform * 8.0, "Cmd+Alt+] and two repeats raise the waveform three steps");
}

/// Only the zoom commands repeat: a held registry chord (Cmd+Z) still undoes once and a held
/// `fixed` key (Enter) still adds one marker.
#[test]
fn holding_cmd_z_or_enter_still_runs_once() {
    let (ctx, mut app) = app_for_keys();
    for _ in 0..3 {
        app.run("track.new", json!({"count": 1, "format": "stereo"})).unwrap();
    }
    let depth = app.engine.undo_history().len();
    hold_key(&ctx, &mut app, egui::Key::Z, egui::Modifiers { command: true, ..egui::Modifiers::NONE });
    assert_eq!(app.engine.undo_history().len(), depth - 1, "auto-repeats of Cmd+Z are ignored");
    let markers = app.engine.session().markers.len();
    hold_key(&ctx, &mut app, egui::Key::Enter, egui::Modifiers::NONE);
    assert_eq!(app.engine.session().markers.len(), markers + 1, "auto-repeats of Enter are ignored");
}

/// A fresh physical Cmd+Z and an identical scripted Cmd+Z in one frame are distinct actions.
/// Matching them by value would swallow the scripted press; provenance keeps both.
#[test]
fn a_fresh_host_press_and_a_scripted_press_both_run() {
    let ctx = egui::Context::default();
    crate::framework::install_headless(&ctx);
    let mut app = super::SoundApp::new(soundcraft_engine::demo::demo_engine(), None, super::Services::default());
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
    let raw = || egui::RawInput { screen_rect: Some(rect), ..Default::default() };
    for _ in 0..4 {
        let mut out = ctx.run_ui(raw(), |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
        });
        out.textures_delta.clear();
    }
    for _ in 0..2 {
        app.run("track.new", json!({"count": 1, "format": "stereo"})).unwrap();
    }
    let depth = app.engine.undo_history().len();
    assert!(depth >= 2, "the test needs two undoable edits");
    let modifiers = egui::Modifiers { command: true, ..egui::Modifiers::NONE };
    for pressed in [true, false] {
        app.synthetic.push(egui::Event::Key { key: egui::Key::Z, physical_key: Some(egui::Key::Z), pressed, repeat: false, modifiers });
    }
    let mut input = raw();
    input.events.push(egui::Event::Key { key: egui::Key::Z, physical_key: Some(egui::Key::Z), pressed: true, repeat: false, modifiers });
    app.raw_input_hook(&ctx, &mut input);
    let mut out = ctx.run_ui(input, |ui| {
        app.logic(ui.ctx());
        app.ui(ui);
    });
    out.textures_delta.clear();
    assert!(app.synthetic_batch.is_none(), "the pass acknowledged the injected batch");
    assert_eq!(app.engine.undo_history().len(), depth - 2, "the physical press and the injected press are separate actions");
    assert!(ctx.input(|i| i.key_down(egui::Key::Z)), "the physical press still holds Z after the injected release");
}

/// A hidden logic-only tick after the hook runs no egui input pass. Repeated hidden ticks that
/// re-hook the retained host input must leave the physical key state and one pending batch
/// untouched.
#[test]
fn a_hidden_logic_tick_after_the_hook_keeps_the_held_key_and_pending_batch() {
    let ctx = egui::Context::default();
    crate::framework::install_headless(&ctx);
    let mut app = super::SoundApp::new(soundcraft_engine::demo::demo_engine(), None, super::Services::default());
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
    let visible = egui::ViewportInfo { inner_rect: Some(rect), ..Default::default() };
    let hidden = egui::ViewportInfo { minimized: Some(true), ..Default::default() };
    let raw = |viewport: egui::ViewportInfo| egui::RawInput {
        screen_rect: Some(rect),
        viewports: [(egui::ViewportId::ROOT, viewport)].into_iter().collect(),
        ..Default::default()
    };
    for _ in 0..4 {
        let mut out = ctx.run_ui(raw(visible.clone()), |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
        });
        out.textures_delta.clear();
    }
    app.run("track.new", json!({"count": 1, "format": "stereo"})).unwrap();
    let depth = app.engine.undo_history().len();
    assert!(depth > 0, "the test needs an undoable edit");
    // Alt+Z keeps Z physically down without firing the plain-Z Commands Focus undo.
    let mut held = raw(visible.clone());
    held.events.push(egui::Event::Key {
        key: egui::Key::Z,
        physical_key: Some(egui::Key::Z),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers { alt: true, ..egui::Modifiers::NONE },
    });
    let mut out = ctx.run_ui(held, |ui| {
        app.logic(ui.ctx());
        app.ui(ui);
    });
    out.textures_delta.clear();
    assert!(ctx.input(|i| i.key_down(egui::Key::Z)));
    assert_eq!(app.engine.undo_history().len(), depth, "holding Alt+Z is not a command");
    let modifiers = egui::Modifiers { command: true, ..egui::Modifiers::NONE };
    for pressed in [true, false] {
        app.synthetic.push(egui::Event::Key { key: egui::Key::Z, physical_key: Some(egui::Key::Z), pressed, repeat: false, modifiers });
    }
    // eframe retains a hook-mutated input across hidden ticks and hands it back to the hook.
    let mut retained = raw(hidden);
    for tick in 0..3 {
        app.raw_input_hook(&ctx, &mut retained);
        assert!(ctx.input(|i| i.key_down(egui::Key::Z)), "hook tick {tick} mutated the held state");
        assert!(app.synthetic_batch.is_some(), "hook tick {tick} dropped the batch");
        assert_eq!(app.engine.undo_history().len(), depth, "hook tick {tick} ran a shortcut");
        let _ = ctx.run_logic(&retained, |ctx| app.logic(ctx));
        assert!(ctx.input(|i| i.key_down(egui::Key::Z)), "hidden tick {tick} erased the physically held key");
        assert!(app.synthetic_batch.is_some(), "hidden tick {tick} applied or dropped the batch");
        assert_eq!(app.engine.undo_history().len(), depth, "hidden tick {tick} ran a shortcut");
    }
    // The deferred batch still reaches the next UI pass exactly once.
    let mut out = ctx.run_ui(retained, |ui| {
        app.logic(ui.ctx());
        app.ui(ui);
    });
    out.textures_delta.clear();
    assert!(app.synthetic_batch.is_none());
    assert_eq!(app.engine.undo_history().len(), depth - 1, "the deferred scripted Cmd+Z ran exactly once");
    assert!(ctx.input(|i| i.key_down(egui::Key::Z)), "the held key survives the deferred pass too");
}

/// A frame that asks for a second layout pass receives the injected key and dispatches it in
/// the first pass. The batch must be acknowledged once, and the physically held key must still
/// be down in the settled pass rather than being cleared by the scripted release.
#[test]
fn a_multi_pass_frame_keeps_the_held_key_and_applies_the_scripted_press_once() {
    let ctx = egui::Context::default();
    crate::framework::install_headless(&ctx);
    let mut app = super::SoundApp::new(soundcraft_engine::demo::demo_engine(), None, super::Services::default());
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
    let raw = || egui::RawInput { screen_rect: Some(rect), ..Default::default() };
    for _ in 0..4 {
        let mut out = ctx.run_ui(raw(), |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
        });
        out.textures_delta.clear();
    }
    app.run("track.new", json!({"count": 1, "format": "stereo"})).unwrap();
    let depth = app.engine.undo_history().len();
    assert!(depth > 0, "the test needs an undoable edit");
    let mut held = raw();
    held.events.push(egui::Event::Key {
        key: egui::Key::Z,
        physical_key: Some(egui::Key::Z),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers { alt: true, ..egui::Modifiers::NONE },
    });
    let mut out = ctx.run_ui(held, |ui| {
        app.logic(ui.ctx());
        app.ui(ui);
    });
    out.textures_delta.clear();
    assert!(ctx.input(|i| i.key_down(egui::Key::Z)));
    let modifiers = egui::Modifiers { command: true, ..egui::Modifiers::NONE };
    for pressed in [true, false] {
        app.synthetic.push(egui::Event::Key { key: egui::Key::Z, physical_key: Some(egui::Key::Z), pressed, repeat: false, modifiers });
    }
    let mut input = raw();
    app.raw_input_hook(&ctx, &mut input);
    let mut first_pass = true;
    let mut out = ctx.run_ui(input, |ui| {
        app.logic(ui.ctx());
        if first_pass {
            first_pass = false;
            // A measurement or grid asks for another layout pass after the widgets ran.
            ui.ctx().request_discard("discard the pass that received the synthetic key");
        }
        app.ui(ui);
    });
    out.textures_delta.clear();
    assert!(out.platform_output.num_completed_passes >= 2, "the frame really ran more than one pass");
    assert!(app.synthetic_batch.is_none(), "the pass that received the batch consumed it");
    assert_eq!(app.engine.undo_history().len(), depth - 1, "one scripted Cmd+Z undid exactly one edit");
    assert_eq!(app.synthetic_applied_batches, 1);
    assert!(ctx.input(|i| i.key_down(egui::Key::Z)), "the held key survives the settled multi-pass frame");
}

/// Losing focus clears the physical key state even when a scripted key batch is in flight. The
/// injected press still runs once, and restoring the host-only state must not bring the stale
/// held key back.
#[test]
fn a_focus_loss_clears_a_held_key_with_a_pending_scripted_press() {
    let ctx = egui::Context::default();
    crate::framework::install_headless(&ctx);
    let mut app = super::SoundApp::new(soundcraft_engine::demo::demo_engine(), None, super::Services::default());
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
    let raw = || egui::RawInput { screen_rect: Some(rect), ..Default::default() };
    for _ in 0..4 {
        let mut out = ctx.run_ui(raw(), |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
        });
        out.textures_delta.clear();
    }
    app.run("track.new", json!({"count": 1, "format": "stereo"})).unwrap();
    let depth = app.engine.undo_history().len();
    assert!(depth > 0, "the test needs an undoable edit");
    let mut held = raw();
    held.events.push(egui::Event::Key {
        key: egui::Key::Z,
        physical_key: Some(egui::Key::Z),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers { alt: true, ..egui::Modifiers::NONE },
    });
    let mut out = ctx.run_ui(held, |ui| {
        app.logic(ui.ctx());
        app.ui(ui);
    });
    out.textures_delta.clear();
    assert!(ctx.input(|i| i.key_down(egui::Key::Z)));
    let modifiers = egui::Modifiers { command: true, ..egui::Modifiers::NONE };
    for pressed in [true, false] {
        app.synthetic.push(egui::Event::Key { key: egui::Key::Z, physical_key: Some(egui::Key::Z), pressed, repeat: false, modifiers });
    }
    let mut input = raw();
    input.events.push(egui::Event::WindowFocused(false));
    app.raw_input_hook(&ctx, &mut input);
    let mut out = ctx.run_ui(input, |ui| {
        app.logic(ui.ctx());
        app.ui(ui);
    });
    out.textures_delta.clear();
    assert!(app.synthetic_batch.is_none(), "the injected batch still ran once after focus loss");
    assert_eq!(app.engine.undo_history().len(), depth - 1);
    assert!(!ctx.input(|i| i.key_down(egui::Key::Z)), "focus loss cleared the held key and the injected release did not resurrect it");
    // The next host frame must not bring the stale key back either.
    let mut out = ctx.run_ui(raw(), |ui| {
        app.logic(ui.ctx());
        app.ui(ui);
    });
    out.textures_delta.clear();
    assert!(!ctx.input(|i| i.key_down(egui::Key::Z)));
    assert_eq!(app.engine.undo_history().len(), depth - 1);
}

/// A host key with the same signature as the pending injection does not acknowledge a batch
/// that was never actually appended. Otherwise a lookalike event could hide a lost scripted
/// action.
#[test]
fn a_host_key_with_the_same_signature_does_not_acknowledge_the_batch() {
    let ctx = egui::Context::default();
    crate::framework::install_headless(&ctx);
    let mut app = super::SoundApp::new(soundcraft_engine::demo::demo_engine(), None, super::Services::default());
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
    let raw = || egui::RawInput { screen_rect: Some(rect), ..Default::default() };
    for _ in 0..4 {
        let mut out = ctx.run_ui(raw(), |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
        });
        out.textures_delta.clear();
    }
    for _ in 0..2 {
        app.run("track.new", json!({"count": 1, "format": "stereo"})).unwrap();
    }
    let depth = app.engine.undo_history().len();
    assert!(depth >= 2, "the test needs two undoable edits");
    let modifiers = egui::Modifiers { command: true, ..egui::Modifiers::NONE };
    // The batch is pending but this pass was not prepared by the hook, so it carries no injected
    // copy. The identical host press is a real action, not the injected one.
    app.synthetic_batch =
        Some(vec![egui::Event::Key { key: egui::Key::Z, physical_key: Some(egui::Key::Z), pressed: true, repeat: false, modifiers }]);
    let mut input = raw();
    input.events.push(egui::Event::Key { key: egui::Key::Z, physical_key: Some(egui::Key::Z), pressed: true, repeat: false, modifiers });
    let mut out = ctx.run_ui(input, |ui| {
        app.logic(ui.ctx());
        app.ui(ui);
    });
    out.textures_delta.clear();
    assert!(app.synthetic_batch.is_some(), "a lookalike host event must not acknowledge the batch");
    assert_eq!(app.synthetic_applied_batches, 0);
    assert_eq!(app.engine.undo_history().len(), depth - 1, "only the real host press ran");
    // The hook then appends the actual injection; that pass acknowledges and runs it once.
    let mut input = raw();
    app.raw_input_hook(&ctx, &mut input);
    let mut out = ctx.run_ui(input, |ui| {
        app.logic(ui.ctx());
        app.ui(ui);
    });
    out.textures_delta.clear();
    assert!(app.synthetic_batch.is_none());
    assert_eq!(app.synthetic_applied_batches, 1);
    assert_eq!(app.engine.undo_history().len(), depth - 2, "the actual injected press ran in addition to the host press");
}

/// The acknowledgement compares key events without egui's rewritten `repeat` flag. Every other
/// identifying field — the logical key, physical key, press/release state and modifiers — still
/// has to match.
#[test]
fn synthetic_key_acknowledgement_ignores_only_the_rewritten_repeat_flag() {
    let modifiers = egui::Modifiers { command: true, ..egui::Modifiers::NONE };
    let sent = egui::Event::Key { key: egui::Key::Z, physical_key: Some(egui::Key::Z), pressed: true, repeat: false, modifiers };
    let mut received = sent.clone();
    if let egui::Event::Key { repeat, .. } = &mut received {
        *repeat = true;
    }
    assert!(super::SoundApp::synthetic_event_received(&sent, &received), "egui's repeat rewrite does not hide the press");
    let mut wrong = received.clone();
    if let egui::Event::Key { key, .. } = &mut wrong {
        *key = egui::Key::X;
    }
    assert!(!super::SoundApp::synthetic_event_received(&sent, &wrong), "a different logical key is not the scripted press");
    let mut wrong = received.clone();
    if let egui::Event::Key { physical_key, .. } = &mut wrong {
        *physical_key = None;
    }
    assert!(!super::SoundApp::synthetic_event_received(&sent, &wrong), "a different physical key is not the scripted press");
    let mut wrong = received.clone();
    if let egui::Event::Key { pressed, .. } = &mut wrong {
        *pressed = false;
    }
    assert!(!super::SoundApp::synthetic_event_received(&sent, &wrong), "a release is not the scripted press");
    let mut wrong = received;
    if let egui::Event::Key { modifiers: got, .. } = &mut wrong {
        *got = egui::Modifiers::NONE;
    }
    assert!(!super::SoundApp::synthetic_event_received(&sent, &wrong), "different modifiers are not the scripted press");
    assert!(!super::SoundApp::synthetic_event_received(&sent, &egui::Event::Text("z".into())), "other variants match exactly");
}

/// A pass that receives the synthetic events and then asks for another layout pass has already
/// dispatched their widget side effects. It must acknowledge the batch: leaving it pending
/// makes the next host frame inject the same click/key again (a double undo, a toggled command,
/// a dialog action run twice).
#[test]
fn a_discarded_pass_acknowledges_the_synthetic_batch_it_received() {
    let ctx = egui::Context::default();
    crate::framework::install_headless(&ctx);
    let mut app = super::SoundApp::new(soundcraft_engine::demo::demo_engine(), None, super::Services::default());
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
    let raw = || egui::RawInput { screen_rect: Some(rect), ..Default::default() };
    for _ in 0..4 {
        let mut out = ctx.run_ui(raw(), |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
        });
        out.textures_delta.clear();
    }
    app.run("track.new", json!({"count": 1, "format": "stereo"})).unwrap();
    let depth = app.engine.undo_history().len();
    assert!(depth > 0, "the test needs an undoable edit");
    // Cmd+Z, queued as egui delivers a real key: press and release together.
    let modifiers = egui::Modifiers { command: true, ..egui::Modifiers::NONE };
    for pressed in [true, false] {
        app.synthetic.push(egui::Event::Key { key: egui::Key::Z, physical_key: None, pressed, repeat: false, modifiers });
    }
    let mut first_pass = true;
    let mut input = raw();
    app.raw_input_hook(&ctx, &mut input);
    let mut out = ctx.run_ui(input, |ui| {
        app.logic(ui.ctx());
        if first_pass {
            first_pass = false;
            // A measurement or grid asks for another layout pass after the widgets ran.
            ui.ctx().request_discard("discard the pass that received the synthetic key");
        }
        app.ui(ui);
    });
    out.textures_delta.clear();
    assert!(app.synthetic_batch.is_none(), "the pass that received the batch consumed it");
    assert_eq!(app.engine.undo_history().len(), depth - 1, "one Cmd+Z undid exactly one edit");
    assert_eq!(app.synthetic_applied_batches, 1);
    // The following host frame must not replay the same key.
    let mut input = raw();
    app.raw_input_hook(&ctx, &mut input);
    let mut out = ctx.run_ui(input, |ui| {
        app.logic(ui.ctx());
        app.ui(ui);
    });
    out.textures_delta.clear();
    assert_eq!(app.engine.undo_history().len(), depth - 1, "a later frame must not undo a second time");
    assert_eq!(app.synthetic_applied_batches, 1);
}

/// The real toolbar tempo `DragValue`/`TextEdit` consumes scripted keys from
/// `InputState.events` (arrow navigation), yet each scripted edit, navigation step and cut is
/// dispatched exactly once. A post-widget acknowledgement would miss the consumed press, keep
/// the batch pending and apply it again on the next frame.
#[test]
fn real_widgets_apply_a_scripted_edit_navigation_and_cut_once_despite_consuming_the_events() {
    struct Rig {
        ctx: egui::Context,
        app: SoundApp,
        shapes: Vec<egui::epaint::ClippedShape>,
    }

    impl Rig {
        /// A 1600x1000 rig over a one-track session, warmed for four frames.
        fn new() -> Self {
            let mut engine = soundcraft_engine::Engine::default();
            engine.execute("track.new", &json!({})).unwrap();
            let mut rig = Self { ctx: egui::Context::default(), app: SoundApp::new(engine, None, Services::default()), shapes: Vec::new() };
            crate::framework::install_headless(&rig.ctx);
            rig.frames(4);
            rig
        }

        /// A blank 1600x1000 host frame.
        fn raw(&self) -> egui::RawInput {
            let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0));
            egui::RawInput { screen_rect: Some(rect), ..Default::default() }
        }

        /// Run one UI pass with `events`, keeping the emitted shapes for position lookups.
        fn frame(&mut self, events: Vec<egui::Event>) {
            let mut input = self.raw();
            input.events = events;
            self.app.raw_input_hook(&self.ctx, &mut input);
            let mut out = self.ctx.run_ui(input, |ui| {
                self.app.logic(ui.ctx());
                self.app.ui(ui);
            });
            out.textures_delta.clear();
            self.shapes = out.shapes;
        }

        /// Advance `n` blank frames.
        fn frames(&mut self, n: usize) {
            for _ in 0..n {
                self.frame(Vec::new());
            }
        }

        /// Queue events as scripted input and run one frame.
        fn synthetic(&mut self, events: Vec<egui::Event>) {
            self.app.synthetic.extend(events);
            self.frame(Vec::new());
        }

        /// The session tempo at tick 0.
        fn bpm(&self) -> f64 {
            self.app.engine.session().tempo.tempo_at_tick(0)
        }

        /// Centre of the toolbar tempo, which shows `bpm` with four decimals.
        fn field(&self, bpm: f64) -> egui::Pos2 {
            let text = format!("{bpm:.4}");
            self.shapes
                .iter()
                .find_map(|c| match &c.shape {
                    egui::Shape::Text(t) if t.galley.text() == text => Some(t.galley.rect.translate(t.pos.to_vec2()).center()),
                    _ => None,
                })
                .expect("tempo not in the toolbar")
        }

        /// Send a primary press or release at `at` in its own frame.
        fn button(&mut self, at: egui::Pos2, pressed: bool) {
            self.frame(vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE },
            ]);
        }

        /// Press and release at `at`, then let the UI settle for two frames.
        fn click(&mut self, at: egui::Pos2) {
            self.button(at, true);
            self.button(at, false);
            self.frames(2);
        }
    }

    let key = |key: egui::Key, modifiers: egui::Modifiers| {
        [
            egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers },
            egui::Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers },
        ]
    };
    let mut rig = Rig::new();
    let mut applied = rig.app.synthetic_applied_batches;

    // Edit: typing replaces the selected tempo, and Enter commits it once.
    let at = rig.field(120.0);
    rig.click(at);
    assert!(rig.ctx.egui_wants_keyboard_input(), "the real tempo TextEdit has focus");
    rig.synthetic(vec![egui::Event::Text("98.5".into())]);
    rig.synthetic(key(egui::Key::Enter, egui::Modifiers::NONE).to_vec());
    rig.frames(2);
    assert!((rig.bpm() - 98.5).abs() < 1e-9, "the scripted edit applied once: {}", rig.bpm());
    assert!(rig.app.synthetic_batch.is_none());
    assert_eq!(rig.app.synthetic_applied_batches, applied + 2);
    applied = rig.app.synthetic_applied_batches;

    // Navigation: the focused DragValue consumes ArrowUp out of InputState.events.
    rig.frames(6); // The scripted gesture's pointer grace must end before a real click.
    rig.click(rig.field(98.5));
    assert!(rig.ctx.egui_wants_keyboard_input(), "the real tempo DragValue is editing");
    rig.synthetic(key(egui::Key::ArrowUp, egui::Modifiers::NONE).to_vec());
    assert!(
        !rig.ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { key: egui::Key::ArrowUp, pressed: true, .. }))),
        "the real DragValue consumed the injected ArrowUp press"
    );
    assert!(rig.app.synthetic_batch.is_none(), "the pass that let DragValue consume ArrowUp still acknowledged it");
    let stepped = rig.bpm();
    assert!((stepped - 98.6).abs() < 1e-9, "one scripted navigation step: {stepped}");
    rig.frames(2);
    assert!((rig.bpm() - stepped).abs() < 1e-9, "a later frame must not step again");
    assert_eq!(rig.app.synthetic_applied_batches, applied + 1);
    applied = rig.app.synthetic_applied_batches;

    // Cut: select the tempo text and cut it once. The value only changes on commit, so cancel
    // with Escape and keep the previous tempo.
    rig.frames(6);
    rig.click(rig.field(stepped));
    assert!(rig.ctx.egui_wants_keyboard_input(), "the real tempo TextEdit is editing again");
    rig.synthetic(key(egui::Key::A, egui::Modifiers { command: true, ..egui::Modifiers::NONE }).to_vec());
    rig.synthetic(vec![egui::Event::Cut]);
    assert!(rig.app.synthetic_batch.is_none(), "the scripted cut was acknowledged");
    assert!(
        !rig.shapes.iter().any(|c| matches!(&c.shape, egui::Shape::Text(t) if t.galley.text() == "98.6000")),
        "the scripted cut removed the selected tempo text"
    );
    assert_eq!(rig.app.synthetic_applied_batches, applied + 2);
    rig.synthetic(key(egui::Key::Escape, egui::Modifiers::NONE).to_vec());
    rig.frames(2);
    assert!((rig.bpm() - stepped).abs() < 1e-9, "cutting the edit text and cancelling leaves the tempo unchanged");
}

/// A hidden logic-only tick has no fresh input: the last pass's pointer must not write Touch
/// automation or leave the fader gesture stuck.
#[test]
fn a_hidden_tick_does_not_write_automation_from_the_last_pass_pointer() {
    let ctx = egui::Context::default();
    crate::framework::install_headless(&ctx);
    let mut app = super::SoundApp::new(soundcraft_engine::demo::demo_engine(), None, super::Services::default());
    let kick = app.engine.session().track_by_name("Kick").unwrap().id;
    app.run("mix.automation_mode", json!({"tracks": ["Kick"], "mode": "touch"})).unwrap();
    app.run("transport.locate", json!({"at": 0})).unwrap();
    app.run("transport.play", json!({})).unwrap();
    app.handle_transport(0.0);
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
    let pos = egui::pos2(700.0, 450.0);
    let press = egui::RawInput {
        screen_rect: Some(rect),
        events: vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE },
        ],
        ..Default::default()
    };
    let mut out = ctx.run_ui(press, |ui| {
        app.logic(ui.ctx());
        app.ui(ui);
    });
    out.textures_delta.clear();
    assert!(ctx.input(|i| i.pointer.any_down()), "the visible pass left the pointer down");
    let start_db = app.engine.session().track(kick).unwrap().mixer.volume_db;
    app.gesture = Some(super::Gesture::Fader { track: kick, start_db });
    app.last_write_at = i64::MIN;
    let points = |app: &super::SoundApp| {
        app.engine.session().track(kick).and_then(|t| t.lane(&soundcraft_model::AutoParam::Volume)).map_or(0, |l| l.points.len())
    };
    let before = points(&app);
    let hidden = egui::ViewportInfo { minimized: Some(true), ..Default::default() };
    let raw = egui::RawInput { screen_rect: Some(rect), viewports: [(egui::ViewportId::ROOT, hidden)].into_iter().collect(), ..Default::default() };
    let _ = ctx.run_logic(&raw, |ctx| app.logic(ctx));
    assert!(app.gesture.is_none(), "visibility loss drops the transient fader gesture");
    assert_eq!(points(&app), before, "a hidden tick wrote automation from the stale pointer");
    app.run("transport.stop", json!({})).unwrap();
}

/// The font-gated first pass returns before layout, so it cannot have dispatched the batch
/// and must leave it pending for the first laid-out pass.
#[test]
fn a_font_gated_pass_does_not_ack_the_pending_synthetic_batch() {
    let ctx = egui::Context::default();
    crate::framework::install_headless(&ctx);
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
    let raw = || egui::RawInput { screen_rect: Some(rect), ..Default::default() };
    app.synthetic.push(egui::Event::Text("x".into()));
    let mut input = raw();
    app.raw_input_hook(&ctx, &mut input);
    let mut out = ctx.run_ui(input, |ui| {
        app.logic(ui.ctx());
        app.ui(ui);
    });
    out.textures_delta.clear();
    // The fonts load in the gated first pass, which asks for a discard pass (`craft_ui::fonts::load`); that pass
    // lays out with them but gets no input events, so neither pass acknowledges the batch.
    assert!(app.fonts_installed, "the first pass installs fonts");
    assert!(app.synthetic_batch.is_some(), "the font gate returns before the acknowledgement");
    assert_eq!(app.synthetic_applied_batches, 0);
    // The next hook offers the same batch to the first laid-out pass, which applies it once.
    let mut input = raw();
    app.raw_input_hook(&ctx, &mut input);
    let mut out = ctx.run_ui(input, |ui| {
        app.logic(ui.ctx());
        app.ui(ui);
    });
    out.textures_delta.clear();
    assert!(app.fonts_ready);
    assert!(app.synthetic_batch.is_none());
    assert_eq!(app.synthetic_applied_batches, 1);
    // And the following frame must not replay it.
    let mut input = raw();
    app.raw_input_hook(&ctx, &mut input);
    let mut out = ctx.run_ui(input, |ui| {
        app.logic(ui.ctx());
        app.ui(ui);
    });
    out.textures_delta.clear();
    assert_eq!(app.synthetic_applied_batches, 1);
}

/// A settled pass that never received the injected events (for example a forced second pass
/// after a font-gated first pass) must not consume the pending batch.
#[test]
fn a_settled_pass_that_did_not_receive_the_batch_does_not_ack_it() {
    let ctx = egui::Context::default();
    crate::framework::install_headless(&ctx);
    let mut app = super::SoundApp::new(soundcraft_engine::demo::demo_engine(), None, super::Services::default());
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
    let raw = || egui::RawInput { screen_rect: Some(rect), ..Default::default() };
    for _ in 0..4 {
        let mut out = ctx.run_ui(raw(), |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
        });
        out.textures_delta.clear();
    }
    app.synthetic_batch = Some(vec![egui::Event::Text("x".into())]);
    let mut out = ctx.run_ui(raw(), |ui| {
        app.logic(ui.ctx());
        app.ui(ui);
    });
    out.textures_delta.clear();
    assert!(app.synthetic_batch.is_some(), "a pass without the events keeps the batch pending");
    assert_eq!(app.synthetic_applied_batches, 0);
    let mut injected = raw();
    app.raw_input_hook(&ctx, &mut injected);
    let mut out = ctx.run_ui(injected, |ui| {
        app.logic(ui.ctx());
        app.ui(ui);
    });
    out.textures_delta.clear();
    assert_eq!(app.synthetic_applied_batches, 1);
    assert!(app.synthetic_batch.is_none());
}

/// The transport simulation advances by real elapsed monotonic time, not by a full frame step
/// per call and not by the stale UI input clock.
#[test]
fn transport_simulation_advances_by_monotonic_elapsed_time_only() {
    let ctx = egui::Context::default();
    let mut app = super::SoundApp::new(soundcraft_engine::demo::demo_engine(), None, super::Services::default());
    app.sim = Some((0, None, None));
    app.engine.transport.playing = true;
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0))), ..Default::default() };
    let _ = ctx.run_logic(&raw, |ctx| app.logic(ctx));
    // Two passes of one host frame must not each advance a full predicted frame.
    let before = app.position();
    let _ = ctx.run_logic(&raw, |ctx| app.logic(ctx));
    let same_frame = app.position() - before;
    assert!(same_frame.abs() < 480, "a repeated pass advanced {same_frame} samples");
    app.advance_test_clock(std::time::Duration::from_millis(200));
    let _ = ctx.run_logic(&raw, |ctx| app.logic(ctx));
    let elapsed = app.position() - before;
    let expected = (0.2 * app.engine.session().sample_rate.as_f64()) as i64;
    assert!((elapsed - expected).abs() < expected / 20, "200 ms advanced {elapsed} samples, expected about {expected}");
    app.engine.transport.playing = false;
    app.sim = None;
}
/// One host iteration: the raw-input hook, then logic and UI in a single pass.
fn run_host_frame(app: &mut SoundApp, ctx: &egui::Context, mut input: egui::RawInput) {
    app.raw_input_hook(ctx, &mut input);
    let mut output = ctx.run_ui(input, |ui| {
        app.logic(ui.ctx());
        app.ui(ui);
    });
    output.textures_delta.clear();
}

/// Run one frame that discards its first layout pass; returns how many passes ran.
fn run_host_frame_discarding_first_pass(app: &mut SoundApp, ctx: &egui::Context, input: egui::RawInput) -> usize {
    let mut passes = 0;
    let mut output = ctx.run_ui(input, |ui| {
        app.logic(ui.ctx());
        passes += 1;
        if passes == 1 {
            ui.ctx().request_discard("plugin gesture must survive a second layout pass");
        }
        app.ui(ui);
    });
    output.textures_delta.clear();
    passes
}

/// The editor-poll fixture: each poll counts itself, takes the queued edits and, for the gestures that
/// ended, captures the instrument state `latest` holds.
fn poll_fixture(
    reports: &std::rc::Rc<std::cell::RefCell<Vec<soundcraft_playback::EditorEdit>>>,
    latest: &std::rc::Rc<std::cell::Cell<u8>>,
    polls: &std::rc::Rc<std::cell::Cell<i32>>,
    captures: &std::rc::Rc<std::cell::RefCell<Vec<(soundcraft_model::TrackId, usize)>>>,
) -> super::EditorPollFixture {
    let (poll_reports, poll_latest, poll_count, poll_captures) = (reports.clone(), latest.clone(), polls.clone(), captures.clone());
    Box::new(move |pending| {
        poll_count.set(poll_count.get() + 1);
        let edits = std::mem::take(&mut *poll_reports.borrow_mut());
        super::editor_changes(
            pending,
            edits,
            Vec::new(),
            |_| false,
            |due| {
                poll_captures.borrow_mut().extend_from_slice(due);
                due.iter().map(|&(track, slot)| (track, slot, vec![poll_latest.get(), 1])).collect()
            },
        )
    })
}

/// Plugin queues are drained once per host iteration, rather than once per discarded pass.
/// The fixture replaces only native polling; the real raw hook, logic/UI, scheduler and
/// engine state/undo commands run normally.
#[test]
fn editor_gesture_polling_survives_discarded_and_hidden_host_iterations() {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    let ctx = egui::Context::default();
    crate::framework::install_headless(&ctx);
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
    let raw = || egui::RawInput { screen_rect: Some(rect), ..Default::default() };
    for _ in 0..4 {
        run_host_frame(&mut app, &ctx, raw());
    }
    let keys = app.engine.session().track_by_name("Keys").unwrap().id;
    let original = instrument_state(&app, keys);
    let revision = app.engine.revision;
    let undo = app.engine.undo_history().len();
    let history = app.engine.undo_history();
    let journal = app.engine.journal.clone();
    let state_command = soundcraft_engine::find_command("mix.insert_state").unwrap();
    assert!(!state_command.undoable && !state_command.journal, "this fixture exercises state-only instrument persistence");
    assert!(!app.engine.is_dirty());
    let reports = Rc::new(RefCell::new(Vec::<soundcraft_playback::EditorEdit>::new()));
    let latest = Rc::new(Cell::new(1u8));
    let polls = Rc::new(Cell::new(0));
    let captures = Rc::new(RefCell::new(Vec::new()));
    app.editor_poll_fixture = Some(poll_fixture(&reports, &latest, &polls, &captures));
    reports.borrow_mut().push((keys, soundcraft_mix::INSTRUMENT_SLOT, "cutoff".into(), 1.0));
    let mut input = raw();
    app.raw_input_hook(&ctx, &mut input);
    let passes = run_host_frame_discarding_first_pass(&mut app, &ctx, input);
    assert!(passes >= 2, "the regression must actually force a discarded pass");
    assert_eq!(polls.get(), 1, "the rerun cannot drain an empty editor queue");
    assert!(captures.borrow().is_empty(), "the ongoing gesture has not ended");
    assert_eq!(app.editor_states, [(keys, soundcraft_mix::INSTRUMENT_SLOT)]);
    assert_eq!(instrument_state(&app, keys), original);
    assert_eq!(app.engine.revision, revision);
    assert_eq!(app.engine.undo_history().len(), undo);
    assert!(app.has_unsaved_changes(), "pending editor work still needs autosave/recovery");

    // The next host hook is hidden: it still polls the continuing gesture despite a stale
    // discarded-pass index and without drawing any UI.
    latest.set(2);
    reports.borrow_mut().push((keys, soundcraft_mix::INSTRUMENT_SLOT, "cutoff".into(), 2.0));
    let mut hidden = raw();
    hidden.viewports.get_mut(&egui::ViewportId::ROOT).unwrap().minimized = Some(true);
    app.raw_input_hook(&ctx, &mut hidden);
    let _ = ctx.run_logic(&hidden, |ctx| app.logic(ctx));
    let _ = ctx.run_logic(&hidden, |ctx| app.logic(ctx));
    assert_eq!(polls.get(), 2, "hidden hook rearms exactly one poll, not one per logic callback");
    assert!(captures.borrow().is_empty());
    assert_eq!(app.editor_states, [(keys, soundcraft_mix::INSTRUMENT_SLOT)]);
    assert_eq!(instrument_state(&app, keys), original);
    assert_eq!(app.engine.revision, revision);

    // A genuine next-iteration empty poll ends the gesture and persists its latest state.
    app.raw_input_hook(&ctx, &mut hidden);
    let _ = ctx.run_logic(&hidden, |ctx| app.logic(ctx));
    assert_eq!(polls.get(), 3);
    assert_eq!(*captures.borrow(), [(keys, soundcraft_mix::INSTRUMENT_SLOT)]);
    assert!(app.editor_states.is_empty());
    assert_eq!(instrument_state(&app, keys), Some(vec![2, 1]));
    assert_eq!(app.engine.revision, revision.wrapping_add(1), "the completed gesture persists exactly one document revision");
    assert!(app.engine.is_dirty(), "captured instrument state is unsaved document work");
    assert_eq!(app.engine.undo_history().len(), undo, "state-only instrument persistence does not create an undo step");
    assert_eq!(app.engine.undo_history(), history, "state capture does not replace another history entry");
    assert_eq!(app.engine.journal, journal, "plugin-state blobs are not journaled");
    let settled_revision = app.engine.revision;
    app.raw_input_hook(&ctx, &mut hidden);
    let _ = ctx.run_logic(&hidden, |ctx| app.logic(ctx));
    assert_eq!(polls.get(), 4, "a fresh empty host iteration is still live");
    assert_eq!(captures.borrow().len(), 1, "the completed gesture is captured once");
    assert_history_unchanged(&app, settled_revision, undo, &history, &journal);
}

/// The engine's revision, undo history and journal are as they were.
fn assert_history_unchanged(
    app: &SoundApp,
    revision: u64,
    undo: usize,
    history: &[String],
    journal: &std::collections::VecDeque<(String, serde_json::Value)>,
) {
    assert_eq!(app.engine.revision, revision);
    assert_eq!(app.engine.undo_history().len(), undo);
    assert_eq!(app.engine.undo_history(), history);
    assert_eq!(&app.engine.journal, journal);
}

#[test]
fn automation_latch_prime_starts_only_prepared_sends_and_stop_clears_them() {
    use soundcraft_model::{AutoParam, ChannelFormat, Route, SendSlot, Session, TrackKind};
    let mut s = Session::default();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Latch source"));
    let bus = s.add_bus("Send", ChannelFormat::Stereo);
    let t = s.track_mut(track).unwrap();
    t.mixer.sends[0] = Some(SendSlot::new(Route::Bus(bus)));
    t.mixer.sends[1] = Some(SendSlot::new(Route::Bus(bus)));
    t.lane_mut(&AutoParam::SendLevel(1)).set_point(45, -18.0);
    t.lane_mut(&AutoParam::Volume).set_point(60, -10.0);
    let other_send = t.lane(&AutoParam::SendLevel(1)).unwrap().clone();
    let main_volume = t.lane(&AutoParam::Volume).unwrap().clone();
    let mut app = SoundApp::new(soundcraft_engine::Engine::new(s), None, Services::default());
    app.run("mix.automation_mode", json!({"track": track.0, "mode": "latch"})).unwrap();
    let prime = json!({"action": "prime", "track": track.0, "param": "send_a_level"});
    assert!(app.run("automation.latch_prime", prime.clone()).is_err());
    app.run("ui.set", json!({"allow_latch_prime_in_stop": true})).unwrap();
    app.run("mix.send_level", json!({"track": track.0, "slot": 0, "db": -6.0})).unwrap();
    app.gesture = Some(super::Gesture::SendFader { track, slot: 0 });
    app.remember_stopped_latch_gesture();
    app.gesture = None;
    let status = app.run("automation.latch_prime", json!({"action": "list"})).unwrap();
    assert_eq!(status["primed"], json!([{"track": track.0, "param": "send_a_level"}]));
    assert!(app.engine.session().track(track).unwrap().lane(&AutoParam::SendLevel(0)).is_none());

    let start = 4800;
    app.run("transport.play", json!({"from": start})).unwrap();
    app.handle_transport(0.03);
    app.write_automation();
    let t = app.engine.session().track(track).unwrap();
    let prepared = t.lane(&AutoParam::SendLevel(0)).unwrap();
    assert_eq!(prepared.points.first().unwrap().at, start);
    assert!(prepared.points.iter().any(|p| p.at > start && p.value == -6.0));
    assert_eq!(t.lane(&AutoParam::SendLevel(1)), Some(&other_send));
    assert_eq!(t.lane(&AutoParam::Volume), Some(&main_volume));
    app.run("transport.stop", json!({})).unwrap();
    app.handle_transport(0.0);
    let prepared = app.engine.session().track(track).unwrap().lane(&AutoParam::SendLevel(0)).unwrap().clone();

    for clear in ["transport.stop", "automation.latch_prime"] {
        app.run("automation.latch_prime", prime.clone()).unwrap();
        app.run(clear, json!({"action": "clear"})).unwrap();
        app.handle_transport(0.0);
        assert_eq!(app.run("automation.latch_prime", json!({})).unwrap()["primed"], json!([]));
    }
    app.run("transport.play", json!({"from": start + 10_000})).unwrap();
    app.handle_transport(0.1);
    app.write_automation();
    assert_eq!(app.engine.session().track(track).unwrap().lane(&AutoParam::SendLevel(0)), Some(&prepared));
}

#[test]
fn automation_latch_punch_preserves_preroll_and_writes_at_the_exact_boundary() {
    use soundcraft_model::{AutoParam, ChannelFormat, Session, TrackKind};
    use soundcraft_time::Range;
    let mut s = Session::default();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Latch punch"));
    let mixer = &mut s.track_mut(track).unwrap().mixer;
    mixer.volume_db = -6.0;
    mixer.automation_mode = soundcraft_model::AutomationMode::Latch;
    let volume = s.track_mut(track).unwrap().lane_mut(&AutoParam::Volume);
    for (at, db) in [(0, -18.0), (3_000, -24.0), (8_000, -30.0), (20_000, -36.0)] {
        volume.set_point(at, db);
    }
    let original = volume.clone();
    let punch = 7_003;
    s.edit.selection = Range::new(punch, 20_000);
    s.edit.pre_post_roll = true;
    s.edit.pre_roll = 6_000;
    let mut app = SoundApp::new(soundcraft_engine::Engine::new(s), None, Services::default());
    app.run("ui.set", json!({"allow_latch_prime_in_stop": true})).unwrap();
    app.run("automation.latch_prime", json!({"action": "prime", "track": track.0, "param": "volume"})).unwrap();
    assert_eq!(app.run("automation.latch_prime", json!({"action": "set_punch"})).unwrap()["punch_at"], punch);
    let lane = |app: &SoundApp| app.engine.session().track(track).unwrap().lane(&AutoParam::Volume).unwrap().clone();
    app.run("transport.play", json!({})).unwrap();
    app.handle_transport(0.03);
    app.write_automation();
    // A movement during preroll updates the prepared value but cannot start recording early.
    app.pointer_down = true;
    app.gesture = Some(super::Gesture::Fader { track, start_db: -6.0 });
    app.run("mix.volume", json!({"track": track.0, "db": -8.0})).unwrap();
    app.handle_transport(0.04);
    app.write_automation();
    assert!(app.engine.transport.position < punch);
    assert_eq!(lane(&app), original);
    app.pointer_down = false;
    app.gesture = None;

    app.handle_transport(0.08);
    let sampled = app.engine.transport.position;
    assert!(sampled > punch);
    app.write_automation();
    let after = lane(&app);
    for at in [0, 3_001, punch - 2, punch - 1] {
        assert!((after.value_at(at, 0.0) - original.value_at(at, 0.0)).abs() < 1e-5, "changed preroll at {at}");
    }
    assert_eq!(after.value_at(punch, 0.0), -8.0);
    assert!(after.points.iter().any(|point| point.at == punch && point.value == -8.0));
    assert!(after.points.iter().any(|point| point.at == sampled && point.value == -8.0));
    assert!(after.points.contains(original.points.last().unwrap()));
    assert_eq!(app.run("automation.latch_prime", json!({"action": "list"})).unwrap()["punch_at"], serde_json::Value::Null);
}

#[test]
fn resume_last_latch_rejoins_the_saved_punch_without_changing_preroll_pcm() {
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{AutoParam, AutomationMode, ChannelFormat, Clip, FileFormat, Session, TrackKind};
    use soundcraft_time::Range;

    let mut s = Session::default();
    let lead = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Latch lead"));
    let other = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Unlatched fader"));
    for id in [lead, other] {
        let track = s.track_mut(id).unwrap();
        track.mixer.volume_db = -6.0;
        track.mixer.automation_mode = AutomationMode::Latch;
        for (at, db) in [(0, -22.0), (4_000, -18.0), (18_000, -26.0)] {
            track.lane_mut(&AutoParam::Volume).set_point(at, db);
        }
    }
    let audio = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![vec![0.25; 20_000]] };
    let source = soundcraft_engine::io::add_source(&mut s, "Generated latch tone", audio, None, FileFormat::Wav);
    let clip = Clip::audio(s.new_clip_id(), "Latch tone", source, 0, 0, 20_000);
    soundcraft_engine::edit::place_clip(&mut s, lead, clip);
    let punch = 7_003;
    let mut app = SoundApp::new(soundcraft_engine::Engine::new(s), None, Services::default());
    let lane = |app: &SoundApp, id| app.engine.session().track(id).unwrap().lane(&AutoParam::Volume).unwrap().clone();
    let render = |app: &SoundApp| soundcraft_mix::render_range(app.engine.session(), Range::new(0, 12_000), 128);
    let untouched = lane(&app, other);
    app.run("ui.set", json!({"allow_latch_prime_in_stop": true})).unwrap();
    app.run("automation.latch_prime", json!({"action": "prime", "track": lead, "param": "volume"})).unwrap();
    app.run("automation.latch_prime", json!({"action": "set_punch", "at": punch})).unwrap();
    app.run("transport.play", json!({"from": 1_000})).unwrap();
    app.handle_transport(0.2);
    app.write_automation();
    app.run("transport.stop", json!({})).unwrap();
    app.handle_transport(0.0);
    assert!(app.can_prepare_saved_latch());
    let first_pass = lane(&app, lead);
    assert_eq!(first_pass.value_at(punch, 0.0), -6.0);
    let first_pcm = render(&app);

    app.run("mix.volume", json!({"track": lead, "db": -12.0})).unwrap();
    app.run("window.automation", json!({})).unwrap();
    let mut h = Harness::builder()
        .with_context_setup(crate::framework::install_headless)
        .with_size(egui::vec2(1_400.0, 1_050.0))
        .build_ui_state(|ui, app| crate::panels::windows::show(app, ui.ctx()), app);
    h.run_steps(4);
    h.get_by_label("Resume Last Latch Pass").click();
    h.run_steps(2);
    let app = h.state_mut();
    let prepared = app.run("automation.latch_prime", json!({"action": "list"})).unwrap();
    assert_eq!(prepared["punch_at"], punch);
    assert_eq!(prepared["primed"], json!([{"track": lead, "param": "volume"}]));
    app.run("transport.play", json!({"from": 1_200})).unwrap();
    app.handle_transport(0.03);
    app.write_automation();
    assert!(app.engine.transport.position < punch);
    assert_eq!(lane(app, lead), first_pass);
    app.handle_transport(0.15);
    app.write_automation();
    app.run("transport.stop", json!({})).unwrap();
    app.handle_transport(0.0);
    assert_eq!(lane(app, lead).value_at(punch, 0.0), -12.0);
    assert_eq!(lane(app, other), untouched);
    let resumed_pcm = render(app);
    assert_eq!(&resumed_pcm[0][..punch as usize], &first_pcm[0][..punch as usize]);
    assert!((resumed_pcm[0][9_000] / first_pcm[0][9_000] - 10_f32.powf(-6.0 / 20.0)).abs() < 1e-6);
}

fn touch_mute_playback_fixture(points: &[(i64, f32)]) -> (soundcraft_model::Session, TrackId, usize) {
    use soundcraft_model::{AutoParam, AutomationMode, ChannelFormat, Clip, Session, SourceAudio, SourceId, TrackKind};
    use std::sync::Arc;
    let mut s = Session::default();
    let duration = 2_048;
    let source = SourceId(70);
    s.pool.insert(
        source,
        Arc::new(SourceAudio::new(craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![vec![0.25; duration]] })),
    );
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Tone"));
    let clip = Clip::audio(s.new_clip_id(), "Steady tone", source, 0, 0, duration as i64);
    let t = s.track_mut(track).unwrap();
    t.playlist_mut().unwrap().clips.push(clip);
    t.mixer.automation_mode = AutomationMode::Touch;
    let mute = t.lane_mut(&AutoParam::Mute);
    for &(at, value) in points {
        mute.set_point(at, value);
    }
    (s, track, duration)
}

#[test]
fn automation_fader_preview_auditions_cancels_and_commits_one_edit() {
    use soundcraft_model::AutoParam;
    use soundcraft_time::Range;
    let (mut s, track, duration) = touch_mute_playback_fixture(&[]);
    let target = s.track_mut(track).unwrap();
    target.lane_mut(&AutoParam::Volume).set_point(0, -18.0);
    target.lane_mut(&AutoParam::Volume).set_point(duration as i64, -18.0);
    let unrelated = s.add_track(soundcraft_model::TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some("Untouched"));
    let tr = s.track_mut(unrelated).unwrap();
    tr.mixer.automation_mode = soundcraft_model::AutomationMode::Write;
    tr.lane_mut(&AutoParam::Volume).set_point(100, -9.0);
    let render = |s: &soundcraft_model::Session| soundcraft_mix::render_range(s, Range::new(0, duration as i64), 64);
    let original = render(&s);
    let mut app = SoundApp::new(soundcraft_engine::Engine::new(s), None, Services::default());
    app.run("edit.select", json!({"track": track.0, "start": 640, "end": 1280})).unwrap();
    app.run("transport.play", json!({"from": 640})).unwrap();
    app.handle_transport(0.0);
    let doc = app.engine.session_arc();
    let history = app.engine.undo_history().len();

    app.run("automation.preview", json!({"action": "begin"})).unwrap();
    app.move_track_fader(track, -6.0, true);
    app.handle_transport(0.005);
    app.write_automation();
    assert_eq!(app.displayed_volume(doc.track(track).unwrap()), -6.0);
    let preview = render(&app.playback_session());
    let (stored, louder) = original.iter().flatten().zip(preview.iter().flatten()).find(|(stored, _)| stored.abs() > 0.01).unwrap();
    assert!((louder / stored - 10.0_f32.powf(12.0 / 20.0)).abs() < 1e-4);
    assert!(std::sync::Arc::ptr_eq(&doc, &app.engine.session_arc()));
    assert_eq!(app.engine.undo_history().len(), history);
    app.run("automation.preview", json!({"action": "cancel"})).unwrap();
    assert_eq!(render(&app.playback_session()), original);
    assert!(std::sync::Arc::ptr_eq(&doc, &app.engine.session_arc()));

    app.run("automation.preview", json!({"action": "begin"})).unwrap();
    app.run("mix.volume", json!({"track": track.0, "db": -6.0})).unwrap();
    app.run("automation.preview", json!({"action": "commit"})).unwrap();
    let session = app.engine.session();
    let lane = session.track(track).unwrap().lane(&AutoParam::Volume).unwrap();
    assert_eq!(lane.value_at(640, 0.0), -6.0);
    assert_eq!(lane.value_at(1279, 0.0), -6.0);
    assert_eq!(lane.value_at(639, 0.0), -18.0);
    assert_eq!(lane.value_at(1280, 0.0), -18.0);
    assert_eq!(session.track(track).unwrap().mixer.volume_db, doc.track(track).unwrap().mixer.volume_db);
    assert_eq!(session.track(unrelated).unwrap().automation, doc.track(unrelated).unwrap().automation);
    assert_eq!(app.engine.undo_history().len(), history + 1);
    assert!(app.engine.undo());
    assert_eq!(render(&app.playback_session()), original);
}

#[test]
fn automation_preview_audition_switch_preserves_proposals_for_commit() {
    use soundcraft_model::AutoParam;
    use soundcraft_time::Range;
    let (mut s, track, duration) = touch_mute_playback_fixture(&[]);
    let lane = s.track_mut(track).unwrap().lane_mut(&AutoParam::Volume);
    lane.set_point(0, -18.0);
    lane.set_point(duration as i64, -18.0);
    let render = |s: &soundcraft_model::Session| soundcraft_mix::render_range(s, Range::new(0, duration as i64), 64);
    let stored_pcm = render(&s);
    let mut app = SoundApp::new(soundcraft_engine::Engine::new(s), None, Services::default());
    app.run("edit.select", json!({"track": track.0, "start": 640, "end": 1280})).unwrap();
    app.run("transport.play", json!({"from": 640})).unwrap();
    app.handle_transport(0.0);

    app.run("automation.preview", json!({"action": "begin"})).unwrap();
    app.move_track_fader(track, -6.0, true);
    let proposed_pcm = render(&app.playback_session());
    assert_ne!(proposed_pcm, stored_pcm);
    let original = app.engine.session_arc();
    let rev = app.engine.revision;
    let history = app.engine.undo_history().len();

    for _ in 0..2 {
        let status = app.run("automation.preview", json!({"action": "audition_stored"})).unwrap();
        assert_eq!(status, json!({"active": true, "controls": 1, "audition": "stored"}));
        assert_eq!(app.displayed_volume(original.track(track).unwrap()), -18.0);
        assert_eq!(render(&app.playback_session()), stored_pcm);
        app.write_automation();

        let status = app.run("automation.preview", json!({"action": "audition_proposed"})).unwrap();
        assert_eq!(status, json!({"active": true, "controls": 1, "audition": "proposed"}));
        assert_eq!(app.displayed_volume(original.track(track).unwrap()), -6.0);
        assert_eq!(render(&app.playback_session()), proposed_pcm);
        app.write_automation();

        assert!(std::sync::Arc::ptr_eq(&original, &app.engine.session_arc()));
        assert_eq!(app.engine.revision, rev);
        assert_eq!(app.engine.undo_history().len(), history);
    }

    app.run("automation.preview", json!({"action": "audition_stored"})).unwrap();
    app.run("automation.preview", json!({"action": "commit"})).unwrap();
    let lane = app.engine.session().track(track).unwrap().lane(&AutoParam::Volume).unwrap();
    assert_eq!(lane.value_at(640, 0.0), -6.0);
    assert_eq!(lane.value_at(1279, 0.0), -6.0);
    assert_eq!(lane.value_at(1280, 0.0), -18.0);
    assert_eq!(app.engine.undo_history().len(), history + 1);
    assert!(app.engine.undo());
    assert_eq!(render(&app.playback_session()), stored_pcm);
}

#[test]
fn automation_mute_touch_hold_renders_the_held_samples_and_preserves_other_events() {
    use soundcraft_time::Range;
    let (s, track, duration) = touch_mute_playback_fixture(&[(0, 0.0), (250, 1.0), (400, 0.0), (1300, 1.0), (1500, 0.0)]);
    let render = |s: &soundcraft_model::Session| soundcraft_mix::render_range(s, Range::new(0, duration as i64), 64);
    let original = render(&s);
    let mut app = SoundApp::new(soundcraft_engine::Engine::new(s), None, Services::default());
    let start = 640;
    app.run("transport.play", json!({"from": start})).unwrap();
    app.handle_transport(0.0);
    app.run("automation.mute_hold", json!({"track": track.0, "action": "begin"})).unwrap();
    assert!(render(&app.playback_session()).iter().flatten().all(|sample| *sample == 0.0));
    assert_eq!(render(app.engine.session()), original, "a pending hold changes monitoring without editing the document");

    app.handle_transport(0.01);
    let end = app.engine.transport.position;
    assert!(end > start && end < 1300);
    app.run("automation.mute_hold", json!({"track": track.0, "action": "end"})).unwrap();
    assert!(!app.engine.session().track(track).unwrap().mixer.mute);
    let after = render(app.engine.session());
    for (before, after) in original.iter().zip(after) {
        for (at, (before, after)) in before.iter().zip(after).enumerate() {
            assert_eq!(after, if (start..end).contains(&(at as i64)) { 0.0 } else { *before }, "frame {at}");
        }
    }
    assert!(app.engine.undo());
    assert_eq!(render(app.engine.session()), original);
}

#[test]
fn automation_mute_overwrite_holds_the_start_state_across_old_transitions() {
    use soundcraft_model::AutoParam;
    use soundcraft_time::Range;
    for (start, held) in [(150, false), (550, true)] {
        let (s, track, duration) = touch_mute_playback_fixture(&[(0, 0.0), (300, 1.0), (750, 0.0), (1500, 1.0), (1750, 0.0)]);
        let render = |s: &soundcraft_model::Session| soundcraft_mix::render_range(s, Range::new(0, duration as i64), 64);
        let original = render(&s);
        let original_lane = s.track(track).unwrap().lane(&AutoParam::Mute).unwrap().clone();
        let mut app = SoundApp::new(soundcraft_engine::Engine::new(s), None, Services::default());
        app.run("transport.play", json!({"from": start})).unwrap();
        app.handle_transport(0.0);
        app.run("automation.mute_hold", json!({"track": track.0, "action": "begin", "mode": "overwrite"})).unwrap();
        let preview = render(&app.playback_session());
        assert!(preview.iter().all(|channel| channel[256..1000].iter().all(|sample| (*sample == 0.0) == held)));
        app.handle_transport(0.01);
        let end = app.engine.transport.position;
        app.run("automation.mute_hold", json!({"track": track.0, "action": "end"})).unwrap();

        let rendered = render(app.engine.session());
        let result = app.engine.session().track(track).unwrap().lane(&AutoParam::Mute).unwrap();
        assert!(result.points.contains(original_lane.points.last().unwrap()));
        let mut changed = false;
        for (at, (prior, current)) in original[0].iter().zip(&rendered[0]).enumerate() {
            if (start..end).contains(&(at as i64)) {
                assert_eq!(*current == 0.0, held, "frame {at}");
                changed |= prior != current;
            } else {
                assert_eq!(prior, current, "frame {at} should retain the old state");
            }
        }
        assert!(changed, "a scheduled transition was overwritten");
    }
}

#[test]
fn automation_write_to_end_extends_only_the_terminal_lane_once_and_preserves_later_points() {
    use soundcraft_model::{AutoParam, AutomationMode, ChannelFormat, Session, TrackKind};
    use soundcraft_time::Range;
    let endpoint = 10_000;
    let mut s = Session::default();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Latch"));
    s.edit.selection = Range::new(0, endpoint);
    let t = s.track_mut(track).unwrap();
    t.mixer.automation_mode = AutomationMode::Latch;
    t.mixer.volume_db = -6.0;
    t.lane_mut(&AutoParam::Pan(0)).set_point(6000, 0.25);
    let pan = t.lane(&AutoParam::Pan(0)).unwrap().clone();
    let volume = t.lane_mut(&AutoParam::Volume);
    for (at, value) in [(0, -20.0), (8000, -12.0), (12_000, -18.0), (20_000, -24.0)] {
        volume.set_point(at, value);
    }
    let old_volume = volume.clone();
    let play_and_stop = |app: &mut SoundApp, from| {
        app.run("transport.play", json!({"from": from})).unwrap();
        app.handle_transport(0.03);
        app.pointer_down = true;
        app.gesture = Some(super::Gesture::Fader { track, start_db: -6.0 });
        app.write_automation();
        app.pointer_down = false;
        app.gesture = None;
        app.handle_transport(0.07);
        app.write_automation();
        app.run("transport.stop", json!({})).unwrap();
        app.handle_transport(0.0);
        app.engine.transport.position
    };

    let mut baseline = SoundApp::new(soundcraft_engine::Engine::new(s.clone()), None, Services::default());
    let stop = play_and_stop(&mut baseline, 1000);
    assert!(stop < 8000);
    let unextended = baseline.engine.session().track(track).unwrap().lane(&AutoParam::Volume).unwrap();

    let mut app = SoundApp::new(soundcraft_engine::Engine::new(s), None, Services::default());
    assert_eq!(app.run("automation.write_to_end_on_stop", json!({"value": true})).unwrap()["end"], endpoint);
    assert_eq!(play_and_stop(&mut app, 1000), stop);
    let status = app.run("automation.write_to_end_on_stop", json!({})).unwrap();
    assert!(status["end"].is_null());
    let t = app.engine.session().track(track).unwrap();
    let lane = t.lane(&AutoParam::Volume).unwrap();
    assert_eq!(lane.value_at(stop, 0.0), -6.0);
    assert_eq!(lane.value_at(8000, 0.0), -6.0);
    assert_eq!(lane.value_at(endpoint, 0.0), -6.0);
    assert_eq!(lane.value_at(endpoint + 1, 0.0), unextended.value_at(endpoint + 1, 0.0));
    assert!((lane.value_at(11_000, 0.0) - unextended.value_at(11_000, 0.0)).abs() < 1e-5);
    assert_eq!(&lane.points[lane.points.partition_point(|point| point.at < 12_000)..], &old_volume.points[2..]);
    assert_eq!(t.lane(&AutoParam::Pan(0)), Some(&pan));
    assert_eq!(app.engine.undo_history().len(), 1);
    let extended = lane.clone();

    app.run("mix.volume", json!({"track": track.0, "db": -3.0})).unwrap();
    let second_stop = play_and_stop(&mut app, 2000);
    assert!(second_stop < endpoint);
    let lane = app.engine.session().track(track).unwrap().lane(&AutoParam::Volume).unwrap();
    assert_eq!(lane.value_at(second_stop, 0.0), -3.0);
    assert_eq!(lane.value_at(endpoint, 0.0), extended.value_at(endpoint, 0.0));
}

#[test]
fn automation_write_back_to_punch_holds_the_current_value_from_first_write_to_invocation() {
    use soundcraft_model::{AutoParam, AutomationMode, ChannelFormat, Session, TrackKind};
    let mut s = Session::default();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Latch"));
    let tr = s.track_mut(track).unwrap();
    tr.mixer.automation_mode = AutomationMode::Latch;
    tr.lane_mut(&AutoParam::Pan(0)).set_point(6_000, 0.25);
    let pan = tr.lane(&AutoParam::Pan(0)).unwrap().clone();
    let volume = tr.lane_mut(&AutoParam::Volume);
    for (at, value) in [(500, -22.0), (1500, -20.0), (12_000, -18.0), (20_000, -24.0)] {
        volume.set_point(at, value);
    }
    let mut app = SoundApp::new(soundcraft_engine::Engine::new(s), None, Services::default());
    let lane = |app: &SoundApp| app.engine.session().track(track).unwrap().lane(&AutoParam::Volume).unwrap().clone();
    let move_fader = |app: &mut SoundApp, db| {
        app.engine.execute_merged("mix.volume", &json!({"track": track.0, "db": db}), "fader").unwrap();
    };
    let command = "automation.write_back_to_punch";
    app.run("transport.play", json!({"from": 1000})).unwrap();
    app.handle_transport(0.05);
    app.write_automation();
    assert!(app.run(command, json!({})).is_err());
    assert!(!app.engine.can_undo());

    app.pointer_down = true;
    app.gesture = Some(super::Gesture::Fader { track, start_db: 0.0 });
    move_fader(&mut app, -11.0);
    app.handle_transport(0.03);
    app.write_automation();
    let punch = app.engine.transport.position;
    app.pointer_down = false;
    app.gesture = None;
    move_fader(&mut app, -8.0);
    app.handle_transport(0.04);
    app.write_automation();
    let later = app.engine.transport.position;
    // Invoke between write ticks. The command should read the current fader, not the last sample.
    move_fader(&mut app, -3.0);
    app.handle_transport(0.01);
    let invoked = app.engine.transport.position;
    assert!(invoked > later && later > punch);
    let before = lane(&app);
    assert_eq!(app.run(command, json!({})).unwrap()["lanes"], 1);
    let after = lane(&app);
    for at in [punch, punch + 1, later, invoked] {
        assert_eq!(after.value_at(at, 0.0), -3.0);
    }
    assert_eq!(after.value_at(punch - 1, 0.0), before.value_at(punch - 1, 0.0));
    assert_eq!(&after.points[..2], &before.points[..2]);
    assert_eq!(after.value_at(invoked + 1, 0.0), before.value_at(invoked + 1, 0.0));
    assert!(after.points.contains(before.points.last().unwrap()));
    assert_eq!(app.engine.session().track(track).unwrap().lane(&AutoParam::Pan(0)), Some(&pan));

    move_fader(&mut app, -9.0);
    app.handle_transport(0.04);
    app.write_automation();
    assert_eq!(lane(&app).value_at(invoked, 0.0), -3.0);
    assert_eq!(app.engine.undo_history().len(), 1);
}

#[test]
fn trim_fader_records_a_separate_relative_curve_over_playing_volume() {
    use soundcraft_model::{AutoParam, volume_trim_lane};
    use soundcraft_time::Range;

    let (mut session, track, duration) = touch_mute_playback_fixture(&[]);
    let base = session.track_mut(track).unwrap().lane_mut(&AutoParam::Volume);
    base.set_point(0, -18.0);
    base.set_point(duration as i64, -6.0);
    let base = base.clone();

    let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, Services::default());
    app.run("mix.automation_mode", json!({"track": track, "mode": "trim"})).unwrap();
    app.ui.automation_match_ms = 1;
    app.ui.thin_automation_after_pass = false;
    let render = |session: &soundcraft_model::Session| soundcraft_mix::render_range(session, Range::new(0, duration as i64), 64);
    let original = render(app.engine.session());
    let history = app.engine.undo_history().len();

    app.run("edit.select", json!({"track": track, "start": 240, "end": 240})).unwrap();
    app.run("transport.play", json!({})).unwrap();
    app.handle_transport(0.0);
    assert_eq!(app.displayed_volume(app.engine.session().track(track).unwrap()), 0.0);
    app.pointer_down = true;
    app.move_track_fader(track, 6.0, true);
    let first = app.position();
    let monitored = render(&app.playback_session());
    assert!(monitored[0][500] > original[0][500] * 1.9);

    app.handle_transport(0.01);
    app.move_track_fader(track, -6.0, true);
    let second = app.position();
    app.handle_transport(0.01);
    app.pointer_down = false;
    app.write_automation();
    app.run("transport.stop", json!({})).unwrap();
    app.handle_transport(0.0);

    let session = app.engine.session();
    let recorded = session.track(track).unwrap();
    assert_eq!(recorded.lane(&AutoParam::Volume), Some(&base));
    let trim = volume_trim_lane(recorded).unwrap();
    assert!(trim.value_at(first, 0.0) > 0.0);
    assert!(trim.value_at(second, 0.0) < 0.0);
    let output = render(session);
    for (at, expected) in [(first, 6.0), ((first + second) / 2, 0.0), (second, -6.0)] {
        let ratio = output[0][at as usize] / original[0][at as usize];
        assert!((ratio - 10.0f32.powf(expected / 20.0)).abs() < 0.01, "sample {at}: {ratio}");
    }
    assert!((output[0][first as usize - 1] - original[0][first as usize - 1]).abs() < 1e-6);
    assert!((output[0][duration - 1] - original[0][duration - 1]).abs() < 1e-6);
    assert_eq!(app.engine.undo_history().len(), history + 1);

    // The normal volume lane remains editable while the independent trim curve still plays.
    let trim = trim.clone();
    app.run("automation.set_point", json!({"track": track, "param": "volume", "at": first, "value": -24.0})).unwrap();
    let edited = app.engine.session();
    assert_eq!(volume_trim_lane(edited.track(track).unwrap()), Some(&trim));
    assert!(render(edited)[0][first as usize] < output[0][first as usize]);
    assert!(app.engine.undo());
    assert!(app.engine.undo());
    assert_eq!(render(app.engine.session()), original);
}

#[test]
fn trim_coalesces_only_at_the_selected_trigger_with_equivalent_playback() {
    use soundcraft_model::{AutoParam, ChannelFormat, TrackKind, volume_trim_lane, volume_trim_param};
    use soundcraft_time::Range;

    for policy in ["after_pass", "exit_trim", "manual"] {
        let (mut session, track, frames) = touch_mute_playback_fixture(&[]);
        let base = session.track_mut(track).unwrap().lane_mut(&AutoParam::Volume);
        base.set_point(0, -4.0);
        base.set_point(frames as i64, 12.0);
        let original_base = base.clone();

        let untouched = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Untouched"));
        session.track_mut(untouched).unwrap().lane_mut(&volume_trim_param()).set_point(0, -2.0);
        let untouched_trim = volume_trim_lane(session.track(untouched).unwrap()).unwrap().clone();

        let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, Services::default());
        app.run("ui.set", json!({"trim_coalesce": policy, "automation_match_ms": 1})).unwrap();
        app.run("mix.automation_mode", json!({"track": track, "mode": "trim"})).unwrap();
        app.run("edit.select", json!({"track": track, "start": 240, "end": 240})).unwrap();
        let render = |session: &soundcraft_model::Session| soundcraft_mix::render_range(session, Range::new(0, frames as i64), 64);
        let history = app.engine.undo_history().len();

        app.run("transport.play", json!({})).unwrap();
        app.handle_transport(0.0);
        app.pointer_down = true;
        app.move_track_fader(track, 4.0, true);
        app.handle_transport(0.01);
        app.move_track_fader(track, 9.0, true);
        app.handle_transport(0.01);
        app.pointer_down = false;
        app.write_automation();

        let before = app.engine.session().track(track).unwrap();
        let trim = volume_trim_lane(before).unwrap().clone();
        assert_eq!(before.lane(&AutoParam::Volume), Some(&original_base));
        let mix_before = render(app.engine.session());
        assert!((0..frames as i64).any(|at| original_base.value_at(at, 0.0) + trim.value_at(at, 0.0) > 12.0), "the two curves cross the fader limit");

        app.run("transport.stop", json!({})).unwrap();
        app.handle_transport(0.0);
        assert_eq!(volume_trim_lane(app.engine.session().track(track).unwrap()).is_none(), policy == "after_pass");
        assert_eq!(app.engine.undo_history().len(), history + 1, "recording and after-pass coalescing are one edit");

        app.run("mix.automation_mode", json!({"track": track, "mode": "read"})).unwrap();
        assert_eq!(volume_trim_lane(app.engine.session().track(track).unwrap()).is_none(), policy != "manual");
        if policy == "manual" {
            app.run("track.coalesce_trim", json!({"track": track})).unwrap();
        }

        let session = app.engine.session();
        let merged = session.track(track).unwrap();
        assert!(volume_trim_lane(merged).is_none());
        assert_ne!(merged.lane(&AutoParam::Volume), Some(&original_base));
        assert_eq!(volume_trim_lane(session.track(untouched).unwrap()), Some(&untouched_trim));
        let mix_after = render(session);
        for (before, after) in mix_before.iter().flatten().zip(mix_after.iter().flatten()) {
            assert!((before - after).abs() < 1e-5, "{policy}: {before} before, {after} after");
        }
    }
}

#[test]
fn send_trim_preference_gates_only_the_send_ride() {
    use soundcraft_model::{AutoParam, ChannelFormat, Route, SendSlot, send_trim_lane, volume_trim_lane};
    use soundcraft_time::Range;

    let (mut session, track, frames) = touch_mute_playback_fixture(&[]);
    let bus = session.add_bus("Pre-fader return", ChannelFormat::Mono);
    let target = session.track_mut(track).unwrap();
    let mut send = SendSlot::new(Route::Bus(bus));
    send.pre_fader = true;
    target.mixer.sends[0] = Some(send);
    let base = target.lane_mut(&AutoParam::SendLevel(0));
    base.set_point(0, -18.0);
    base.set_point(frames as i64, -9.0);
    let base = base.clone();
    let render = |session: &soundcraft_model::Session| soundcraft_mix::render_bus(session, bus, Range::new(0, frames as i64), 1);
    let original_send = render(&session);
    let mut main_curves = Vec::new();

    for include in [false, true] {
        let mut app = SoundApp::new(soundcraft_engine::Engine::new(session.clone()), None, Services::default());
        app.run("ui.set", json!({"include_sends_in_trim": include, "trim_coalesce": "manual", "automation_match_ms": 1})).unwrap();
        app.run("mix.automation_mode", json!({"track": track, "mode": "trim"})).unwrap();
        app.run("edit.select", json!({"track": track, "start": 240, "end": 240})).unwrap();
        app.run("transport.play", json!({})).unwrap();
        app.handle_transport(0.0);

        app.pointer_down = true;
        app.move_track_fader(track, 3.0, true);
        app.handle_transport(0.005);
        app.pointer_down = false;
        app.write_automation();

        app.handle_transport(0.005);
        app.pointer_down = true;
        app.move_send_fader(track, 0, -6.0, true);
        let cut_at = app.position() as usize;
        app.handle_transport(0.005);
        app.move_send_fader(track, 0, 6.0, true);
        let boost_at = app.position() as usize;
        app.handle_transport(0.005);
        app.pointer_down = false;
        app.write_automation();
        app.run("transport.stop", json!({})).unwrap();
        app.handle_transport(0.0);

        let recorded = app.engine.session().track(track).unwrap();
        main_curves.push(volume_trim_lane(recorded).unwrap().clone());
        assert_eq!(recorded.lane(&AutoParam::SendLevel(0)), Some(&base));
        assert_eq!(send_trim_lane(recorded, 0).is_some(), include);
        let output = render(app.engine.session());
        if include {
            // Send gain is read at the beginning of each mixer block. Place a block at
            // each written point rather than sampling a point within an earlier block.
            let audible_at = |session: &soundcraft_model::Session, at: usize| {
                let at = at as i64;
                soundcraft_mix::render_bus(session, bus, Range::new(at, at + 1), 16)[0][0]
            };
            for (at, db) in [(cut_at, -6.0), (boost_at, 6.0)] {
                let dry = audible_at(&session, at);
                let ridden = audible_at(app.engine.session(), at);
                let ratio = ridden / dry;
                assert!(dry > 0.0 && (ratio - soundcraft_dsp::db_to_gain(db)).abs() < 1e-5, "sample {at}: {dry} dry, {ridden} ridden");
            }
            app.run("track.coalesce_trim", json!({"track": track})).unwrap();
            let merged = app.engine.session();
            assert!(send_trim_lane(merged.track(track).unwrap(), 0).is_none());
            for (before, after) in output.iter().flatten().zip(render(merged).iter().flatten()) {
                assert!((before - after).abs() < 1e-6);
            }
        } else {
            assert_eq!(output, original_send);
        }
    }
    assert_eq!(main_curves[0], main_curves[1]);
}

#[test]
fn releasing_one_latch_matches_its_saved_curves_while_the_other_keeps_writing() {
    use soundcraft_model::{AutoParam, AutomationMode, ChannelFormat, Route, SendSlot};
    let mut engine = soundcraft_engine::demo::demo_engine();
    let first = engine.session().track_by_name("Kick").unwrap().id;
    let second = engine.session().track_by_name("Snare").unwrap().id;
    let session = engine.session_mut();
    let bus = session.add_bus("Latch test", ChannelFormat::Stereo);
    let track = session.track_mut(first).unwrap();
    track.mixer.sends[0] = Some(SendSlot::new(Route::Bus(bus)));
    for param in [AutoParam::Volume, AutoParam::SendLevel(0)] {
        let lane = track.lane_mut(&param);
        lane.set_point(0, -24.0);
        lane.set_point(48_000, -12.0);
        lane.set_point(96_000, -18.0);
    }
    let original_volume = track.lane(&AutoParam::Volume).unwrap().clone();
    let original_send = track.lane(&AutoParam::SendLevel(0)).unwrap().clone();
    let mut app = SoundApp::new(engine, None, crate::Services::default());
    app.run("ui.set", json!({"automation_match_ms": 20, "thin_automation_after_pass": false})).unwrap();
    app.run("mix.automation_mode", json!({"tracks": [first, second], "mode": "latch"})).unwrap();
    app.run("edit.select", json!({"tracks": [first], "start": 0, "end": 0})).unwrap();
    app.run("transport.play", json!({})).unwrap();
    app.handle_transport(0.0);
    app.pointer_down = true;
    app.move_track_fader(first, -5.0, true);
    app.write_automation();

    app.handle_transport(0.03);
    app.move_send_fader(first, 0, -8.0, true);
    app.write_automation();
    app.handle_transport(0.03);
    app.move_track_fader(second, -3.0, true);
    app.write_automation();
    app.pointer_down = false;

    app.handle_transport(0.03);
    let release = app.run("automation.release_latched", json!({})).unwrap();
    assert_eq!(release["tracks"], json!([first]));
    assert_eq!(release["controls"], 2);
    let at = release["at"].as_i64().unwrap();
    let end = release["matched_at"].as_i64().unwrap();
    let track = app.engine.session().track(first).unwrap();
    let volume = track.lane(&AutoParam::Volume).unwrap().clone();
    let send = track.lane(&AutoParam::SendLevel(0)).unwrap().clone();
    for (lane, original, current) in [(&volume, &original_volume, -5.0), (&send, &original_send, -8.0)] {
        let target = original.value_at(end, 0.0);
        assert_eq!(lane.value_at(at, 0.0), current);
        assert!((lane.value_at((at + end) / 2, 0.0) - (current + target) / 2.0).abs() < 0.02);
        assert_eq!(lane.value_at(end, 0.0), target);
        assert_eq!(lane.value_at(48_000, 0.0), original.value_at(48_000, 0.0));
    }

    app.handle_transport(0.03);
    app.write_automation();
    assert!(app.is_playing());
    assert!(app.position() > end);
    let session = app.engine.session();
    let track = session.track(first).unwrap();
    assert_eq!(track.mixer.automation_mode, AutomationMode::Latch);
    assert_eq!(track.lane(&AutoParam::Volume), Some(&volume));
    assert_eq!(track.lane(&AutoParam::SendLevel(0)), Some(&send));
    assert!((app.displayed_volume(track) - original_volume.value_at(app.position(), 0.0)).abs() < 1e-5);
    let other = session.track(second).unwrap().lane(&AutoParam::Volume).unwrap();
    assert_eq!(other.points.last().unwrap().at, app.position());
    assert_eq!(other.value_at(app.position(), 0.0), -3.0);
}

#[test]
fn pan_lane_read_and_write_suspend_independently_of_volume() {
    use soundcraft_model::AutoParam;
    use soundcraft_time::Range;

    let (mut session, track, _) = touch_mute_playback_fixture(&[]);
    let target = session.track_mut(track).unwrap();
    target.lane_mut(&AutoParam::Volume).set_point(0, -6.0);
    target.lane_mut(&AutoParam::Pan(0)).set_point(0, -1.0);
    let original_volume = target.lane(&AutoParam::Volume).unwrap().clone();
    let original_pan = target.lane(&AutoParam::Pan(0)).unwrap().clone();
    let output = |session: &soundcraft_model::Session| soundcraft_mix::render_range(session, Range::new(0, 128), 64);
    let original = output(&session);
    assert!(original[0][0] > 0.0 && original[1][0].abs() < 1e-6);

    let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, Services::default());
    app.run("automation.lane_state", json!({"track": track, "param": "pan", "read": false, "write": false})).unwrap();
    app.run("transport.play", json!({})).unwrap();
    app.handle_transport(0.0);
    app.set_pan_merged(track, 0, 1.0, "pan-test");
    let suspended = output(app.engine.session());
    assert!(suspended[0][0].abs() < 1e-6);
    assert!((suspended[1][0] - original[0][0]).abs() < 1e-6, "volume automation still applies");
    assert_eq!(app.engine.session().track(track).unwrap().lane(&AutoParam::Pan(0)), Some(&original_pan));

    let state = app.run("automation.lane_state", json!({"track": track, "param": "pan", "read": true})).unwrap();
    assert!(state["tracks"][0]["read"] == true && state["tracks"][0]["write"] == false);
    assert_eq!(output(app.engine.session()), original);

    app.run("automation.lane_state", json!({"track": track, "param": "pan", "read": false, "write": true})).unwrap();
    app.handle_transport(0.02);
    app.set_pan_merged(track, 0, 0.0, "pan-test");
    let position = app.position();
    let session = app.engine.session();
    let target = session.track(track).unwrap();
    let level = target.lane(&AutoParam::Pan(0)).unwrap();
    assert!(level.points.iter().any(|point| point.at == position && point.value.abs() < f32::EPSILON));
    assert_eq!(target.lane(&AutoParam::Volume), Some(&original_volume));
    let center = output(session);
    assert!((center[0][0] - center[1][0]).abs() < 1e-6, "the static panner still plays with reading suspended");

    app.run("automation.lane_state", json!({"track": track, "param": "pan", "read": true})).unwrap();
    let restored = output(app.engine.session());
    assert!(restored[0][0] > restored[1][0], "the stored pan curve resumes on restoration");
    assert!(app.is_playing());
}

#[test]
fn a_vca_member_ride_holds_effective_pcm_while_the_other_member_follows_the_master() {
    use soundcraft_model::{AutoParam, ChannelFormat, Clip, Route, SourceAudio, SourceId, TrackKind};
    use soundcraft_time::Range;
    use std::sync::Arc;

    let frames = 12_000;
    let mut session = soundcraft_model::Session::default();
    let source = SourceId(70);
    session.pool.insert(
        source,
        Arc::new(SourceAudio::new(craft_audio::AudioBuffer { sample_rate: session.sample_rate.hz(), channels: vec![vec![0.25; frames]] })),
    );
    let vca = session.add_track(TrackKind::Vca, ChannelFormat::Mono, Some("Controller"));
    let held = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Ridden"));
    let untouched = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Untouched"));
    let held_bus = session.add_bus("Ridden meter", ChannelFormat::Mono);
    let untouched_bus = session.add_bus("Untouched meter", ChannelFormat::Mono);
    for (id, bus) in [(held, held_bus), (untouched, untouched_bus)] {
        let clip = Clip::audio(session.new_clip_id(), "Tone", source, 0, 0, frames as i64);
        let member = session.track_mut(id).unwrap();
        member.playlist_mut().unwrap().clips.push(clip);
        member.mixer.vca = Some(vca.0);
        member.mixer.output = Route::Bus(bus);
    }
    let master = session.track_mut(vca).unwrap().lane_mut(&AutoParam::Volume);
    for (at, db) in [(0, -6.0), (4_700, -4.0), (8_000, 0.0)] {
        master.set_point(at, db);
    }
    let original = master.clone();

    let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, Services::default());
    app.run("automation.vca_compensate", json!({"track": held, "value": true})).unwrap();
    app.run("mix.automation_mode", json!({"track": held, "mode": "latch"})).unwrap();
    app.run("edit.select", json!({"tracks": [held], "start": 0, "end": 0})).unwrap();
    app.run("transport.play", json!({})).unwrap();
    app.handle_transport(0.0);
    app.pointer_down = true;
    app.move_track_fader(held, -9.0, true);
    app.write_automation();

    let audible = |session: &soundcraft_model::Session, bus| soundcraft_mix::render_bus(session, bus, Range::new(0, 9_000), 127);
    let monitor = audible(&app.playback_session(), held_bus);
    assert!(monitor[0][0] > 0.0);
    assert!((monitor[0][8_000] - monitor[0][0]).abs() < 1e-6);

    app.pointer_down = false;
    for _ in 0..8 {
        app.handle_transport(0.025);
        app.write_automation();
    }
    app.run("transport.stop", json!({})).unwrap();
    app.handle_transport(0.0);

    let session = app.engine.session();
    let member = session.track(held).unwrap();
    let fitted = member.lane(&AutoParam::Volume).unwrap();
    assert_eq!(member.mixer.volume_db, 0.0, "the effective target belongs to the recorded curve");
    assert!(fitted.value_at(0, 0.0) > fitted.value_at(8_000, 0.0));
    assert!(fitted.points.iter().any(|point| point.at == 4_700), "the member follows the controller's bend between writer ticks");
    assert!(session.track(untouched).unwrap().lane(&AutoParam::Volume).is_none());
    assert_eq!(session.track(vca).unwrap().lane(&AutoParam::Volume), Some(&original));
    let held = audible(session, held_bus);
    let untouched = audible(session, untouched_bus);
    assert!(held[0][0] > 0.0 && untouched[0][0] > 0.0);
    assert!(held[0].iter().all(|&sample| (sample - held[0][0]).abs() < 1e-5));
    assert!(untouched[0][8_000] > untouched[0][0] * 1.9);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn auditioning_either_selection_margin_plays_only_its_configured_pcm_and_preserves_ranges() {
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{AutomationMode, ChannelFormat, Clip, FileFormat, Session, TrackKind};
    use soundcraft_time::Range;
    let _palette = crate::theme::lock_test_palette();
    let mut session = Session::default();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Audition fixture"));
    session.track_mut(track).unwrap().mixer.automation_mode = AutomationMode::Write;
    let samples: Vec<f32> = (0..2048)
        .map(|at| match at {
            367..700 => 0.2,
            700..1024 => -0.7,
            1024..1233 => 0.4,
            _ => -0.85,
        })
        .collect();
    let source = soundcraft_engine::io::add_source(
        &mut session,
        "Original segmented preview",
        craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![samples.clone(), samples] },
        None,
        FileFormat::Wav,
    );
    let clip = Clip::audio(session.new_clip_id(), "Segmented preview", source, 0, 0, 2048);
    soundcraft_engine::edit::place_clip(&mut session, track, clip);
    let selection = Range::new(700, 1024);
    let timeline = Range::new(350, 1350);
    session.edit.selection = selection;
    session.edit.timeline_selection = timeline;
    session.edit.link_timeline_edit = false;
    session.edit.insertion_follows_playback = true;
    session.edit.loop_playback = true;
    let mut engine = soundcraft_engine::Engine::new(session);
    engine.execute("options.pre_roll", &json!({"length": 333})).unwrap();
    engine.execute("options.post_roll", &json!({"length": 209})).unwrap();
    let (player, mut callback) = soundcraft_playback::Player::callback_fixture(engine.session_arc());
    let app = SoundApp::new(engine, Some(player), Services::default());
    let mut h = Harness::builder()
        .with_size(egui::vec2(1200.0, 900.0))
        .with_context_setup(|ctx| {
            crate::framework::install_headless(ctx);
            crate::fonts::install(ctx, false);
        })
        .build_ui_state(|ui, app: &mut SoundApp| crate::menus::menu_bar(app, ui), app);
    h.run_steps(3);
    for ((label, start, end, amplitude), command) in [("Audition Selection Lead-In", 367, 700, 0.2), ("Audition Selection Tail", 1024, 1233, 0.4)]
        .into_iter()
        .zip(["transport.audition_lead_in", "transport.audition_tail"])
    {
        h.get_by_label("Edit").click();
        h.run_steps(2);
        h.get_by_label("Selection").click();
        h.run_steps(2);
        h.get_by_role_and_label_contains(egui::Role::Button, label);
        let path = format!("Edit > Selection > {label}");
        assert_eq!(crate::menus::command_for_path(&path, &[]).as_deref(), Some(command));
        let app = h.state_mut();
        crate::menus::invoke_menu(app, command, &path);
        app.handle_transport(0.0);
        assert!(app.is_playing());
        assert_eq!(app.engine.transport.position, start);
        assert!(!app.live_automation_writes_allowed());
        let mut audio = [0.0; 1024];
        callback(&mut audio);
        app.handle_transport(0.0);
        assert!(!app.is_playing());
        assert_eq!(app.engine.transport.position, end);
        let wanted = usize::try_from(end - start).unwrap() * 2;
        assert!(audio[..wanted].iter().all(|sample| (*sample - amplitude).abs() < 1e-6));
        assert!(audio[wanted..].iter().all(|&sample| sample == 0.0));
        let session = app.engine.session();
        assert_eq!(session.edit.selection, selection);
        assert_eq!(session.edit.timeline_selection, timeline);
        assert!(session.track(track).unwrap().automation.is_empty());
        assert!(!app.engine.can_undo());
        egui::Popup::close_all(&h.ctx);
        h.run_steps(2);
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn auditioning_inside_either_selection_edge_skips_the_interior_and_keeps_the_edit_range() {
    use egui_kittest::{Harness, kittest::Queryable};
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};
    use soundcraft_time::Range;
    let _palette = crate::theme::lock_test_palette();
    let mut session = Session::default();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Selection edges"));
    let samples: Vec<f32> = (0..2500)
        .map(|at| match at {
            400..650 => 0.2,
            650..1700 => -0.75,
            1700..2000 => 0.4,
            _ => -0.85,
        })
        .collect();
    let source = soundcraft_engine::io::add_source(
        &mut session,
        "Original edit boundaries",
        craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![samples.clone(), samples] },
        None,
        FileFormat::Wav,
    );
    let clip = Clip::audio(session.new_clip_id(), "Edit boundaries", source, 0, 0, 2500);
    soundcraft_engine::edit::place_clip(&mut session, track, clip);
    let selection = Range::new(400, 2000);
    let timeline = Range::new(200, 2200);
    session.edit.selection = selection;
    session.edit.timeline_selection = timeline;
    session.edit.link_timeline_edit = false;
    session.edit.insertion_follows_playback = true;
    let mut engine = soundcraft_engine::Engine::new(session);
    engine.execute("options.pre_roll", &json!({"length": 300})).unwrap();
    engine.execute("options.post_roll", &json!({"length": 250})).unwrap();

    let (player, mut callback) = soundcraft_playback::Player::callback_fixture(engine.session_arc());
    let app = SoundApp::new(engine, Some(player), Services::default());
    let mut h = Harness::builder()
        .with_size(egui::vec2(1200.0, 900.0))
        .with_context_setup(|ctx| {
            crate::framework::install_headless(ctx);
            crate::fonts::install(ctx, false);
        })
        .build_ui_state(|ui, app: &mut SoundApp| crate::menus::menu_bar(app, ui), app);
    h.run_steps(3);
    for ((label, start, end, amplitude), command) in [("Audition Selection End", 1700, 2000, 0.4), ("Audition Selection Start", 400, 650, 0.2)]
        .into_iter()
        .zip(["transport.audition_selection_end", "transport.audition_selection_start"])
    {
        h.get_by_label("Edit").click();
        h.run_steps(2);
        h.get_by_label("Selection").click();
        h.run_steps(2);
        h.get_by_role_and_label_contains(egui::Role::Button, label);
        let path = format!("Edit > Selection > {label}");
        assert_eq!(crate::menus::command_for_path(&path, &[]).as_deref(), Some(command));
        let app = h.state_mut();
        crate::menus::invoke_menu(app, command, &path);
        app.handle_transport(0.0);
        assert_eq!(app.engine.transport.position, start);
        assert!(app.is_playing());
        let mut audio = [0.0; 1024];
        callback(&mut audio);
        app.handle_transport(0.0);
        let count = usize::try_from(end - start).unwrap() * 2;
        assert!(audio[..count].iter().all(|sample| (*sample - amplitude).abs() < 1e-6));
        assert!(audio[count..].iter().all(|&sample| sample == 0.0));
        assert_eq!(app.engine.transport.position, end);
        assert!(!app.is_playing());
        assert_eq!(app.engine.session().edit.selection, selection);
        assert_eq!(app.engine.session().edit.timeline_selection, timeline);
        assert!(!app.engine.can_undo());
        egui::Popup::close_all(&h.ctx);
        h.run_steps(2);
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn transport_start_fade_ramps_the_monitor_and_leaves_the_offline_bounce_unchanged() {
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};
    let mut session = Session::default();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Original monitor test"));
    let source = soundcraft_engine::io::add_source(
        &mut session,
        "Monitor signal",
        craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.5; 4096], vec![-0.25; 4096]] },
        None,
        FileFormat::Wav,
    );
    let clip = Clip::audio(session.new_clip_id(), "Monitor signal", source, 0, 0, 4096);
    soundcraft_engine::edit::place_clip(&mut session, track, clip.clone());
    let mut engine = soundcraft_engine::Engine::new(session);
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-monitor-ramp").unwrap();
    let bounce = |engine: &mut soundcraft_engine::Engine, name: &str| {
        let path = dir.join(name);
        engine.execute("file.bounce_mix", &json!({"path": path, "start": 512, "end": 1792, "bit_depth": "32f"})).unwrap();
        craft_audio::decode(&std::fs::read(path).unwrap(), Some("wav")).unwrap().1.channels
    };
    let before = bounce(&mut engine, "Before.wav");
    let sources = engine.session().sources.clone();
    let (player, mut callback) = soundcraft_playback::Player::callback_fixture(engine.session_arc());
    let mut app = SoundApp::new(engine, Some(player), Services::default());
    for (milliseconds, frames) in [(10, 480_usize), (20, 960), (0, 0)] {
        app.run("transport.monitor_start_fade", json!({"milliseconds": milliseconds})).unwrap();
        app.run("transport.play", json!({"from": 512})).unwrap();
        app.handle_transport(0.0);
        let mut audio = [0.0; 2400];
        callback(&mut audio[..274]);
        callback(&mut audio[274..]);
        for (frame, channels) in audio.chunks_exact(2).enumerate() {
            let gain = if frame < frames { frame as f32 / frames as f32 } else { 1.0 };
            assert!((channels[0] - 0.5 * gain).abs() < 1e-6, "{milliseconds} ms left frame {frame}");
            assert!((channels[1] + 0.25 * gain).abs() < 1e-6, "{milliseconds} ms right frame {frame}");
        }
        app.run("transport.stop", json!({})).unwrap();
        app.handle_transport(0.0);
        if milliseconds == 20 {
            assert_eq!(bounce(&mut app.engine, "Faded monitoring.wav"), before);
        }
    }
    assert!(before[0].iter().all(|&sample| sample == 0.5));
    assert!(before[1].iter().all(|&sample| sample == -0.25));
    assert_eq!(app.engine.session().sources, sources);
    assert_eq!(app.engine.session().track(track).unwrap().clips(), &[clip]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn afl_follows_the_soloed_fader_while_main_mix_and_sip_keep_their_own_routing() {
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};
    use soundcraft_time::Range;
    let mut session = Session::default();
    let [voice, backing] = ["Voice", "Backing"].map(|name| session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some(name)));
    for (track, levels) in [(voice, [0.4, 0.1]), (backing, [0.2, -0.2])] {
        let source = soundcraft_engine::io::add_source(
            &mut session,
            "Original solo comparison",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: levels.map(|sample| vec![sample; 8192]).into() },
            None,
            FileFormat::Wav,
        );
        let clip = Clip::audio(session.new_clip_id(), "Solo comparison", source, 0, 0, 8192);
        soundcraft_engine::edit::place_clip(&mut session, track, clip);
    }
    let mut engine = soundcraft_engine::Engine::new(session);
    engine.execute("edit.select", &json!({"tracks": [voice]})).unwrap();
    let (player, mut callback) = soundcraft_playback::Player::callback_fixture(engine.session_arc());
    let mut app = SoundApp::new(engine, Some(player), Services::default());
    let mut monitor = |app: &SoundApp| {
        app.refresh_playback_monitor();
        let mut pcm = [0.0; 512];
        callback(&mut pcm);
        [pcm[64], pcm[65]]
    };
    let main = |app: &SoundApp| {
        let audio = soundcraft_mix::render_range(app.engine.session(), Range::new(64, 128), 64);
        [audio[0][0], audio[1][0]]
    };
    let assert_pcm = |actual: [f32; 2], expected: [f32; 2]| {
        for (actual, expected) in actual.into_iter().zip(expected) {
            assert!((actual - expected).abs() < 1e-6, "{actual} != {expected}");
        }
    };

    crate::menus::invoke_menu(&mut app, "options.solo_mode", "Options > Solo Mode > AFL (After Fader Listen)");
    app.run("mix.solo", json!({"track": voice, "value": true})).unwrap();
    app.run("transport.play", json!({})).unwrap();
    app.handle_transport(0.0);
    assert_pcm(monitor(&app), [0.4, 0.1]);
    assert_pcm(main(&app), [0.6, -0.1]);
    assert!(!soundcraft_mix::solo_mutes(app.engine.session(), app.engine.session().track(backing).unwrap()));

    app.run("mix.volume", json!({"track": voice, "db": -6.0206})).unwrap();
    assert_pcm(monitor(&app), [0.2, 0.05]);
    assert_pcm(main(&app), [0.4, -0.15]);
    crate::menus::invoke_menu(&mut app, "options.solo_mode", "Options > Solo Mode > SIP (Solo In Place)");
    assert_pcm(monitor(&app), [0.2, 0.05]);
    assert_pcm(main(&app), [0.2, 0.05]);
    assert!(soundcraft_mix::solo_mutes(app.engine.session(), app.engine.session().track(backing).unwrap()));
    app.run("mix.solo", json!({"track": voice, "value": false})).unwrap();
    assert_pcm(monitor(&app), [0.4, -0.15]);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn pfl_monitors_the_processed_pre_fader_signal_while_main_and_afl_follow_the_fader() {
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};
    use soundcraft_time::Range;
    let mut session = Session::default();
    let [voice, backing] = ["Voice", "Backing"].map(|name| session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some(name)));
    for (track, levels) in [(voice, [0.6, -0.2]), (backing, [0.1, 0.2])] {
        let source = soundcraft_engine::io::add_source(
            &mut session,
            "Original isolated listen signal",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: levels.map(|sample| vec![sample; 8192]).into() },
            None,
            FileFormat::Wav,
        );
        let clip = Clip::audio(session.new_clip_id(), "Listen signal", source, 0, 0, 8192);
        soundcraft_engine::edit::place_clip(&mut session, track, clip);
    }
    session.track_mut(voice).unwrap().mixer.trim_db = -6.0206;
    let mut engine = soundcraft_engine::Engine::new(session);
    engine.execute("edit.select", &json!({"tracks": [voice]})).unwrap();
    let (player, mut callback) = soundcraft_playback::Player::callback_fixture(engine.session_arc());
    let mut app = SoundApp::new(engine, Some(player), Services::default());
    let mut monitor = |app: &SoundApp| {
        app.refresh_playback_monitor();
        let mut pcm = [0.0; 512];
        callback(&mut pcm);
        [pcm[64], pcm[65]]
    };
    let main = |app: &SoundApp| {
        let audio = soundcraft_mix::render_range(app.engine.session(), Range::new(64, 128), 64);
        [audio[0][0], audio[1][0]]
    };
    let assert_pcm = |actual: [f32; 2], expected: [f32; 2]| {
        for (actual, expected) in actual.into_iter().zip(expected) {
            assert!((actual - expected).abs() < 1e-6, "{actual} != {expected}");
        }
    };

    crate::menus::invoke_menu(&mut app, "options.solo_mode", "Options > Solo Mode > PFL (Pre Fader Listen)");
    app.run("mix.solo", json!({"track": voice, "value": true})).unwrap();
    app.run("transport.play", json!({})).unwrap();
    app.handle_transport(0.0);
    assert_pcm(monitor(&app), [0.3, -0.1]);
    assert_pcm(main(&app), [0.4, 0.1]);
    app.run("mix.volume", json!({"track": voice, "db": -12.0412})).unwrap();
    assert_pcm(monitor(&app), [0.3, -0.1]);
    assert_pcm(main(&app), [0.175, 0.175]);

    crate::menus::invoke_menu(&mut app, "options.solo_mode", "Options > Solo Mode > AFL (After Fader Listen)");
    assert_pcm(monitor(&app), [0.075, -0.025]);
    assert_pcm(main(&app), [0.175, 0.175]);
    app.run("mix.solo", json!({"track": voice, "value": false})).unwrap();
    assert_pcm(monitor(&app), [0.175, 0.175]);
}
