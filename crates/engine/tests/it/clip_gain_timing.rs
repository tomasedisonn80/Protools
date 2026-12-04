use serde_json::json;
use soundcraft_engine::{Engine, edit::place_clip, io};
use soundcraft_model::{BitDepthSetting, ChannelFormat, Clip, FileFormat, Session, SourceId, TrackKind};
use soundcraft_time::Range;

fn constant_source(s: &mut Session) -> SourceId {
    let tone = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![vec![0.5; 260_000]] };
    io::add_source(s, "Generated gain reference", tone, None, FileFormat::Wav)
}

#[test]
fn nudge_in_clip_gain_view_moves_the_selected_breakpoints_without_moving_the_clip() {
    let mut s = Session { bit_depth: BitDepthSetting::Float32, ..Default::default() };
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Gain view nudge"));
    let source = constant_source(&mut s);
    let mut clip = Clip::audio(s.new_clip_id(), "Constant input", source, 71, 4000, 4800);
    clip.gain_db = -2.0;
    clip.gain_env = vec![(0, 0.0), (600, 4.0), (1200, -8.0), (1750, 2.0), (2700, 0.0), (4800, 0.0)];
    place_clip(&mut s, track, clip.clone());
    let mut e = Engine::new(s);
    e.execute("track.view", &json!({"track": track, "view": "clip_gain"})).unwrap();
    e.execute("edit.select", &json!({"track": track, "start": 5150, "end": 5950})).unwrap();
    e.execute("view.nudge", &json!({"value": {"samples": 200}})).unwrap();
    let before = e.session_arc();
    let result = e.execute("edit.nudge", &json!({"direction": 1})).unwrap();
    assert_eq!((result["by"].as_i64(), result["points"].as_u64()), (Some(200), Some(2)));
    let after = e.session_arc();
    let changed = after.find_clip(clip.id).unwrap().1;
    assert_eq!(changed.gain_env, vec![(0, 0.0), (600, 4.0), (1400, -8.0), (1950, 2.0), (2700, 0.0), (4800, 0.0)]);
    let mut restored_shape = changed.clone();
    restored_shape.gain_env.clone_from(&clip.gain_env);
    assert_eq!(restored_shape, clip);
    assert_eq!(after.edit.selection, Range::new(5350, 6150));
    let level = |s: &Session, at| soundcraft_mix::render_clips(s, track, Range::new(at, at + 1))[0][0];
    for (offset, db) in [(600, 2.0_f32), (1400, -10.0), (1950, 0.0), (2700, -2.0)] {
        assert!((level(&after, clip.start + offset) - 0.5 * 10_f32.powf(db / 20.0)).abs() < 0.00001);
    }
    assert_ne!(level(&before, 5400), level(&after, 5400));
    assert!(e.execute("edit.nudge", &json!({"direction": 1, "count": 4})).unwrap_err().to_string().contains("unselected"));
    assert_eq!(e.session(), after.as_ref());
    assert!(e.undo());
    assert_eq!(e.session(), before.as_ref());
    assert!(e.redo());

    let (bytes, _) = io::session_bundle(e.session()).unwrap();
    let mut opened = Engine::default();
    io::open_session_bytes(&mut opened, "Nudged gain envelopes", &bytes).unwrap();
    let span = clip.range();
    assert!(soundcraft_mix::render_clips(opened.session(), track, span) == soundcraft_mix::render_clips(&after, track, span));
}

#[test]
fn copied_clip_gain_uses_musical_subdivisions_on_tick_tracks_and_samples_on_linear_tracks() {
    use soundcraft_time::TICKS_PER_QUARTER;

    let mut s = Session { bit_depth: BitDepthSetting::Float32, ..Default::default() };
    let beat = TICKS_PER_QUARTER;
    s.tempo.set_tempo(8 * beat, 90.0).unwrap();
    let rate = s.sample_rate;
    let paste_at = s.tempo.tick_to_samples(8 * beat + beat / 4, rate);
    let src = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("120 BPM source"));
    let tick = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("90 BPM musical destination"));
    let linear = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Sample destination"));
    s.track_mut(tick).unwrap().ticks_timebase = true;
    let media = constant_source(&mut s);
    let mut pattern = Clip::audio(s.new_clip_id(), "Source envelope", media, 51, 0, 48_000);
    pattern.gain_env = vec![(0, -5.0), (12_000, -12.0), (24_000, -2.0), (36_000, -8.0), (47_999, 1.0)];
    place_clip(&mut s, src, pattern.clone());
    let targets = [tick, linear].map(|track| {
        let mut clip = Clip::audio(s.new_clip_id(), "Destination source", media, 701, paste_at - 1000, 77_000);
        clip.gain_db = -9.0;
        place_clip(&mut s, track, clip.clone());
        clip
    });
    let mut e = Engine::new(s);
    e.execute("edit.select", &json!({"track": src, "start": 0, "end": 48_000})).unwrap();
    e.execute("edit.copy_clip_gain", &json!({})).unwrap();
    e.execute("edit.select", &json!({"tracks": [tick, linear], "start": paste_at, "end": paste_at})).unwrap();
    let before = e.session_arc();
    assert_eq!(e.execute("edit.paste_clip_gain", &json!({})).unwrap()["clips"], 2);
    let after = e.session_arc();
    let map = [([16_000, 32_000, 48_000], 64_000), ([12_000, 24_000, 36_000], 48_000)];
    let level = |s: &Session, track, at| soundcraft_mix::render_clips(s, track, Range::new(at, at + 1))[0][0];
    for index in 0..2 {
        let track = [tick, linear][index];
        let clip = after.find_clip(targets[index].id).unwrap().1;
        assert_eq!((clip.range(), clip.source(), clip.source_offset()), (targets[index].range(), Some(media), 701));
        for (offset, db) in map[index].0.into_iter().zip([-12.0_f32, -2.0, -8.0]) {
            assert!(clip.gain_env.contains(&(1000 + offset, db)));
            assert!((level(&after, track, paste_at + offset) - 0.5 * 10_f32.powf(db / 20.0)).abs() < 0.00001);
        }
        for at in [paste_at - 1, paste_at + map[index].1] {
            assert_eq!(level(&after, track, at), level(&before, track, at));
        }
    }
    assert_ne!(level(&after, tick, paste_at + 16_000), level(&after, linear, paste_at + 16_000));
    assert_eq!(after.find_clip(pattern.id).unwrap().1, &pattern);
    assert!(e.undo());
    assert_eq!(e.session(), before.as_ref());
    assert!(e.redo());
    assert_eq!(e.session(), after.as_ref());

    let (bytes, _) = io::session_bundle(e.session()).unwrap();
    let mut opened = Engine::default();
    io::open_session_bytes(&mut opened, "Musical clip gain paste", &bytes).unwrap();
    for (track, clip) in [tick, linear].into_iter().zip(targets) {
        assert!(soundcraft_mix::render_clips(opened.session(), track, clip.range()) == soundcraft_mix::render_clips(&after, track, clip.range()));
    }
}
