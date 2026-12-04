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
