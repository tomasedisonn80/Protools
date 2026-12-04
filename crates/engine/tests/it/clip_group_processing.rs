use serde_json::json;
use soundcraft_engine::{Engine, edit::place_clip, io};
use soundcraft_model::{BitDepthSetting, ChannelFormat, Clip, FileFormat, Session, TrackKind};
use soundcraft_time::Range;

fn tone(s: &mut Session, sample: f32) -> soundcraft_model::SourceId {
    let audio = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![vec![sample; 9000]] };
    io::add_source(s, "Original group test signal", audio, None, FileFormat::Wav)
}

#[test]
fn external_group_crossfade_spans_internal_edits_without_changing_any_member_fades_or_positions() {
    let mut s = Session { bit_depth: BitDepthSetting::Float32, ..Default::default() };
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Group crossfade"));
    let sources = [0.6, 0.2, -0.2].map(|sample| tone(&mut s, sample));
    let clips = [(1000, 2600), (3600, 1200), (4800, 1600)]
        .into_iter()
        .zip(sources)
        .map(|((start, len), source)| {
            let clip = Clip::audio(s.new_clip_id(), "Fade segment", source, 2500, start, len);
            let id = clip.id;
            place_clip(&mut s, track, clip);
            id
        })
        .collect::<Vec<_>>();
    let mut e = Engine::new(s);
    e.execute("edit.select", &json!({"track": track, "start": 3400, "end": 3800})).unwrap();
    e.execute("edit.fades_create", &json!({"shape": "linear"})).unwrap();
    e.execute("edit.select", &json!({"clips": clips[..2]})).unwrap();
    e.execute("clip.group", &json!({})).unwrap();
    e.execute("edit.select", &json!({"track": track, "start": 3200, "end": 5000})).unwrap();

    let dry = e.session_arc();
    let span = Range::new(1000, 6400);
    let original = soundcraft_mix::render_clips(&dry, track, span);
    let grouped = e.execute("edit.fades_create", &json!({"shape": "linear"})).unwrap();
    assert_eq!(grouped["fades"], 1);
    let wet = e.session_arc();
    for clip in &clips[..2] {
        assert_eq!(wet.find_clip(*clip), dry.find_clip(*clip));
    }
    let neighbor = wet.find_clip(clips[2]).unwrap().1;
    assert_eq!((neighbor.start, neighbor.end(), neighbor.source_offset(), neighbor.fade_in.len), (3200, 6400, 900, 1600));

    let output = soundcraft_mix::render_clips(&wet, track, span);
    for (i, (&before, &after)) in original[0].iter().zip(&output[0]).enumerate() {
        let sample = span.start + i as i64;
        let expected = if (3200..4800).contains(&sample) {
            let x = (sample - 3200) as f32 / 1600.0;
            before * (1.0 - x) + (-0.2) * x
        } else {
            before
        };
        assert!((after - expected).abs() < 0.00001, "sample {sample}: {after} expected {expected}");
    }
    let mix_dry = soundcraft_mix::render_range(&dry, span, 256);
    let mix_wet = soundcraft_mix::render_range(&wet, span, 512);
    assert_ne!(mix_wet[0][2300], mix_dry[0][2300]);
    assert_ne!(mix_wet[0][2600], mix_dry[0][2600]);
    assert_eq!(mix_wet[0][2100], mix_dry[0][2100]);
    assert!(e.undo());
    assert_eq!(e.session(), dry.as_ref());
    assert!(e.redo());

    let (bytes, _) = io::session_bundle(e.session()).unwrap();
    let mut opened = Engine::default();
    io::open_session_bytes(&mut opened, "Saved composite fade", &bytes).unwrap();
    assert!(soundcraft_mix::render_clips(opened.session(), track, span) == output);
    opened.execute("edit.fades_delete", &json!({"track": track, "start": 3200, "end": 5000})).unwrap();
    let restored = opened.session();
    for clip in clips {
        assert_eq!(restored.find_clip(clip), dry.find_clip(clip));
    }
    assert!(soundcraft_mix::render_clips(restored, track, span) == original);
}
