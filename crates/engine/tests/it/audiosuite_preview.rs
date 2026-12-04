use craft_audio::AudioBuffer;
use serde_json::json;
use soundcraft_engine::{Engine, TransportRequest, edit, io};
use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};

#[test]
fn offline_effect_audition_is_a_transport_request_without_a_session_edit() {
    let mut session = Session::default();
    let rate = session.sample_rate.hz();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Audition test"));
    // Original synthetic audio with different channel values and a trimmed, gain-adjusted edit.
    let source_audio = vec![vec![0.4; 640], vec![0.2; 640]];
    let source = io::add_source(&mut session, "Generated stereo", AudioBuffer { sample_rate: rate, channels: source_audio }, None, FileFormat::Wav);
    let mut clip = Clip::audio(session.new_clip_id(), "Selected", source, 40, 1_500, 400);
    clip.gain_db = -6.0;
    let id = clip.id;
    edit::place_clip(&mut session, track, clip);
    let mut engine = Engine::new(session);
    engine.execute("edit.select", &json!({"clips": [id.0]})).unwrap();
    let before = engine.session_arc();
    let undo = engine.undo_history().len();
    let dry = soundcraft_mix::render_clips(engine.session(), track, before.find_clip(id).unwrap().1.range());
    engine.execute("audiosuite.preview", &json!({"process": "invert"})).unwrap();
    let [TransportRequest::OfflinePreview(audition)] = engine.transport_requests.as_slice() else {
        panic!("expected one audition request");
    };
    assert_eq!(audition.processed.sample_rate, rate);
    assert_eq!(audition.processed.frames(), dry[0].len());
    assert_eq!(audition.dry.channels, dry);
    for (wet, dry) in audition.processed.channels.iter().flatten().zip(dry.iter().flatten()) {
        assert!((wet + dry).abs() < 1e-6);
    }
    assert!(!audition.bypass);
    engine.transport_requests.clear();
    for bypass in [true, false] {
        engine.execute("audiosuite.preview_bypass", &json!({"value": bypass})).unwrap();
    }
    assert_eq!(engine.transport_requests, [TransportRequest::OfflinePreviewBypass(true), TransportRequest::OfflinePreviewBypass(false)]);
    engine.transport_requests.clear();
    engine.execute("audiosuite.stop_preview", &json!({})).unwrap();
    assert_eq!(engine.transport_requests, [TransportRequest::StopOfflinePreview]);
    assert_eq!(engine.undo_history().len(), undo);
    assert!(std::sync::Arc::ptr_eq(&engine.session_arc(), &before));
}

#[test]
fn reverse_offline_delay_places_the_echo_before_the_unchanged_source_impulse() {
    let mut session = Session::default();
    let rate = session.sample_rate.hz();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Delay test"));
    let impulse = rate as usize / 8;
    let delay = rate as usize / 20;
    let mut signal = vec![vec![0.0; impulse * 2]; 2];
    signal[0][impulse] = 0.8;
    signal[1][impulse] = -0.4;
    let source =
        io::add_source(&mut session, "Generated impulses", AudioBuffer { sample_rate: rate, channels: signal.clone() }, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Impulse", source, 0, 1_500, signal[0].len() as i64);
    let id = clip.id;
    edit::place_clip(&mut session, track, clip.clone());
    session.edit.selected_clips = vec![id];
    let mut engine = Engine::new(session);
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-reverse-delay").unwrap();
    let document = dir.join("Reverse Delay.scraft");
    io::save_session(&mut engine, document.to_str().unwrap()).unwrap();
    let path = io::stored_path(&engine.session().source(source).unwrap().path, &document).unwrap();
    let source_bytes = std::fs::read(&path).unwrap();
    let before = engine.session_arc();
    let undo = engine.undo_history().len();
    let mut options = json!({"process": "mod_delay", "params": {"time": 50.0, "feedback": 0.0, "mix": 50.0}});
    engine.execute("audiosuite.process", &options).unwrap();
    let printed = engine.session().find_clip(id).unwrap().1.source().unwrap();
    let forward = &engine.session().pool.get(printed).unwrap().buffer.channels[0];
    assert!(forward[impulse + delay].abs() > 0.3);
    assert!(forward[..impulse].iter().all(|sample| sample.abs() < 1e-6));
    assert!(engine.undo());

    options["reverse_effect"] = json!(true);
    let invalid = json!({"process": "invert", "reverse_effect": true});
    assert!(engine.execute("audiosuite.process", &invalid).unwrap_err().to_string().contains("delay or reverb"));
    assert_eq!(engine.session(), before.as_ref());
    engine.execute("audiosuite.preview", &options).unwrap();
    let [TransportRequest::OfflinePreview(preview)] = engine.transport_requests.as_slice() else { panic!("expected an audition") };
    let audition = preview.processed.channels.clone();
    assert_eq!(preview.dry.channels, signal);
    engine.execute("audiosuite.process", &options).unwrap();
    let printed = engine.session().find_clip(id).unwrap().1;
    assert_eq!(printed.range(), clip.range());
    let wet = &engine.session().pool.get(printed.source().unwrap()).unwrap().buffer.channels;
    assert_eq!(*wet, audition);
    assert!(wet[0][impulse - delay] > 0.3 && wet[1][impulse - delay] < -0.15);
    assert!((wet[0][impulse] - 0.4).abs() < 1e-6);
    assert!(wet[0][impulse + 1..].iter().all(|sample| sample.abs() < 1e-6));
    assert_eq!(engine.session().pool.get(source).unwrap().buffer.channels, signal);
    assert_eq!(std::fs::read(path).unwrap(), source_bytes);
    assert_eq!(engine.undo_history().len(), undo + 1);
    assert!(engine.undo());
    assert_eq!(engine.session(), before.as_ref());
    std::fs::remove_dir_all(dir).unwrap();
}
