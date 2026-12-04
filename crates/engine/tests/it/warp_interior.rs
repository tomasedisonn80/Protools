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

#[test]
fn promoting_one_source_event_keeps_analysis_markers_separate_when_the_anchor_is_warped() {
    use soundcraft_engine::cmd::elastic_events;

    let mut s = Session::default();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Promote one event"));
    let mut pcm = vec![0.0; 26_000];
    for at in [4200, 12_500, 20_000] {
        for i in 0..400 {
            pcm[at + i] = (i as f32 * 0.73).sin() * 0.7 * (1.0 - i as f32 / 400.0);
        }
    }
    let audio = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![pcm] };
    let source = io::add_source(&mut s, "Generated attacks", audio, None, FileFormat::Wav);
    let clip = Clip::audio(s.new_clip_id(), "Original attacks", source, 500, 4000, 24_000);
    let id = clip.id;
    place_clip(&mut s, track, clip.clone());
    let mut e = Engine::new(s);
    e.execute("track.elastic", &json!({"track":track,"algorithm":"varispeed"})).unwrap();
    e.execute("clip.analyze_elastic_events", &json!({"clip":id})).unwrap();
    e.execute("clip.edit_elastic_event", &json!({"clip":id,"at":9000})).unwrap();
    let markers = elastic_events(e.session(), &clip).unwrap();
    assert_eq!(markers.len(), 4);
    assert!(markers[1].confidence.is_none());
    let chosen = markers[2];
    assert!(chosen.source.abs_diff(12_500) < 96);
    assert!(warp_map(e.session(), &clip).unwrap().anchors.is_empty());
    e.execute("clip.warp_anchors", &json!({"clip":id,"anchors":[6000,15_000]})).unwrap();
    let before = e.session_arc();
    let read = |s: &Session| soundcraft_mix::render_clips(s, track, clip.range()).remove(0);
    let pcm = read(&before);
    e.execute("clip.promote_elastic_event", &json!({"clip":id,"source":chosen.source})).unwrap();
    let promoted = e.session_arc();
    let map = warp_map(&promoted, &clip).unwrap();
    assert_eq!(map.anchors.iter().map(|pin| pin.source).collect::<Vec<_>>(), [6000, chosen.source - 500, 15_000]);
    assert_eq!(map.anchors[1].target, chosen.at);
    assert_eq!(read(&promoted), pcm);
    assert_eq!(promoted.find_clip(id), before.find_clip(id));

    let target = chosen.at + 1800;
    e.execute("clip.warp_interior", &json!({"clip":id,"source":chosen.source-500,"target":target})).unwrap();
    let current = e.session().find_clip(id).unwrap().1;
    let moved = elastic_events(e.session(), current).unwrap();
    for index in [0, 1, 3] {
        assert_eq!((moved[index].source, moved[index].at), (markers[index].source, markers[index].at));
    }
    assert_eq!((moved[2].source, moved[2].at), (chosen.source, target));
    let changed = read(e.session());
    let moved_at = (target - clip.start) as usize;
    assert!(changed[moved_at..moved_at + 100].iter().any(|sample| sample.abs() > 0.5));
    let prior_at = (chosen.at - clip.start) as usize;
    assert!(changed[prior_at..prior_at + 100].iter().all(|sample| sample.abs() < 0.000001));
    let (bytes, _) = io::session_bundle(e.session()).unwrap();
    let mut reopened = Engine::default();
    io::open_session_bytes(&mut reopened, "Reopened promoted anchor", &bytes).unwrap();
    let reopened_clip = reopened.session().find_clip(id).unwrap().1;
    assert_eq!(elastic_events(reopened.session(), reopened_clip).unwrap()[2].at, target);
    assert_eq!(read(reopened.session()), changed);
    assert!(e.undo());
    assert_eq!(e.session(), promoted.as_ref());
    assert!(e.undo());
    assert_eq!(e.session(), before.as_ref());
}

