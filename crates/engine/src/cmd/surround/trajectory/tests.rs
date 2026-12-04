use super::*;
use soundcraft_model::{Clip, FileFormat, Speaker};
use soundcraft_time::Range;

#[test]
fn the_surround_path_interpolates_independent_endpoints_and_can_pick_only_two_speakers() {
    let mut engine = Engine::default();
    engine.execute("setup.main_format", &json!({"format":"7.1"})).unwrap();
    engine.execute("track.new", &json!({"name":"Traveling signal","format":"mono"})).unwrap();
    let track = engine.session().track_by_name("Traveling signal").unwrap().id;
    let session = engine.session_mut();
    let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 1024]] };
    let source = crate::io::add_source(session, "Traveling signal", audio, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Traveling signal", source, 0, 0, 1024);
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
    let mut expected = Vec::new();
    for (x, y) in [(-1.0, 1.0), (0.0, 0.0), (1.0, -1.0)] {
        engine.execute("mix.surround_pan", &json!({"track":track,"x":x,"y":y})).unwrap();
        expected.push(measure(&engine));
    }
    engine.execute(ID, &json!({"track":track,"mode":"interpolate","front":-1.0,"rear":1.0})).unwrap();
    for (y, expected) in [1.0, 0.0, -1.0].into_iter().zip(expected) {
        engine.execute("mix.surround_pan", &json!({"track":track,"x":0.7,"y":y})).unwrap();
        assert_eq!(measure(&engine), expected, "y={y}");
    }
    engine.execute(ID, &json!({"track":track,"mode":"discrete"})).unwrap();
    for (y, shares) in [(1.0, [1.0, 0.0]), (0.0, [0.5, 0.5]), (-1.0, [0.0, 1.0])] {
        engine.execute("mix.surround_pan", &json!({"track":track,"y":y})).unwrap();
        let measured = measure(&engine);
        let [front, rear] = shares.map(f32::sqrt);
        assert!((measured[&Speaker::L] - 0.25 * front).abs() < 1e-6);
        assert!((measured[&Speaker::Rrs] - 0.25 * rear).abs() < 1e-6);
        assert!(measured.iter().all(|(speaker, gain)| matches!(speaker, Speaker::L | Speaker::Rrs) || *gain == 0.0));
    }
    let (bytes, _) = crate::io::session_bundle(engine.session()).unwrap();
    let mut reopened = Engine::default();
    crate::io::open_session_bytes(&mut reopened, "Travel.scraftz", &bytes).unwrap();
    assert_eq!(measure(&reopened), measure(&engine));
    assert_eq!(SurroundPath::read(&reopened.session().edit, track), SurroundPath { mode: Mode::Discrete, front: -1.0, rear: 1.0 });
}
