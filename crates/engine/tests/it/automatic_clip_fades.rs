use serde_json::json;
use soundcraft_engine::{Engine, edit::place_clip, io};
use soundcraft_model::{BitDepthSetting, ChannelFormat, Clip, Fade, FadeShape, FileFormat, Session, TrackKind};
use soundcraft_time::Range;

#[test]
fn automatic_clip_fades_match_playback_and_bounce_without_editing_clip_fades_or_media() {
    let mut s = Session { bit_depth: BitDepthSetting::Float32, ..Default::default() };
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Automatic clip fades"));
    let signal = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![vec![0.5; 6000]] };
    let source = io::add_source(&mut s, "Generated abrupt edges", signal, None, FileFormat::Wav);
    let clip = Clip::audio(s.new_clip_id(), "Unfaded media", source, 71, 2000, 1600);
    let mut authored = Clip::audio(s.new_clip_id(), "Explicit clip fade", source, 2700, 5000, 1600);
    authored.fade_in = Fade { len: 82, shape: FadeShape::SCurve, curvature: 0.2 };
    place_clip(&mut s, track, clip.clone());
    place_clip(&mut s, track, authored.clone());
    let mut e = Engine::new(s);
    let before = e.session_arc();
    let span = Range::new(0, 6800);
    let raw = soundcraft_mix::render_range(&before, span, 128);
    assert!(raw[0][2000].abs() > 0.1);
    assert_eq!(e.execute("setup.clip_auto_fade", &json!({"ms": 4.0})).unwrap()["ms"], 4.0);
    let enabled = e.session_arc();
    let played = soundcraft_mix::render_range(&enabled, span, 257);
    let at = |index: usize, ratio: f32| assert!((played[0][index] - raw[0][index] * ratio).abs() < 0.00001, "sample {index}");
    at(2000, 0.0);
    at(2096, 0.5);
    at(2192, 1.0);
    at(3408, 1.0);
    at(3504, 0.5);
    at(3599, 1.0 / 192.0);
    for i in [5000, 5041, 5082, 5192] {
        at(i, 1.0);
    }
    at(6504, 0.5);

    let path = std::env::temp_dir().join(format!("soundcraft-auto-clip-fade-{}.wav", std::process::id()));
    e.execute("file.bounce_mix", &json!({"path": path, "start": span.start, "end": span.end, "bit_depth": "32f", "replace": true})).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    let (_, bounce) = craft_audio::decode(&bytes, Some("wav")).unwrap();
    assert!(bounce.channels == played);
    assert_eq!(e.session().find_clip(clip.id).unwrap().1, &clip);
    assert_eq!(e.session().find_clip(authored.id).unwrap().1, &authored);
    assert_eq!(e.session().sources, before.sources);
    assert!(std::sync::Arc::ptr_eq(e.session().pool.get(source).unwrap(), before.pool.get(source).unwrap()));

    let (bytes, _) = io::session_bundle(e.session()).unwrap();
    let mut reopened = Engine::default();
    io::open_session_bytes(&mut reopened, "Saved automatic clip ramps", &bytes).unwrap();
    assert!(soundcraft_mix::render_range(reopened.session(), span, 512) == played);
    reopened.execute("setup.clip_auto_fade", &json!({"ms": 0.0})).unwrap();
    assert!(soundcraft_mix::render_range(reopened.session(), span, 128) == raw);
}
