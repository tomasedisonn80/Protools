//! A generated repeat with distinct source landmarks makes both phase and partial tails measurable.

use serde_json::json;
use soundcraft_engine::{Engine, io};
use soundcraft_model::{BitDepthSetting, ChannelFormat, Clip, FileFormat, Session, TrackKind};
use soundcraft_time::Range;

#[test]
fn resizing_a_loop_preserves_its_period_and_partial_pcm_across_undo_and_reopen() {
    let mut s = Session { bit_depth: BitDepthSetting::Float32, ..Default::default() };
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Loop audio"));
    let period = 5120;
    let offset = 250;
    let unit: Vec<_> = (0..period).map(|frame| (frame as f32 * 0.16).sin() * if frame < period / 2 { 0.25 } else { 0.7 }).collect();
    let mut raw = vec![0.9; offset as usize];
    raw.extend(&unit);
    raw.extend(vec![0.9; offset as usize]);
    let pcm = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![raw] };
    let source = io::add_source(&mut s, "Generated periodic clip", pcm, None, FileFormat::Wav);
    let anchor = 12_800;
    let first = Clip::audio(s.new_clip_id(), "Period", source, offset, anchor, period);
    let another = Clip::audio(s.new_clip_id(), "Unrelated loop", source, offset, 49_000, period);
    soundcraft_engine::edit::place_clip(&mut s, track, first.clone());
    soundcraft_engine::edit::place_clip(&mut s, track, another.clone());
    let mut engine = Engine::new(s);
    for clip in [&first, &another] {
        engine.execute("clip.loop", &json!({"clip": clip.id, "count": 4})).unwrap();
    }
    let initial = engine.session_arc();
    let other = |s: &Session| soundcraft_mix::render_clips(s, track, Range::new(49_000, 49_000 + 4 * period));
    let fixed = other(&initial);
    let repeat = |engine: &Engine| {
        let s = engine.session();
        let group = s.find_clip(first.id).unwrap().1.loop_id;
        s.track(track).unwrap().clips().iter().filter(|clip| clip.loop_id == group).cloned().collect::<Vec<_>>()
    };
    let check = |engine: &Engine, periods: usize| {
        let end = anchor + (periods as i64 - 1) * period + period / 2;
        let expected: Vec<_> = unit.iter().copied().cycle().take((end - anchor) as usize).collect();
        let actual = soundcraft_mix::render_clips(engine.session(), track, Range::new(anchor, end));
        assert!(actual[0] == expected, "loop audio did not match the source prefix");
        assert_eq!(engine.session().sources.len(), 1);
        assert!(other(engine.session()) == fixed, "a different loop was changed");
    };
    let last = repeat(&engine).last().unwrap().id;
    let shorter = engine.execute("clip.resize_loop", &json!({"clip": last, "edge": "end", "to": anchor + 2 * period + period / 2})).unwrap();
    assert_eq!(shorter["repetitions"], 3);
    check(&engine, 3);
    let short = engine.session_arc();
    let last = repeat(&engine).last().unwrap().id;
    engine.execute("clip.resize_loop", &json!({"clip": last, "edge": "end", "to": anchor + 3 * period + period / 2})).unwrap();
    check(&engine, 4);
    assert!(engine.undo());
    assert_eq!(engine.session(), short.as_ref());
    assert!(engine.undo());
    assert_eq!(engine.session(), initial.as_ref());

    let last = repeat(&engine).last().unwrap().id;
    engine.execute("clip.resize_loop", &json!({"clip": last, "edge": "end", "to": anchor + period / 2})).unwrap();
    assert_eq!(repeat(&engine).len(), 1);
    check(&engine, 1);
    let (bytes, _) = io::session_bundle(engine.session()).unwrap();
    let mut opened = Engine::default();
    io::open_session_bytes(&mut opened, "Generated loop", &bytes).unwrap();
    opened.execute("clip.resize_loop", &json!({"clip": first.id, "edge": "end", "to": anchor + 3 * period + period / 2})).unwrap();
    check(&opened, 4);
    let before_overlap = opened.session_arc();
    let last = repeat(&opened).last().unwrap().id;
    assert!(opened.execute("clip.resize_loop", &json!({"clip": last, "edge": "end", "to": 49_500})).is_err());
    assert_eq!(opened.session(), before_overlap.as_ref());

    opened.execute("clip.resize_loop", &json!({"clip": first.id, "edge": "start", "to": anchor + period / 2})).unwrap();
    let span = Range::new(anchor + period / 2, anchor + 3 * period + period / 2);
    let after = soundcraft_mix::render_clips(opened.session(), track, span);
    let expected: Vec<_> = unit.iter().copied().cycle().skip((period / 2) as usize).take(span.len() as usize).collect();
    assert!(after[0] == expected, "left trim changed the phase of the remaining repetitions");
}

#[test]
fn moving_from_a_middle_repetition_shifts_the_whole_loop_and_preserves_pcm() {
    let mut s = Session::default();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Loops"));
    let period = 2560;
    let pcm = craft_audio::AudioBuffer {
        sample_rate: s.sample_rate.hz(),
        channels: vec![(0..period).map(|frame| (frame as f32 * 0.079).sin() * 0.6).collect()],
    };
    let src = io::add_source(&mut s, "Generated loop unit", pcm, None, FileFormat::Wav);
    let [first, other] = [6400, 40_000].map(|at| {
        let clip = Clip::audio(s.new_clip_id(), "Loop unit", src, 0, at, period);
        soundcraft_engine::edit::place_clip(&mut s, track, clip.clone());
        clip
    });
    let mut engine = Engine::new(s);
    for clip in [&first, &other] {
        engine.execute("clip.loop", &json!({"clip": clip.id, "length": 3 * period + period / 2})).unwrap();
    }
    let before = engine.session_arc();
    let group = before.find_clip(first.id).unwrap().1.loop_id;
    let original: Vec<_> = before.track(track).unwrap().clips().iter().filter(|clip| clip.loop_id == group).collect();
    let extent = Range::new(first.start, original.last().unwrap().end());
    let raw_pcm = soundcraft_mix::render_clips(&before, track, extent);
    let by = 9600;
    let grabbed = original[1];
    let result = engine.execute("edit.move_clips", &json!({"clip": grabbed.id, "to": grabbed.start + by})).unwrap();
    assert_eq!(result["moved"], 4);
    let after = engine.session();
    for old in original {
        let moved = after.find_clip(old.id).unwrap().1;
        assert_eq!(moved.start, old.start + by);
        assert_eq!(moved.length, old.length);
        assert_eq!(moved.source(), old.source());
    }
    assert_eq!(after.find_clip(other.id).unwrap().1, before.find_clip(other.id).unwrap().1);
    let untouched = Range::new(other.start, other.start + 4 * period);
    assert!(soundcraft_mix::render_clips(after, track, untouched) == soundcraft_mix::render_clips(&before, track, untouched));
    assert!(soundcraft_mix::render_clips(after, track, Range::new(extent.start + by, extent.end + by)) == raw_pcm);
    assert!(engine.undo());
    assert_eq!(engine.session(), before.as_ref());

    engine.session_mut().find_clip_mut(first.id).unwrap().edit_locked = true;
    let locked = engine.session_arc();
    assert!(engine.execute("edit.move_clips", &json!({"clip": grabbed.id, "by": by})).unwrap_err().to_string().contains("unlock the loop"));
    assert_eq!(engine.session(), locked.as_ref());
}
