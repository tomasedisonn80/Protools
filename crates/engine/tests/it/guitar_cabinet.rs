use craft_audio::AudioBuffer;
use serde_json::json;
use soundcraft_engine::{Engine, edit, io};
use soundcraft_mix::render_range;
use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};
use soundcraft_time::{Range, SampleRate};
use std::f64::consts::TAU;

const FRAMES: i64 = 24_000;
const FREQUENCIES: [f64; 3] = [30.0, 180.0, 9_000.0];

fn response(samples: &[f32]) -> [f64; 3] {
    let window = &samples[12_000..];
    FREQUENCIES.map(|hz| {
        let (sin, cos) = window.iter().enumerate().fold((0.0, 0.0), |(sin, cos), (index, value)| {
            let (s, c) = (index as f64 * hz * TAU / 48_000.0).sin_cos();
            (sin + f64::from(*value) * s, cos + f64::from(*value) * c)
        });
        2.0 * sin.hypot(cos) / window.len() as f64
    })
}

#[test]
fn cabinet_filters_a_standalone_signal_and_bypass_preserves_the_rest_of_the_chain() {
    let mut session = Session::new("Cabinet measurements", SampleRate::HZ_48000);
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Amplified Input"));
    // Generate an already saturated test signal so it requires no amp insert.
    let input: Vec<f32> = (0..FRAMES)
        .map(|frame| {
            let time = frame as f64 / 48_000.0;
            let tones: f64 = FREQUENCIES.iter().map(|frequency| (time * frequency * TAU).sin()).sum();
            (0.48 * (0.58 * tones).tanh()) as f32
        })
        .collect();
    let media = io::add_source(
        &mut session,
        "Original amplified test tones",
        AudioBuffer { sample_rate: 48_000, channels: vec![input] },
        None,
        FileFormat::Wav,
    );
    let clip = Clip::audio(session.new_clip_id(), "Original amplified test tones", media, 0, 0, FRAMES);
    edit::place_clip(&mut session, track, clip);

    let mut engine = Engine::new(session);
    let range = Range::new(0, FRAMES);
    engine.execute("mix.insert", &json!({"track":track,"slot":0,"plugin":"gain","params":{"gain":-3}})).unwrap();
    engine.execute("mix.insert", &json!({"track":track,"slot":2,"plugin":"invert"})).unwrap();
    let before = render_range(engine.session(), range, 128);
    engine.execute("mix.insert", &json!({"track":track,"slot":1,"plugin":"guitar_cabinet"})).unwrap();
    let cabinet = render_range(engine.session(), range, 128);
    let dry_levels = response(&before[0]);
    let cabinet_levels = response(&cabinet[0]);
    let [rumble, body, fizz] = std::array::from_fn(|band| cabinet_levels[band] / dry_levels[band]);
    println!("Cabinet voltage ratios: 30 Hz {rumble:.4}, 180 Hz {body:.4}, 9 kHz {fizz:.4}");
    assert!(rumble < 0.3 && body > 0.9 && fizz < 0.13);

    let settings = json!({"track":track,"slot":1,"param":"high_cut","value":2800});
    engine.execute("mix.insert_param", &settings).unwrap();
    let darker = render_range(engine.session(), range, 128);
    assert!(response(&darker[0])[2] < cabinet_levels[2] * 0.25);
    engine.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(render_range(engine.session(), range, 128), cabinet);

    engine.execute("mix.insert_bypass", &json!({"track":track,"slot":1,"value":true})).unwrap();
    assert_eq!(render_range(engine.session(), range, 128), before);
    engine.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(render_range(engine.session(), range, 128), cabinet);
}