#[test]
fn selected_range_warp_pins_its_implicit_boundaries_and_preserves_pcm_outside() {
    let mut s = Session::default();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Range warp"));
    let mut pcm = vec![0.0; 10_000];
    for (sample, peak) in [(500, 0.3), (1900, 0.4), (3300, 0.9), (4700, 0.6), (7000, 0.2)] {
        pcm[sample] = peak;
    }
    let audio = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![pcm] };
    let source = io::add_source(&mut s, "Range Warp impulses", audio, None, FileFormat::Wav);
    let clip = Clip::audio(s.new_clip_id(), "Range Warp", source, 0, 1000, 8000);
    let id = clip.id;
    place_clip(&mut s, track, clip.clone());
    let mut e = Engine::new(s);
    e.execute("clip.warp_anchors", &json!({"clip":id,"anchors":[3300]})).unwrap();
    e.execute("edit.select", &json!({"track":track,"start":2400,"end":7200})).unwrap();
    let before = e.session_arc();
    let read = |s: &Session| soundcraft_mix::render_clips(s, track, clip.range()).remove(0);
    let original = read(&before);
    assert!(e.execute("clip.warp_selection", &json!({"clip":id,"source":3300,"target":7200})).is_err());
    assert_eq!(e.session(), before.as_ref());

    e.execute("clip.warp_selection", &json!({"clip":id,"source":3300,"target":5000})).unwrap();
    let s = e.session();
    let current = s.find_clip(id).unwrap().1;
    let map = warp_map(s, current).unwrap();
    assert_eq!(map.anchors.iter().map(|pin| (pin.source, pin.target)).collect::<Vec<_>>(), [(1400, 2400), (3300, 5000), (6200, 7200)]);
    assert_eq!(current.range(), clip.range());
    assert_eq!(s.edit.selection, before.edit.selection);
    let changed = read(s);
    assert_eq!(&changed[..=1400], &original[..=1400]);
    assert_eq!(&changed[6200..], &original[6200..]);
    assert_eq!(changed[4000], 0.9);
    assert_eq!(changed[3300], 0.0);
    let (bytes, _) = io::session_bundle(s).unwrap();
    let mut reopened = Engine::default();
    io::open_session_bytes(&mut reopened, "Bounded Warp", &bytes).unwrap();
    let reopened_clip = reopened.session().find_clip(id).unwrap().1;
    assert_eq!(warp_map(reopened.session(), reopened_clip).unwrap().anchors[0].target, 2400);
    assert_eq!(read(reopened.session()), changed);
    assert!(e.undo());
    assert_eq!(e.session(), before.as_ref());
}

#[test]
fn a_tempo_following_warp_renders_source_beats_across_an_internal_conductor_change() {
    use soundcraft_time::TICKS_PER_QUARTER;

    let mut s = Session::default();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Musical warp"));
    let mut pcm = vec![0.0; 96_000];
    for (sample, peak) in [(0, 0.25), (24_000, 0.65), (30_000, 0.2), (42_000, 0.3), (48_000, 0.8), (72_000, 0.95)] {
        pcm[sample] = peak;
    }
    let audio = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![pcm] };
    let source = io::add_source(&mut s, "Original source beats", audio, None, FileFormat::Wav);
    let clip = Clip::audio(s.new_clip_id(), "Source beats", source, 0, 24_000, 96_000);
    let id = clip.id;
    place_clip(&mut s, track, clip.clone());
    let mut e = Engine::new(s);
    e.execute("track.timebase", &json!({"track":track,"ticks":true})).unwrap();
    e.execute("track.elastic", &json!({"track":track,"algorithm":"varispeed"})).unwrap();
    e.execute("clip.warp_anchors", &json!({"clip":id,"anchors":[24_000,48_000,72_000]})).unwrap();
    e.execute("clip.follow_session_tempo", &json!({"clip":id,"enabled":true})).unwrap();
    let before = e.session_arc();
    assert_eq!(before.find_clip(id).unwrap().1, &clip);
    let bpm_change = 60_000;
    e.execute("event.tempo", &json!({"at":bpm_change,"bpm":60.0})).unwrap();

    let s = e.session();
    let current = s.find_clip(id).unwrap().1;
    let map = warp_map(s, current).unwrap();
    assert!(map.follows_session_tempo);
    assert_eq!((current.start, current.end()), (24_000, 180_000));
    let expected = [(24_000, 48_000), (36_000, bpm_change), (48_000, 84_000), (72_000, 132_000)];
    assert_eq!(map.anchors.iter().map(|pin| (pin.source, pin.target)).collect::<Vec<_>>(), expected);
    for (beat, sample) in [(2, 48_000), (3, 84_000), (4, 132_000)] {
        assert_eq!(s.tempo.tick_to_samples(beat * TICKS_PER_QUARTER, s.sample_rate), sample);
    }
    let read = |s: &Session| soundcraft_mix::render_clips(s, track, soundcraft_time::Range::new(0, 180_000)).remove(0);
    let changed = read(s);
    for (sample, peak) in [(24_000, 0.25), (48_000, 0.65), (54_000, 0.2), (72_000, 0.3), (84_000, 0.8), (132_000, 0.95)] {
        assert_eq!(changed[sample], peak, "event at {sample}");
    }
    assert_eq!(changed[96_000], 0.0);
    let (bytes, _) = io::session_bundle(s).unwrap();
    let mut reopened = Engine::default();
    io::open_session_bytes(&mut reopened, "Musical warp", &bytes).unwrap();
    assert_eq!(read(reopened.session()), changed);
    reopened.execute("event.tempo", &json!({"at":bpm_change,"bpm":120.0})).unwrap();
    assert_eq!(read(reopened.session()), read(&before));
    assert!(e.undo());
    assert_eq!(e.session(), before.as_ref());
}
