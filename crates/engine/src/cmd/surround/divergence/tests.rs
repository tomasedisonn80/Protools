use super::*;
use soundcraft_model::{Clip, FileFormat, Speaker};
use soundcraft_time::Range;

#[test]
fn front_rear_and_depth_divergence_change_distinct_speaker_powers() {
    let mut engine = Engine::default();
    engine.execute("setup.main_format", &json!({"format":"5.1"})).unwrap();
    engine.execute("track.new", &json!({"name":"Room signal","format":"mono"})).unwrap();
    let track = engine.session().track_by_name("Room signal").unwrap().id;
    let session = engine.session_mut();
    let signal = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 1024]] };
    let source = crate::io::add_source(session, "Room signal", signal, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Room signal", source, 0, 0, 1024);
    session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
    let measure = |engine: &Engine| {
        let session = engine.session();
        let audio = soundcraft_mix::render_range(session, Range::new(0, 1024), 128);
        session
            .main_format()
            .speakers()
            .iter()
            .copied()
            .zip(audio.into_iter().map(|channel| channel[200]))
            .collect::<std::collections::HashMap<_, _>>()
    };

    engine.execute("mix.surround_pan", &json!({"track":track,"x":-1.0,"y":1.0})).unwrap();
    let original = measure(&engine);
    assert!(original[&Speaker::L] > 0.24);
    engine.execute(ID, &json!({"track":track,"front":1.0})).unwrap();
    let wide_front = measure(&engine);
    assert!(wide_front[&Speaker::R] > 0.1 && wide_front[&Speaker::C] > 0.1 && wide_front[&Speaker::L] < original[&Speaker::L]);
    assert_eq!(wide_front[&Speaker::Ls], original[&Speaker::Ls]);
    assert_eq!(wide_front[&Speaker::Rs], original[&Speaker::Rs]);

    engine.execute("mix.surround_pan", &json!({"track":track,"x":-1.0,"y":-1.0})).unwrap();
    let rear_source = measure(&engine);
    engine.execute(ID, &json!({"track":track,"rear":1.0})).unwrap();
    let wide_rear = measure(&engine);
    assert!(wide_rear[&Speaker::Rs] > rear_source[&Speaker::Rs] + 0.05);
    assert_eq!(wide_rear[&Speaker::R], rear_source[&Speaker::R]);

    engine.execute(ID, &json!({"track":track,"depth":1.0})).unwrap();
    let wide_depth = measure(&engine);
    let total_power: f32 = wide_depth.values().map(|v| v.powi(2)).sum();
    assert!(wide_depth[&Speaker::R] > 0.05 && wide_depth[&Speaker::Ls] < wide_rear[&Speaker::Ls]);
    assert!((total_power - 0.25f32.powi(2)).abs() < 1e-6);
    assert_eq!(wide_depth[&Speaker::Lfe], 0.0);
    assert!(engine.execute(ID, &json!({"track":track,"front":0.0,"rear":2.0})).is_err());
    assert_eq!(measure(&engine), wide_depth);

    let (bytes, _) = crate::io::session_bundle(engine.session()).unwrap();
    let mut reopened = Engine::default();
    crate::io::open_session_bytes(&mut reopened, "Spread.scraftz", &bytes).unwrap();
    assert_eq!(SurroundDivergence::read(&reopened.session().edit, track), SurroundDivergence { front: 1.0, rear: 1.0, depth: 1.0 });
    assert_eq!(measure(&reopened), wide_depth);
}
