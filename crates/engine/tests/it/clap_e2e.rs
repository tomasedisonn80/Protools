//! A hosted CLAP plugin through the whole stack: `mix.insert` / `mix.insert_param` accept a
//! `clap:` id and the mix engine renders through it. Uses the test plugin built from
//! `crates/clap-host/tests/fixture` (a gain whose param "7" is linear gain).

use craft_audio::AudioBuffer;
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::{ChannelFormat, Clip, SourceAudio, SourceId, TrackKind};
use soundcraft_time::Range;
use std::sync::Arc;

#[path = "../../../clap-host/tests/fixture_driver.rs"]
mod fixture_driver;
use fixture_driver::install_fixture;

#[test]
fn clap_insert_renders_through_the_mix() {
    install_fixture();
    let mut e = Engine::default();
    let list = e.execute("engine.clap_plugins", &json!({})).unwrap();
    assert!(list.as_array().unwrap().iter().any(|d| d["id"] == "clap:org.soundcraft.test.gain"));

    let s = e.session_mut();
    let t = s.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
    s.pool.insert(SourceId(77), Arc::new(SourceAudio::new(AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 4800]] })));
    let id = s.new_clip_id();
    s.track_mut(t).unwrap().playlist_mut().unwrap().clips.push(Clip::audio(id, "dc", SourceId(77), 0, 0, 4800));
    let dry = soundcraft_mix::render_range(e.session(), Range::new(0, 4800), 512)[0][2000];
    assert!(dry.abs() > 0.01);

    let r = e.execute("mix.insert", &json!({"track": t.0, "plugin": "clap:org.soundcraft.test.gain", "params": {"7": 2.0}})).unwrap();
    assert_eq!(r["plugin"], "clap:org.soundcraft.test.gain");
    let wet = soundcraft_mix::render_range(e.session(), Range::new(0, 4800), 512)[0][2000];
    assert!((wet - 2.0 * dry).abs() < 1e-4, "dry {dry} wet {wet}");

    e.execute("mix.insert_param", &json!({"track": t.0, "slot": 0, "param": "7", "value": 0.5})).unwrap();
    let half = soundcraft_mix::render_range(e.session(), Range::new(0, 4800), 512)[0][2000];
    assert!((half - 0.5 * dry).abs() < 1e-4, "dry {dry} half {half}");
    assert!(e.execute("mix.insert_param", &json!({"track": t.0, "slot": 0, "param": "Gain", "value": 1.0})).is_err());
}

#[test]
fn a_refused_state_is_reported() {
    install_fixture();
    let gain = "clap:org.soundcraft.test.gain";
    let make = |state: Option<&[u8]>| soundcraft_mix::create_instance(gain, state, 48_000.0, 512, 2).unwrap();
    let saved = make(None).plugin.save_state().unwrap();
    assert!(!make(None).refused_state);
    assert!(!make(Some(&saved)).refused_state);
    assert!(make(Some(&[0xff; 16])).refused_state, "NaN gain");
}

#[test]
fn clap_state_is_captured_stored_and_restored_before_the_first_block() {
    install_fixture();
    let gain = "clap:org.soundcraft.test.gain";
    let mut e = Engine::default();
    let s = e.session_mut();
    let t = s.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
    s.pool.insert(SourceId(78), Arc::new(SourceAudio::new(AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 4800]] })));
    let id = s.new_clip_id();
    s.track_mut(t).unwrap().playlist_mut().unwrap().clips.push(Clip::audio(id, "dc", SourceId(78), 0, 0, 4800));
    e.execute("mix.insert", &json!({"track": t.0, "plugin": gain, "params": {"7": 2.0}})).unwrap();

    // A realtime-style engine: the instance is created "on the UI thread" from the specs and
    // adopted; its live state (gain 1.5, changed behind the session's back as a plugin GUI
    // would) is captured and stored on the insert.
    let mut eng = soundcraft_mix::MixEngine::new(48_000.0, 512);
    eng.set_external_instances(true);
    let specs = soundcraft_mix::instance_specs(e.session());
    assert_eq!(specs.len(), 1);
    let mut p = soundcraft_mix::create_instance(&specs[0].id, None, 48_000.0, 512, specs[0].ch).unwrap().plugin;
    p.set_param("7", 1.5);
    let mut io = vec![vec![0.0f32; 64]];
    p.process(&mut io, 64);
    let mut reader = p.state_reader().unwrap();
    eng.adopt(vec![soundcraft_mix::PreparedInstance { track: t, slot: 0, id: gain.into(), ch: 1, plugin: p }]);
    eng.ensure_synced(e.session());
    let blob = reader.save_state().unwrap();
    e.execute("mix.insert_state", &json!({"track": t.0, "slot": 0, "state": soundcraft_model::b64::encode(&blob)})).unwrap();
    assert_eq!(eng.take_retired().len(), 0);

    // Offline render (synchronous creation): the state is restored before the first block.
    // With the gain absent from the session's params, the state's 1.5 is what plays.
    let gain_of = |s: &soundcraft_model::Session| soundcraft_mix::render_range(s, Range::new(0, 4800), 512)[0][2000];
    let mut s2 = e.session().clone();
    s2.track_mut(t).unwrap().mixer.inserts[0].as_mut().unwrap().params.remove("7");
    let restored = gain_of(&s2);
    let mut s3 = e.session().clone();
    let ins = s3.track_mut(t).unwrap().mixer.inserts[0].as_mut().unwrap();
    ins.state = None;
    ins.params.insert("7".into(), 1.5);
    let reference = gain_of(&s3);
    assert!((restored - reference).abs() < 1e-5, "state {restored} vs param 1.5 {reference}");
    // Session params apply on top of the state.
    e.execute("mix.insert_param", &json!({"track": t.0, "slot": 0, "param": "7", "value": 0.5})).unwrap();
    let half = gain_of(e.session());
    assert!((half - reference / 3.0).abs() < 1e-5, "{half} vs {}", reference / 3.0);
}

