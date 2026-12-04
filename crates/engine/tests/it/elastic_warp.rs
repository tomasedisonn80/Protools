//! Generated stereo impulses with distinct levels expose altered frame timing and channel alignment.

use serde_json::{Value, json};
use soundcraft_engine::{Engine, io};
use soundcraft_model::{BitDepthSetting, ChannelFormat, Clip, FileFormat, Session, TrackId, TrackKind};
use soundcraft_time::Range;

fn fixture() -> (Engine, TrackId, Clip) {
    let mut session = Session { bit_depth: BitDepthSetting::Float32, ..Default::default() };
    let events = [(150, 0.2), (600, 0.3), (1200, 0.4), (1900, 0.5), (2450, 0.6), (2900, 0.7), (3560, 0.8)];
    let mut left = vec![0.0_f32; 4700];
    for (frame, amplitude) in events {
        left[256 + frame] = amplitude;
    }
    let right = left.iter().map(|sample| *sample * -0.5).collect();
    let audio = craft_audio::AudioBuffer { sample_rate: session.sample_rate.hz(), channels: vec![left, right] };
    let source = io::add_source(&mut session, "Generated pin test impulses", audio, None, FileFormat::Wav);
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Impulse timing"));
    let clip = Clip::audio(session.new_clip_id(), "Pin test impulses", source, 256, 4000, 4000);
    soundcraft_engine::edit::place_clip(&mut session, track, clip.clone());
    (Engine::new(session), track, clip)
}

fn anchors(engine: &mut Engine, clip: &Clip) -> Value {
    engine.execute("clip.warp_map", &json!({"clip": clip.id})).unwrap()["anchors"].clone()
}

fn move_to(engine: &mut Engine, clip: &Clip, source: i64, target: i64) -> Value {
    engine.execute("clip.warp_exterior", &json!({"clip": clip.id, "source": source, "target": target})).unwrap()
}

fn pcm(engine: &Engine, track: TrackId, start: i64, end: i64) -> Vec<Vec<f32>> {
    soundcraft_mix::render_clips(engine.session(), track, Range::new(start, end))
}

#[test]
fn exterior_warp_keeps_opposite_anchors_and_pcm_fixed() {
    let (mut engine, track, clip) = fixture();
    let dry = pcm(&engine, track, 0, 10_000);
    let initial_sources = engine.session().sources.len();
    engine.execute("clip.warp_anchors", &json!({"clip": clip.id, "anchors": [600, 1900, 2900]})).unwrap();
    let pinned = anchors(&mut engine, &clip);
    let right = move_to(&mut engine, &clip, 3560, 7890);
    assert_eq!(right["start"], clip.start);
    assert_eq!(right["end"], 8550);
    assert_eq!(right["anchors"], pinned);
    let longer = pcm(&engine, track, 0, 10_000);
    for (dry, rendered) in dry.iter().zip(&longer) {
        assert_eq!(&dry[..6900], &rendered[..6900]);
        assert_eq!(dry[7560], rendered[7890]);
        assert_eq!(rendered[7560], 0.0);
    }
    assert_eq!(engine.session().sources.len(), initial_sources + 1);

    // Move the other exterior on the already-warped clip, leaving the first edit intact.
    let left = move_to(&mut engine, &clip, 150, 3925);
    assert_eq!(left["start"], 3700);
    assert_eq!(left["end"], right["end"]);
    assert_eq!(left["anchors"], pinned);
    let both = pcm(&engine, track, 0, 10_000);
    for ((dry, longer), rendered) in dry.iter().zip(&longer).zip(&both) {
        assert_eq!(&longer[4600..], &rendered[4600..]);
        assert_eq!(dry[4150], rendered[3925]);
        assert_eq!(rendered[4150], 0.0);
    }
    assert!(soundcraft_engine::edit::clip_has_elastic_processing(engine.session(), engine.session().find_clip(clip.id).unwrap().1));
    let bad = engine.execute("clip.warp_exterior", &json!({"clip": clip.id, "source": 1200, "target": 5000})).unwrap_err();
    assert!(bad.to_string().contains("outside the first or last anchor"));
    assert_eq!(pcm(&engine, track, 0, 10_000), both);
    engine.execute("edit.undo", &Value::Null).unwrap();
    assert_eq!(pcm(&engine, track, 0, 10_000), longer);
    engine.execute("edit.undo", &Value::Null).unwrap();
    assert_eq!(pcm(&engine, track, 0, 10_000), dry);
    assert_eq!(anchors(&mut engine, &clip), pinned);
    assert_eq!(engine.session().sources.len(), initial_sources);
}

#[test]
fn exterior_collision_and_source_event_crossing_leave_arrangement_intact() {
    let (mut engine, track, clip) = fixture();
    let neighbor = Clip::audio(engine.session_mut().new_clip_id(), "Neighbor", clip.source().unwrap(), 256, 8150, 400);
    soundcraft_engine::edit::place_clip(engine.session_mut(), track, neighbor.clone());
    engine.execute("clip.warp_anchors", &json!({"clip": clip.id, "anchors": [600, 2900]})).unwrap();
    let original = pcm(&engine, track, 0, 10_000);
    for (target, error) in [(6850, "same side"), (7890, "neighboring clips")] {
        let err = engine.execute("clip.warp_exterior", &json!({"clip": clip.id, "source": 3560, "target": target})).unwrap_err();
        assert!(err.to_string().contains(error));
        assert_eq!(engine.session().sources.len(), 1);
        assert_eq!(pcm(&engine, track, 0, 10_000), original);
        assert_eq!(engine.session().find_clip(neighbor.id).unwrap().1.range(), neighbor.range());
    }
}
