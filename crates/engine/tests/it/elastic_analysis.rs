use serde_json::json;
use soundcraft_engine::{Engine, cmd::elastic_events, edit::place_clip, io};
use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};

#[test]
fn detected_elastic_events_follow_source_onsets_and_remain_editable_without_retiming() {
    let mut s = Session::default();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Acoustic events"));
    let rate = s.sample_rate.hz();
    let mut samples = vec![0.0; 42_000];
    let expected = [3800, 17_200, 31_400];
    for &at in &expected {
        for i in 0..400 {
            samples[at + i] = (i as f32 * 0.73).sin() * 0.7 * (1.0 - i as f32 / 400.0);
        }
    }
    let source = io::add_source(
        &mut s,
        "Generated transient pattern",
        craft_audio::AudioBuffer { sample_rate: rate, channels: vec![samples] },
        None,
        FileFormat::Wav,
    );
    let original = Clip::audio(s.new_clip_id(), "Pattern", source, 2200, 20_000, 34_000);
    let id = original.id;
    place_clip(&mut s, track, original.clone());
    let mut e = Engine::new(s);
    e.execute("track.view", &json!({"track":track,"view":"elastic_analysis"})).unwrap();
    let before = e.session_arc();
    let pcm = soundcraft_mix::render_range(&before, original.range(), 1000);
    let command = json!({"clip":id});
    assert_eq!(e.execute("clip.elastic_events", &command).unwrap()["events"], json!(null));
    assert_eq!(e.execute("clip.analyze_elastic_events", &command).unwrap()["count"], 3);
    let stored = e.session_arc();
    let markers = elastic_events(&stored, &original).unwrap();
    for (marker, expected) in markers.iter().zip(expected) {
        assert!(marker.source.abs_diff(expected as i64) < 96, "{}, expected {expected}", marker.source);
        assert_eq!(marker.at, original.start + marker.source - 2200);
    }
    e.execute("clip.edit_elastic_event", &json!({"clip": id, "source":markers[0].source, "at": 24_000})).unwrap();
    e.execute("clip.edit_elastic_event", &json!({"clip": id, "source":markers[1].source})).unwrap();
    let current = elastic_events(e.session(), &original).unwrap();
    assert_eq!(current.len(), 2);
    assert_eq!((current[0].source, current[0].at), (6200, 24_000));
    assert_eq!(current[1].source, markers[2].source);
    assert_eq!(e.session().find_clip(id), before.find_clip(id));
    assert_eq!(e.session().sources, before.sources);
    assert!(soundcraft_mix::render_range(e.session(), original.range(), 1000) == pcm);
    let (bytes, _) = io::session_bundle(e.session()).unwrap();
    let mut reopened = Engine::default();
    io::open_session_bytes(&mut reopened, "Analysis markers", &bytes).unwrap();
    assert_eq!(reopened.execute("clip.elastic_events", &command).unwrap(), e.execute("clip.elastic_events", &command).unwrap());
    assert!(e.undo());
    assert!(e.undo());
    assert_eq!(e.session(), stored.as_ref());
}
