use craft_audio::{AudioBuffer, EncodeFormat, EncodeOptions};
use egui::{accesskit::Role, vec2};
use egui_kittest::{Harness, kittest::Queryable as _};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_time::Range;
use soundcraft_ui_egui::{Services, SoundApp};

const RATE: usize = 48_000;
const FRAMES: usize = 2 * RATE;
const FUNDAMENTAL: f64 = 110.0;

fn voiced_vowel() -> Vec<f32> {
    let bands = [(550.0, 125.0, 0.72), (1540.0, 155.0, 0.52), (2420.0, 180.0, 0.30)];
    let partials: Vec<_> = (1..=40)
        .map(|harmonic| {
            let frequency = harmonic as f64 * FUNDAMENTAL;
            let envelope = bands.iter().map(|&(center, width, gain)| gain * (-0.5 * ((frequency - center) / width).powi(2)).exp()).sum::<f64>();
            let level = 0.055 + envelope;
            (std::f64::consts::TAU * frequency / RATE as f64, level, harmonic as f64 * harmonic as f64 * 0.83)
        })
        .collect();
    let padding = RATE / 8;
    (0..FRAMES)
        .map(|frame| {
            let edge = frame.min(FRAMES - 1 - frame);
            let gate = (edge.saturating_sub(padding) as f64 / 480.0).min(1.0);
            let voiced = partials.iter().map(|&(phase_step, level, offset)| (phase_step * frame as f64 + offset).sin() * level).sum::<f64>();
            (gate * voiced * 0.12) as f32
        })
        .collect()
}

fn magnitude(pcm: &[f32], hz: f64) -> f64 {
    let angle = std::f64::consts::TAU * hz / RATE as f64;
    let (re, im) = pcm.iter().enumerate().fold((0.0, 0.0), |(re, im), (frame, &value)| {
        let (sine, cosine) = (angle * frame as f64).sin_cos();
        (re + cosine * f64::from(value), im + sine * f64::from(value))
    });
    re.hypot(im) * 2.0 / pcm.len() as f64
}

fn envelope_peak(pcm: &[f32], bands: std::ops::RangeInclusive<u32>) -> u32 {
    bands.max_by(|&left, &right| magnitude(pcm, f64::from(left) * FUNDAMENTAL).total_cmp(&magnitude(pcm, f64::from(right) * FUNDAMENTAL))).unwrap()
}

fn voiced_extent(pcm: &[f32]) -> (usize, usize) {
    let peak = pcm.iter().map(|sample| sample.abs()).fold(0.0f32, f32::max);
    let audible = |sample: &f32| sample.abs() > 0.15 * peak;
    (pcm.iter().position(audible).unwrap(), pcm.iter().rposition(audible).unwrap())
}

#[test]
fn formant_shift_moves_vowel_envelope_without_changing_fundamental_or_duration() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-formant-shift").unwrap();
    let audio = root.join("Original synthetic vowel.wav");
    let input = AudioBuffer { sample_rate: RATE as u32, channels: vec![voiced_vowel()] };
    std::fs::write(&audio, craft_audio::encode(&input, &EncodeOptions::new(EncodeFormat::Wav)).unwrap()).unwrap();
    let mut engine = Engine::default();
    engine.execute("track.new", &json!({"kind":"audio","format":"mono","name":"Vowel"})).unwrap();
    let track = engine.session().track_by_name("Vowel").unwrap().id;
    engine.execute("file.import_audio", &json!({"track":track,"path":audio,"at":0})).unwrap();
    engine.execute("mix.insert", &json!({"track":track,"slot":0,"plugin":"formant_shifter"})).unwrap();

    let mut app = SoundApp::new(engine, None, Services::default());
    app.ui.plugin_windows.push((track, 0));
    let mut harness =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1400.0, 900.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(6);
    let render = |engine: &Engine, block| soundcraft_mix::render_range(engine.session(), Range::new(0, FRAMES as i64), block).remove(0);
    let original = render(&harness.state().engine, 257);

    let control = "Formant Shift";
    harness.get_by_role_and_label(Role::Slider, control).scroll_to_me();
    harness.run_steps(4);
    harness.get_by_role_and_label(Role::Slider, control).set_value_accesskit(6.0);
    harness.run_steps(2);
    let saved = root.join("Vowel session.scraft");
    harness.state_mut().engine.execute("session.save_as", &json!({"path":saved})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path":saved})).unwrap();
    assert!((reopened.session().track(track).unwrap().mixer.inserts[0].as_ref().unwrap().params["formants"] - 6.0).abs() < 0.001);

    assert_eq!(original.len(), FRAMES);
    let measure = RATE / 2..3 * RATE / 2;
    let original_extent = voiced_extent(&original);
    let unshifted = &original[measure.clone()];
    assert_eq!(envelope_peak(unshifted, 3..=10), 5);
    assert_eq!(envelope_peak(unshifted, 11..=22), 14);
    for block in [127, 997] {
        let shifted = render(&reopened, block);
        assert_eq!(shifted.len(), FRAMES);
        let shifted_extent = voiced_extent(&shifted);
        assert!(shifted_extent.0.abs_diff(original_extent.0) < RATE / 100, "vowel onset");
        assert!(shifted_extent.1.abs_diff(original_extent.1) < RATE / 100, "vowel end");
        let shifted = &shifted[measure.clone()];
        let fundamental = magnitude(shifted, FUNDAMENTAL);
        assert!(fundamental > 0.001, "voiced fundamental magnitude {fundamental}");
        for hz in [106.0, 109.0, 111.0, 114.0, FUNDAMENTAL * 2.0f64.sqrt()] {
            assert!(magnitude(shifted, hz) < fundamental * 0.05, "nearby frequency {hz} Hz");
        }
        assert!((7..=8).contains(&envelope_peak(shifted, 3..=10)), "first envelope peak");
        assert!((18..=21).contains(&envelope_peak(shifted, 11..=22)), "second envelope peak");
    }
    std::fs::remove_dir_all(root).unwrap();
}
