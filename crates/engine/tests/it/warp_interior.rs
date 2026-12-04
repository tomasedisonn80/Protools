use serde_json::json;
use soundcraft_engine::{Engine, cmd::warp_map, edit::place_clip, io};
use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};

#[test]
fn interior_warp_moves_the_selected_transient_between_fixed_pcm_boundaries() {
    let mut s = Session::default();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Interior warp"));
    let offset = 800;
    let mut pcm = vec![0.0; 10_000];
    for (sample, peak) in [(250, 0.15), (900, 0.2), (1400, 0.3), (3300, 0.95), (5000, 0.45), (5700, 0.25), (6450, 0.1)] {
        pcm[offset + sample] = peak;
    }
    let audio = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![pcm] };
    let source = io::add_source(&mut s, "Original impulses", audio, None, FileFormat::Wav);
    let clip = Clip::audio(s.new_clip_id(), "Interior impulses", source, offset as i64, 2000, 7200);
    let id = clip.id;
    place_clip(&mut s, track, clip.clone());
    let mut e = Engine::new(s);
    e.execute("track.elastic", &json!({"track":track, "algorithm":"varispeed"})).unwrap();
    e.execute("clip.warp_anchors", &json!({"clip":id, "anchors":[900,3300,5700]})).unwrap();
    let before = e.session_arc();
    let read = |s: &Session| soundcraft_mix::render_clips(s, track, clip.range()).remove(0);
    let original = read(&before);
    assert!(e.execute("clip.warp_interior", &json!({"clip":id,"source":3300,"target":clip.start+5700})).is_err());
    assert_eq!(e.session(), before.as_ref());

    e.execute("clip.warp_interior", &json!({"clip":id, "source":3300, "target":clip.start+3900})).unwrap();
    let s = e.session();
    let edited = s.find_clip(id).unwrap().1;
    assert_eq!(edited.range(), clip.range());
    assert_eq!((edited.fade_in, edited.fade_out), (clip.fade_in, clip.fade_out));
    let map = warp_map(s, edited).unwrap();
    assert_eq!(map.anchors.iter().map(|pin| (pin.source, pin.target)).collect::<Vec<_>>(), [(900, 2900), (3300, 5900), (5700, 7700)]);
    assert!(map.timing_edited);
    let changed = read(s);
    assert_eq!(&changed[..=900], &original[..=900]);
    assert_eq!(&changed[5700..], &original[5700..]);
    for (sample, peak) in [(1525, 0.3), (3900, 0.95), (5175, 0.45)] {
        assert!((changed[sample] - peak).abs() < 0.00001, "{sample} {}", changed[sample]);
    }
    assert_eq!(changed[3300], 0.0);
    let (bytes, _) = io::session_bundle(s).unwrap();
    let mut reopened = Engine::default();
    io::open_session_bytes(&mut reopened, "Interior Warp", &bytes).unwrap();
    assert_eq!(read(reopened.session()), changed);
    assert!(e.undo());
    assert_eq!(e.session(), before.as_ref());
}