fn source_clip(e: &mut Engine, track: soundcraft_model::TrackId, name: &str, start: i64, channels: Vec<Vec<f32>>) -> soundcraft_model::ClipId {
    let session = e.session_mut();
    let len = channels[0].len() as i64;
    let rate = session.sample_rate.hz();
    let source =
        soundcraft_engine::io::add_source(session, name, AudioBuffer { sample_rate: rate, channels }, None, soundcraft_model::FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), name, source, 0, start, len);
    let id = clip.id;
    soundcraft_engine::edit::place_clip(session, track, clip);
    id
}

#[test]
fn audiosuite_renders_hosted_clap_gain_and_compensates_its_changed_latency() {
    install_fixture();
    let mut engine = Engine::default();
    let track = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, None);
    // Original stereo PCM with distinct impulses, including either side of a host block boundary.
    let mut input = vec![vec![0.0; 1_537]; 2];
    input[0][0] = 0.6;
    input[0][1_024] = 0.4;
    input[1][337] = -0.35;
    input[1][1_536] = 0.25;
    let clip = source_clip(&mut engine, track, "Selected impulses", 900, input.clone());
    let unrelated = source_clip(&mut engine, track, "Unselected", 3_500, vec![vec![0.1; 100]; 2]);
    engine.execute("edit.select", &json!({"clips": [clip.0]})).unwrap();
    let before = engine.session_arc();
    let old = before.find_clip(clip).unwrap().1;
    let undo = engine.undo_history().len();

    engine.execute("audiosuite.process", &json!({"process": "clap:org.soundcraft.test.offline-effect", "params": {"7": 0.5, "3": 2}})).unwrap();

    let s = engine.session();
    let rendered = s.find_clip(clip).unwrap().1;
    assert_eq!(rendered.range(), old.range());
    assert_eq!(s.edit, before.edit);
    assert_eq!(s.find_clip(unrelated), before.find_clip(unrelated));
    assert_eq!(s.pool.get(old.source().unwrap()).unwrap().buffer.channels, input);
    assert_ne!(rendered.source(), old.source());
    let wet = &s.pool.get(rendered.source().unwrap()).unwrap().buffer.channels;
    for (out, dry) in wet.iter().zip(input) {
        for (out, dry) in out.iter().zip(dry) {
            assert!((*out - 0.5 * dry).abs() < 1e-6, "misaligned or wrong wet sample {out}, dry {dry}");
        }
    }
    assert_eq!(engine.undo_history().len(), undo + 1);
    assert!(engine.undo());
    assert_eq!(engine.session(), before.as_ref());
}

#[test]
fn audiosuite_host_refusal_and_a_late_processing_error_leave_the_session_untouched() {
    install_fixture();
    let mut engine = Engine::default();
    let track = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, None);
    let good = source_clip(&mut engine, track, "Good", 0, vec![vec![0.4; 256]; 2]);
    let bad = source_clip(&mut engine, track, "Error trigger", 512, vec![vec![-0.95; 256]; 2]);
    engine.execute("edit.select", &json!({"clips": [good.0, bad.0]})).unwrap();
    let before = engine.session_arc();
    let undo = engine.undo_history().len();
    for (id, expected) in [
        ("clap:org.soundcraft.test.refuse-offline", "refused offline mode"),
        ("clap:org.soundcraft.test.offline-effect", "failed while processing offline audio"),
    ] {
        let err = engine.execute("audiosuite.process", &json!({"process": id, "params": {"3": 1}})).unwrap_err().to_string();
        assert!(err.contains(expected), "{err}");
        assert!(Arc::ptr_eq(&before, &engine.session_arc()));
        assert_eq!(engine.undo_history().len(), undo);
    }
}

