use serde_json::json;
use soundcraft_engine::{Engine, edit::place_clip, io};
use soundcraft_model::{BitDepthSetting, ChannelFormat, Clip, FileFormat, Session, TrackKind};
use soundcraft_time::Range;

#[test]
fn adjusting_a_linked_curve_recalculates_the_opposite_gain_until_the_pair_is_unlinked() {
    let mut s = Session { bit_depth: BitDepthSetting::Float32, ..Default::default() };
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Complementary fades"));
    let audio = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![vec![0.5; 7000]] };
    let source = io::add_source(&mut s, "Generated pair reference", audio, None, FileFormat::Wav);
    let clips = [(1200, 35), (3200, 780)].map(|(at, offset)| {
        let clip = Clip::audio(s.new_clip_id(), "Authored fade contributor", source, offset, at, 2000);
        let id = clip.id;
        place_clip(&mut s, track, clip);
        id
    });
    let mut e = Engine::new(s);
    let overlap = Range::new(2900, 3500);
    e.execute("edit.select", &json!({"track": track, "start": overlap.start, "end": overlap.end})).unwrap();
    e.execute("edit.fades_create", &json!({"shape": "linear"})).unwrap();
    let dry = e.session_arc();
    let read = |s: &Session, id| soundcraft_mix::render_one_clip(s, track, id, overlap).remove(0);
    let baseline = clips.map(|id| read(&dry, id));
    let edit = |e: &mut Engine, clip, side, curvature| {
        e.execute("edit.fades_create", &json!({"clip": clip, "side": side, "shape": "linear", "length": 600, "curvature": curvature})).unwrap();
    };

    e.execute("edit.link_crossfade_equal_gain", &json!({})).unwrap();
    edit(&mut e, clips[0], "out", 0.65);
    let equal_gain = e.session_arc();
    let [out, inc] = clips.map(|id| read(&equal_gain, id));
    assert_ne!(out[300], baseline[0][300]);
    assert_ne!(inc[300], baseline[1][300]);
    assert!(out.iter().zip(&inc).all(|(a, b)| (a + b - 0.5).abs() < 0.00001));
    assert!(soundcraft_mix::render_clips(&equal_gain, track, overlap)[0].iter().all(|x| (*x - 0.5).abs() < 0.00001));
    assert_eq!(equal_gain.find_clip(clips[1]), dry.find_clip(clips[1]));

    e.execute("edit.link_crossfade_equal_power", &json!({})).unwrap();
    edit(&mut e, clips[1], "in", -0.45);
    let equal_power = e.session_arc();
    let [out, inc] = clips.map(|id| read(&equal_power, id));
    assert!(out.iter().zip(&inc).all(|(a, b)| (a * a + b * b - 0.25).abs() < 0.00001));
    assert_eq!(equal_power.find_clip(clips[0]), equal_gain.find_clip(clips[0]));
    for id in clips {
        let before = dry.find_clip(id).unwrap().1;
        let after = equal_power.find_clip(id).unwrap().1;
        assert_eq!((before.range(), before.source_offset(), before.source()), (after.range(), after.source_offset(), after.source()));
    }
    let (bytes, _) = io::session_bundle(&equal_power).unwrap();
    let mut opened = Engine::default();
    io::open_session_bytes(&mut opened, "Saved linked fade", &bytes).unwrap();
    assert!(read(opened.session(), clips[0]) == out);
    assert!(read(opened.session(), clips[1]) == inc);
    opened.execute("edit.unlink_crossfade", &json!({})).unwrap();
    let unlinked = opened.session_arc();
    let untouched = read(&unlinked, clips[0]);
    let incoming_before = read(&unlinked, clips[1]);
    edit(&mut opened, clips[1], "in", 0.55);
    assert!(read(opened.session(), clips[0]) == untouched);
    assert_ne!(read(opened.session(), clips[1]), incoming_before);
    assert!(opened.undo());
    assert_eq!(opened.session(), unlinked.as_ref());

    // Offsetting the previously following side makes it the driver. Its late onset is
    // preserved, and the other clip follows the law against that offset-aware curve.
    opened.execute("edit.link_crossfade_equal_power", &json!({})).unwrap();
    opened.execute("edit.offset_crossfade_out", &json!({"offset": 150})).unwrap();
    let [out, inc] = clips.map(|id| read(opened.session(), id));
    assert_eq!(out[100], 0.5);
    assert_eq!(inc[100], 0.0);
    assert!(out.iter().zip(&inc).all(|(a, b)| (a * a + b * b - 0.25).abs() < 0.00001));
}
