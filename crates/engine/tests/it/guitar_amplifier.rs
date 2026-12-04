use craft_audio::AudioBuffer;
use serde_json::json;
use soundcraft_engine::{Engine, edit, io};
use soundcraft_mix::render_range;
use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};
use soundcraft_time::{Range, SampleRate};
use std::f64::consts::TAU;

const FRAMES: i64 = 24_000;
const FUNDAMENTAL: f64 = 220.0;

fn harmonic(samples: &[f32], frequency: f64) -> f64 {
    let (sin, cos) = samples.iter().enumerate().fold((0.0, 0.0), |(sin, cos), (index, value)| {
        let (s, c) = (index as f64 * frequency * TAU / 48_000.0).sin_cos();
        (sin + f64::from(*value) * s, cos + f64::from(*value) * c)
    });
    2.0 * sin.hypot(cos) / samples.len() as f64
}

fn ratio_of_third_harmonic(samples: &[f32]) -> f64 {
    let sustain = &samples[7200..19_200];
    harmonic(sustain, 3.0 * FUNDAMENTAL) / harmonic(sustain, FUNDAMENTAL)
}

#[test]
fn guitar_amplifier_changes_harmonics_and_recalls_all_controls() {
    // An original plucked-string test signal with a deliberately unexcited third harmonic.
    let mut session = Session::new("Amplifier measurements", SampleRate::HZ_48000);
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Direct Input"));
    let direct_input: Vec<f32> = (0..FRAMES)
        .map(|frame| {
            let t = frame as f64 / 48_000.0;
            let phase = t * TAU * FUNDAMENTAL;
            let pluck_envelope = (1.0 - (-900.0 * t).exp()) * (-2.0 * t).exp();
            (0.18 * pluck_envelope * (phase.sin() + 0.22 * (2.0 * phase + 0.2).sin() + 0.09 * (4.0 * phase).sin())) as f32
        })
        .collect();
    let input = io::add_source(
        &mut session,
        "Original synthetic guitar DI",
        AudioBuffer { sample_rate: 48_000, channels: vec![direct_input] },
        None,
        FileFormat::Wav,
    );
    let clip = Clip::audio(session.new_clip_id(), "Original synthetic guitar DI", input, 0, 0, FRAMES);
    edit::place_clip(&mut session, track, clip);

    let range = Range::new(0, FRAMES);
    let mut engine = Engine::new(session);
    let insert = json!({"track":track,"slot":0,"plugin":"guitar_amp","params":{"drive":-9,"output":0}});
    engine.execute("mix.insert", &insert).unwrap();
    let clean = render_range(engine.session(), range, 128);
    engine.execute("mix.insert_param", &json!({"track":track,"slot":0,"param":"drive","value":26})).unwrap();
    let driven = render_range(engine.session(), range, 128);
    let clean_ratio = ratio_of_third_harmonic(&clean[0]);
    let driven_ratio = ratio_of_third_harmonic(&driven[0]);
    println!("Third harmonic relative to the fundamental: clean {clean_ratio:.4}, driven {driven_ratio:.4}");
    assert!(clean_ratio < 0.02 && driven_ratio > clean_ratio * 8.0 && driven_ratio > 0.08);
    assert!(driven.iter().flatten().all(|value| value.is_finite() && value.abs() <= 1.0));

    let tone = json!({"drive":21,"bass":4,"mid":-6,"treble":5,"output":-10});
    engine.execute("mix.insert_params", &json!({"track":track,"slot":0,"params":tone})).unwrap();
    let shaped = render_range(engine.session(), range, 128);
    assert_ne!(shaped, driven);

    let directory = std::env::temp_dir().join(format!("soundcraft-guitar-amp-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("Amplifier.scraft");
    engine.execute("session.save_as", &json!({"path":path,"replace":true})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path":path})).unwrap();
    let reopened_insert = reopened.session().track(track).unwrap().mixer.inserts[0].as_ref().unwrap();
    assert_eq!(reopened_insert.plugin, "guitar_amp");
    for (param, value) in tone.as_object().unwrap() {
        assert_eq!(reopened_insert.params[param], value.as_f64().unwrap() as f32);
    }
    let restored = render_range(reopened.session(), range, 173);
    assert!(shaped.iter().flatten().zip(restored.iter().flatten()).all(|(before, after)| (before - after).abs() < 2e-5));
    std::fs::remove_dir_all(directory).unwrap();
}
