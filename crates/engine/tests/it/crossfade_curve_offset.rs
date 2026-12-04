use serde_json::json;
use soundcraft_engine::{Engine, edit::place_clip, io};
use soundcraft_model::{BitDepthSetting, ChannelFormat, Clip, FileFormat, Session, TrackKind};
use soundcraft_time::Range;

#[test]
fn incoming_crossfade_offset_moves_its_gain_onset_inside_an_unchanged_overlap() {
    let mut s = Session { bit_depth: BitDepthSetting::Float32, ..Default::default() };
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Independent crossfade curves"));
    let sources = [0.6, -0.3].map(|sample| {
        let signal = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![vec![sample; 7000]] };
        io::add_source(&mut s, "Original crossfade signal", signal, None, FileFormat::Wav)
    });
    let outgoing = Clip::audio(s.new_clip_id(), "Outgoing", sources[0], 75, 1000, 2000);
    let incoming = Clip::audio(s.new_clip_id(), "Incoming", sources[1], 750, 3000, 2000);
    place_clip(&mut s, track, outgoing.clone());
    place_clip(&mut s, track, incoming.clone());
    let mut e = Engine::new(s);
    let overlap = Range::new(2700, 3300);
    e.execute("edit.select", &json!({"track": track, "start": overlap.start, "end": overlap.end})).unwrap();
    e.execute("edit.fades_create", &json!({"shape": "linear"})).unwrap();
    let before = e.session_arc();
    let result = e.execute("edit.offset_crossfade_in", &json!({"offset": 150})).unwrap();
    assert_eq!(result["offset"], 150);
    assert_eq!((result["start"].as_i64(), result["end"].as_i64()), (Some(2700), Some(3300)));
    let after = e.session_arc();
    let level = |s: &Session, clip, at| soundcraft_mix::render_one_clip(s, track, clip, Range::new(at, at + 1))[0][0];
    assert!((level(&before, incoming.id, 2775) + 0.0375).abs() < 0.00001);
    assert_eq!(level(&after, incoming.id, 2775), 0.0);
    assert!((level(&after, incoming.id, 3000) + 0.1).abs() < 0.00001);
    assert_eq!(level(&after, incoming.id, 3300), -0.3);
    for clip in [outgoing.id, incoming.id] {
        assert_eq!(after.find_clip(clip), before.find_clip(clip));
    }
    let original_out = soundcraft_mix::render_one_clip(&before, track, outgoing.id, overlap);
    assert!(soundcraft_mix::render_one_clip(&after, track, outgoing.id, overlap) == original_out);
    let before_mix = soundcraft_mix::render_range(&before, overlap, 128);
    let after_mix = soundcraft_mix::render_range(&after, overlap, 197);
    assert!((after_mix[0][300] / before_mix[0][300] - 4.0 / 3.0).abs() < 0.00001);
    assert!(e.execute("edit.offset_crossfade_in", &json!({"offset": 600})).is_err());
    assert_eq!(e.session(), after.as_ref());
    assert!(e.undo());
    assert_eq!(e.session(), before.as_ref());
    assert!(e.redo());

    let (bytes, _) = io::session_bundle(e.session()).unwrap();
    let mut reopened = Engine::default();
    io::open_session_bytes(&mut reopened, "Delayed incoming curve", &bytes).unwrap();
    assert_eq!(soundcraft_engine::cmd::selected_crossfade_curve_offset(&reopened, true), Some(150));
    assert!(soundcraft_mix::render_range(reopened.session(), overlap, 256) == after_mix);
    reopened.execute("edit.offset_crossfade_in", &json!({"offset": 0})).unwrap();
    assert!(soundcraft_mix::render_range(reopened.session(), overlap, 256) == before_mix);
}
