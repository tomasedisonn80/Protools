use craft_audio::{AudioBuffer, BitDepth, EncodeFormat, EncodeOptions};
use serde_json::json;
use soundcraft_engine::{Engine, edit, io};
use soundcraft_mix::render_range;
use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, SourceId, TrackKind};
use soundcraft_time::Range;

#[test]
fn convolution_reverb_routes_and_restores_a_stereo_impulse_response() {
    let dir = std::env::temp_dir().join(format!("soundcraft-convolution-dx072-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let response_path = dir.join("Generated reflections.wav");
    let session_path = dir.join("Project").join("Convolution.scraft");
    let mut session = Session::default();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Impulses"));
    let rate = session.sample_rate.hz();

    // Original synthetic input and response, with different signs, times and decays on each side.
    let mut impulse = vec![vec![0.0; 32]; 2];
    impulse[0][3] = 0.5;
    impulse[1][5] = 0.25;
    let audio = AudioBuffer { sample_rate: rate, channels: impulse };
    let input = io::add_source(&mut session, "Test impulses", audio, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Test impulses", input, 0, 0, 32);
    edit::place_clip(&mut session, track, clip);
    let mut response = vec![vec![0.0; 1537]; 2];
    response[0][11] = 0.6;
    response[0][719] = 0.24;
    response[0][1522] = 0.11;
    response[1][61] = -0.4;
    response[1][998] = -0.18;
    let opts = EncodeOptions::new(EncodeFormat::Wav).with_bit_depth(BitDepth::Int24);
    let bytes = craft_audio::encode(&AudioBuffer { sample_rate: rate, channels: response.clone() }, &opts).unwrap();
    std::fs::write(&response_path, bytes).unwrap();

    let mut engine = Engine::new(session);
    let range = Range::new(0, 2048);
    let dry = render_range(engine.session(), range, 97);
    engine.execute("mix.insert", &json!({"track": track.0, "slot": "a", "plugin": "convolution_reverb", "params": {"mix": 100}})).unwrap();
    let result = engine.execute("mix.convolution_load", &json!({"track": track.0, "slot": "a", "path": response_path.to_str().unwrap()})).unwrap();
    let response_id = SourceId(result["source"].as_u64().unwrap());
    let wet = render_range(engine.session(), range, 97);
    for (ch, original) in response.iter().enumerate() {
        let onset = dry[ch].iter().position(|sample| sample.abs() > 0.01).unwrap();
        for (index, sample) in wet[ch].iter().enumerate() {
            let expected = index.checked_sub(onset).and_then(|i| original.get(i)).unwrap_or(&0.0) * dry[ch][onset];
            assert!((*sample - expected).abs() < 2.0e-5, "channel {ch} sample {index}, saw {sample}, expected {expected}");
        }
    }

    engine.execute("session.save_as", &json!({"path": session_path.to_str().unwrap()})).unwrap();
    std::fs::remove_file(&response_path).unwrap();
    let mut reopened = Engine::default();
    let open = json!({"path": session_path.to_str().unwrap()});
    let recovered = reopened.execute("session.open", &open).unwrap();
    assert_eq!(recovered["missing"], json!([]));
    let restored = render_range(reopened.session(), range, 173);
    for (before, after) in wet.iter().flatten().zip(restored.iter().flatten()) {
        assert!((before - after).abs() < 2.0e-5);
    }

    let saved = reopened.session().source(response_id).unwrap();
    let response_copy = session_path.parent().unwrap().join(&saved.path);
    let response_name = response_copy.file_name().unwrap().to_string_lossy().into_owned();
    std::fs::remove_file(response_copy).unwrap();
    let missing = reopened.execute("session.open", &open).unwrap();
    assert!(missing["missing"].as_array().unwrap().iter().any(|name| name.as_str().unwrap().contains(&response_name)));
    let no_response = render_range(reopened.session(), range, 173);
    for (before, after) in dry.iter().flatten().zip(no_response.iter().flatten()) {
        assert!((before - after).abs() < 2.0e-5, "missing media keeps the insert dry");
    }
    std::fs::remove_dir_all(dir).unwrap();
}