#[test]
fn mapped_object_pan_curves_round_trip_between_a_clap_panner_and_the_native_mixer() {
    use soundcraft_model::{AutoParam, AutomationPoint, surround_automation::SurroundLane};

    install_fixture();
    let mut engine = Engine::default();
    let session = engine.session_mut();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Moving Cue"));
    let audio = Arc::new(SourceAudio::new(AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 5_000]; 2] }));
    session.pool.insert(SourceId(81), audio);
    let clip = session.new_clip_id();
    session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::audio(clip, "steady cue", SourceId(81), 0, 0, 5_000));
    engine.execute("mix.insert", &json!({"track":track,"slot":0,"plugin":"clap:org.soundcraft.test.spatial-panner"})).unwrap();
    let hosted = ["30", "31", "32"].map(|param| AutoParam::Plugin { slot: 0, param: param.to_owned() });
    let positions = [0, 2_000, 4_000];
    let values = [[-100.0, 0.0, 100.0], [-50.0, 50.0, 150.0], [0.0, 200.0, 400.0]];
    for (parameter, values) in hosted.iter().zip(values) {
        let track = engine.session_mut().track_mut(track).unwrap();
        track.lane_mut(parameter).points = positions.into_iter().zip(values).map(|(at, value)| AutomationPoint { at, value }).collect();
    }
    let range = Range::new(0, 5_000);
    let before = soundcraft_mix::render_range(engine.session(), range, 64);
    assert_eq!(before.len(), 2);
    assert!(before[0][100] > 0.15 && before[1][100] < 0.02);
    assert!(before[0][4_400].abs() < 0.0001 && before[1][4_400] > 0.02);

    let command = "automation.transfer_object_pan";
    let args =
        |direction, parameters| json!({"track":track,"slot":0,"direction":direction,"parameters":parameters,"reverse_axes":[false,true,false]});
    let undo_before = engine.undo_history().len();
    assert!(engine.execute(command, &args("to_track", ["30", "30", "32"])).is_err());
    assert_eq!(undo_before, engine.undo_history().len());
    assert_eq!(engine.execute(command, &args("to_track", ["30", "31", "32"])).unwrap()["points"], 9);
    assert_eq!(undo_before + 1, engine.undo_history().len());
    let session = engine.session();
    let path = session.track(track).unwrap();
    for (at, expected) in [(0, [-1.0, 1.0, 0.0]), (1_000, [-0.5, 0.5, 0.25]), (2_000, [0.0, 0.0, 0.5]), (4_000, [1.0, -1.0, 1.0])] {
        let measured = SurroundLane::read_position(path, &session.edit, at);
        assert_eq!([measured.x, measured.y, measured.z], expected);
    }
    let original = path.lane(&hosted[0]).unwrap().points.clone();
    engine.session_mut().track_mut(track).unwrap().lane_mut(&hosted[0]).points[0].value = 80.0;
    let path = engine.session().track(track).unwrap();
    assert_eq!(SurroundLane::read_position(path, &engine.session().edit, 0).x, -1.0);
    assert_ne!(soundcraft_mix::render_range(engine.session(), range, 64), before);
    assert_eq!(engine.execute(command, &args("to_plugin", ["30", "31", "32"])).unwrap()["points"], 9);
    assert_eq!(engine.session().track(track).unwrap().lane(&hosted[0]).unwrap().points, original);
    assert_eq!(soundcraft_mix::render_range(engine.session(), range, 64), before);

    engine.execute("setup.main_format", &json!({"format":"7.1.4"})).unwrap();
    let path = engine.session_mut().track_mut(track).unwrap();
    path.mixer.inserts[0].as_mut().unwrap().bypass = true;
    path.mixer.surround = Some(Default::default());
    let native = soundcraft_mix::render_range(engine.session(), range, 64);
    assert_eq!(native.len(), 12);
    let strongest = |sample: usize| (0..native.len()).max_by(|&a, &b| native[a][sample].abs().total_cmp(&native[b][sample].abs())).unwrap();
    assert_ne!(strongest(100), strongest(4_400), "the copied position changes the speaker receiving the strongest cue");
    assert!(native[8..].iter().any(|speaker| speaker[4_400].abs() > 0.05));
}
