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

#[test]
fn confidence_hides_weak_onsets_without_discarding_manual_markers_or_changing_audio() {
    let mut s = Session::default();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Confidence"));
    let mut samples = vec![0.0; 56_000];
    let mut noise = 0x1234_5678_u32;
    let expected = [(4800, 0.8), (19_200, 0.015), (35_700, 0.8)];
    for (at, peak) in expected {
        for i in 0..560 {
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            samples[at + i] = (noise as i32 as f32 / i32::MAX as f32) * peak * (1.0 - i as f32 / 560.0);
        }
    }
    let source = io::add_source(
        &mut s,
        "Strong and weak attacks",
        craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![samples] },
        None,
        FileFormat::Wav,
    );
    let clip = Clip::audio(s.new_clip_id(), "Confidence test", source, 0, 1000, 50_000);
    let id = clip.id;
    place_clip(&mut s, track, clip.clone());
    let mut e = Engine::new(s);
    let params = json!({"clip": id});
    e.execute("clip.analyze_elastic_events", &params).unwrap();
    let initial = elastic_events(e.session(), &clip).unwrap();
    assert_eq!(initial.len(), expected.len());
    for (event, (sample, _)) in initial.iter().zip(expected) {
        assert!(event.source.abs_diff(sample as i64) < 120);
    }
    let scores = initial.iter().map(|event| event.confidence.unwrap()).collect::<Vec<_>>();
    assert!(scores[0] > 0.6 && scores[1] < 0.6 && scores[2] > 0.6, "{scores:?}");
    e.execute("clip.edit_elastic_event", &json!({"clip": id, "at": 45_000})).unwrap();
    let before = e.session_arc();
    let pcm = soundcraft_mix::render_range(&before, clip.range(), 512);
    e.execute("clip.elastic_event_confidence", &json!({"clip": id, "threshold": 0.6})).unwrap();
    let filtered = elastic_events(e.session(), &clip).unwrap();
    assert_eq!(filtered.iter().map(|event| event.source).collect::<Vec<_>>(), [initial[0].source, initial[2].source, 44_000]);
    assert_eq!(filtered.last().unwrap().confidence, None);
    assert!(soundcraft_mix::render_range(e.session(), clip.range(), 512) == pcm);
    assert_eq!(e.session().sources, before.sources);
    let (bytes, _) = io::session_bundle(e.session()).unwrap();
    let mut reopened = Engine::default();
    io::open_session_bytes(&mut reopened, "Confidence reopened", &bytes).unwrap();
    assert_eq!(reopened.execute("clip.elastic_events", &params).unwrap(), e.execute("clip.elastic_events", &params).unwrap());
    assert!(e.undo());
    assert_eq!(e.session(), before.as_ref());
    assert_eq!(elastic_events(e.session(), &clip).unwrap().len(), 4);
}

#[test]
fn moving_one_analysis_event_preserves_neighbor_positions_and_rolls_back_a_collision() {
    let mut s = Session::default();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Move events"));
    let mut samples = vec![0.0; 44_000];
    for at in [7200, 31_200] {
        for i in 0..400 {
            samples[at + i] = (i as f32 * 0.73).sin() * 0.7 * (1.0 - i as f32 / 400.0);
        }
    }
    let audio = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![samples] };
    let source = io::add_source(&mut s, "Two attacks", audio, None, FileFormat::Wav);
    let mut clip = Clip::audio(s.new_clip_id(), "Two attacks", source, 2400, 13_000, 38_000);
    clip.stretch = 1.25;
    let id = clip.id;
    place_clip(&mut s, track, clip.clone());
    let mut e = Engine::new(s);
    e.execute("clip.analyze_elastic_events", &json!({"clip":id})).unwrap();
    let before = e.session_arc();
    let markers = elastic_events(&before, &clip).unwrap();
    assert_eq!(markers.len(), 2);
    let pcm = soundcraft_mix::render_range(&before, clip.range(), 243);
    assert!(e.execute("clip.edit_elastic_event", &json!({"clip":id,"source":markers[0].source,"at":markers[1].at})).is_err());
    assert_eq!(e.session(), before.as_ref());

    // Move to known original source sample 7216 (timeline sample 19020 with the current trim and ratio).
    e.execute("clip.edit_elastic_event", &json!({"clip":id,"source":markers[0].source,"at":19_020})).unwrap();
    let changed = elastic_events(e.session(), &clip).unwrap();
    assert_eq!((changed[0].source, changed[0].at), (7216, 19_020));
    assert_eq!(changed[0].confidence, markers[0].confidence);
    assert_eq!(changed[1].source, markers[1].source);
    assert_eq!(changed[1].at, markers[1].at);
    assert!(soundcraft_mix::render_range(e.session(), clip.range(), 244) == pcm);
    let (bytes, _) = io::session_bundle(e.session()).unwrap();
    let mut reopened = Engine::default();
    io::open_session_bytes(&mut reopened, "Corrected transient", &bytes).unwrap();
    assert_eq!(elastic_events(reopened.session(), &clip).unwrap()[0].source, 7216);
    assert!(e.undo());
    assert_eq!(e.session(), before.as_ref());
}

