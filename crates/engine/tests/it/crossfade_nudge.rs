use serde_json::json;
use soundcraft_engine::{Engine, edit::place_clip, io};
use soundcraft_model::{BitDepthSetting, ChannelFormat, Clip, Fade, FadeShape, FileFormat, Session, TrackKind};
use soundcraft_time::Range;

#[test]
fn nudging_one_crossfade_clip_refits_the_measured_overlap_then_removes_its_transition() {
    let mut s = Session { bit_depth: BitDepthSetting::Float32, ..Default::default() };
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Two connected fades"));
    let sources = [0.75, -0.25].map(|sample| {
        let signal = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![vec![sample; 6000]] };
        io::add_source(&mut s, "Generated crossfade signal", signal, None, FileFormat::Wav)
    });
    let mut outgoing = Clip::audio(s.new_clip_id(), "Outgoing", sources[0], 100, 1000, 2000);
    outgoing.fade_in = Fade { len: 125, shape: FadeShape::Linear, curvature: 0.3 };
    let mut incoming = Clip::audio(s.new_clip_id(), "Incoming", sources[1], 700, 3000, 2000);
    incoming.fade_out = Fade { len: 95, shape: FadeShape::Linear, curvature: -0.3 };
    for clip in [&outgoing, &incoming] {
        place_clip(&mut s, track, clip.clone());
    }
    let mut e = Engine::new(s);
    e.execute("edit.select", &json!({"track": track, "start": 2700, "end": 3300})).unwrap();
    e.execute("edit.fades_create", &json!({"shape": "linear"})).unwrap();
    e.execute("view.nudge", &json!({"value": {"samples": 200}})).unwrap();
    let original = e.session_arc();
    let generated = |session: &Session, at| soundcraft_mix::render_clips(session, track, Range::new(at, at + 1))[0][0];
    let first = original.find_clip(outgoing.id).unwrap().1;
    let second = original.find_clip(incoming.id).unwrap().1;
    assert_eq!((first.end(), second.start), (3300, 2700));
    assert!((generated(&original, 3000) - 0.25).abs() < 0.003);

    let result = e.execute("edit.nudge", &json!({"clip": incoming.id, "direction": 1})).unwrap();
    assert_eq!(result["by"], 200);
    assert_eq!(result["crossfade"], true);
    let refitted = e.session_arc();
    let a = refitted.find_clip(outgoing.id).unwrap().1;
    let b = refitted.find_clip(incoming.id).unwrap().1;
    assert_eq!((a.start, a.end(), b.start, b.end()), (1000, 3300, 2900, 5200));
    assert_eq!((a.source_offset(), b.source_offset()), (first.source_offset(), second.source_offset()));
    assert_eq!((a.fade_out.len, b.fade_in.len), (400, 400));
    assert_eq!(a.fade_in, outgoing.fade_in);
    assert_eq!(b.fade_out, incoming.fade_out);
    assert!((generated(&refitted, 3000) - 0.5).abs() < 0.003);
    assert!(e.undo());
    assert_eq!(e.session(), original.as_ref());
    assert!(e.redo());

    let (bytes, _) = io::session_bundle(e.session()).unwrap();
    let mut opened = Engine::default();
    io::open_session_bytes(&mut opened, "Refit crossfade", &bytes).unwrap();
    assert_eq!(opened.session().find_clip(incoming.id).unwrap().1.fade_in.len, 400);
    opened.execute("edit.nudge", &json!({"clip": incoming.id, "direction": 1, "count": 5})).unwrap();
    let separated = opened.session();
    let a = separated.find_clip(outgoing.id).unwrap().1;
    let b = separated.find_clip(incoming.id).unwrap().1;
    assert_eq!((a.end(), b.start, a.fade_out.len, b.fade_in.len), (3300, 3900, 0, 0));
    assert_eq!(generated(separated, 3200), 0.75);
    assert_eq!(generated(separated, 3500), 0.0);
    assert_eq!(generated(separated, 3900), -0.25);
    assert_eq!(separated.sources.len(), 2);
}