fn generated_analysis() -> (Engine, Clip) {
    let mut session = Session::default();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Analysis"));
    let mut samples = vec![0.0; 40_000];
    for at in [4800, 13_200, 25_600] {
        for i in 0..480 {
            samples[at + i] = (i as f32 * 0.73).sin() * 0.7 * (1.0 - i as f32 / 480.0);
        }
    }
    let audio = craft_audio::AudioBuffer { sample_rate: session.sample_rate.hz(), channels: vec![samples] };
    let source = io::add_source(&mut session, "Original attacks", audio, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Analysis fixture", source, 0, 1000, 39_000);
    place_clip(&mut session, track, clip.clone());
    let mut engine = Engine::new(session);
    assert_eq!(engine.execute("clip.analyze_elastic_events", &json!({"clip":clip.id})).unwrap()["count"], 3);
    (engine, clip)
}

#[test]
fn resetting_analysis_restores_source_events_and_default_sensitivity_without_touching_audio() {
    let (mut engine, clip) = generated_analysis();
    let original = elastic_events(engine.session(), &clip).unwrap();
    let before = engine.session_arc();
    let pcm = soundcraft_mix::render_range(&before, clip.range(), 512);
    engine.execute("clip.edit_elastic_event", &json!({"clip":clip.id,"source":original[1].source})).unwrap();
    engine.execute("clip.edit_elastic_event", &json!({"clip":clip.id,"at":31_234})).unwrap();
    engine.execute("clip.elastic_event_confidence", &json!({"clip":clip.id,"threshold":0.9})).unwrap();
    assert_ne!(elastic_events(engine.session(), &clip).unwrap().len(), original.len());

    engine.execute("clip.reset_elastic_analysis", &json!({"clip":clip.id})).unwrap();
    let reset = elastic_events(engine.session(), &clip).unwrap();
    assert_eq!(reset.iter().map(|event| event.source).collect::<Vec<_>>(), original.iter().map(|event| event.source).collect::<Vec<_>>());
    assert!(reset.iter().all(|event| event.confidence.is_some()), "manual markers are discarded");
    assert_eq!(engine.execute("clip.elastic_events", &json!({"clip":clip.id})).unwrap()["threshold"], 0.0);
    assert_eq!(engine.session().find_clip(clip.id), before.find_clip(clip.id));
    assert_eq!(engine.session().sources, before.sources);
    assert_eq!(soundcraft_mix::render_range(engine.session(), clip.range(), 512), pcm);
}

#[test]
fn manually_added_analysis_marker_reopens_without_becoming_a_warp_anchor() {
    let (mut engine, clip) = generated_analysis();
    let before = engine.session_arc();
    let pcm = soundcraft_mix::render_range(&before, clip.range(), 512);
    let warp = soundcraft_engine::cmd::elastic_ratio(&before, clip.id);
    engine.execute("clip.edit_elastic_event", &json!({"clip":clip.id,"at":31_234})).unwrap();
    let (bytes, _) = io::session_bundle(engine.session()).unwrap();
    let mut reopened = Engine::default();
    io::open_session_bytes(&mut reopened, "Manual marker", &bytes).unwrap();
    let markers = elastic_events(reopened.session(), &clip).unwrap();
    let manual = markers.iter().find(|point| point.at == 31_234).unwrap();
    assert_eq!(manual.source, 30_234);
    assert!(manual.confidence.is_none());
    assert_eq!(soundcraft_engine::cmd::elastic_ratio(reopened.session(), clip.id), warp);
    assert_eq!(reopened.session().find_clip(clip.id), before.find_clip(clip.id));
    assert_eq!(soundcraft_mix::render_range(reopened.session(), clip.range(), 512), pcm);
}

#[test]
fn false_transient_stays_suppressed_after_reopen_and_reanalysis() {
    let (mut engine, clip) = generated_analysis();
    let before = engine.session_arc();
    let markers = elastic_events(&before, &clip).unwrap();
    let false_source = markers[1].source;
    let pcm = soundcraft_mix::render_range(&before, clip.range(), 512);
    engine.execute("clip.edit_elastic_event", &json!({"clip":clip.id,"source":false_source})).unwrap();
    let (bytes, _) = io::session_bundle(engine.session()).unwrap();
    let mut reopened = Engine::default();
    io::open_session_bytes(&mut reopened, "Suppressed transient", &bytes).unwrap();
    let first = elastic_events(reopened.session(), &clip).unwrap();
    assert_eq!(first.iter().map(|m| m.source).collect::<Vec<_>>(), [markers[0].source, markers[2].source]);
    assert_eq!(reopened.execute("clip.analyze_elastic_events", &json!({"clip":clip.id})).unwrap()["count"], 2);
    let found = elastic_events(reopened.session(), &clip).unwrap();
    assert_eq!(found.iter().map(|m| m.source).collect::<Vec<_>>(), [markers[0].source, markers[2].source]);
    assert_eq!(soundcraft_mix::render_range(reopened.session(), clip.range(), 512), pcm);
    reopened.execute("clip.edit_elastic_event", &json!({"clip":clip.id,"at":false_source+clip.start})).unwrap();
    assert!(elastic_events(reopened.session(), &clip).unwrap().iter().any(|marker| marker.source == false_source));
}
