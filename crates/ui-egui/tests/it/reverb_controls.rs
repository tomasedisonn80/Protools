use craft_audio::{AudioBuffer, EncodeFormat, EncodeOptions};
use egui::{accesskit::Role, vec2};
use egui_kittest::{Harness, kittest::Queryable as _};
use serde_json::{Value, json};
use soundcraft_engine::Engine;
use soundcraft_mix::MixEngine;
use soundcraft_model::{Session, TrackId};
use soundcraft_ui_egui::{Services, SoundApp};
use std::path::Path;

fn reverb(root: &Path, samples: Vec<f32>, params: Value) -> (Harness<'static, SoundApp>, TrackId) {
    let audio = root.join("Original reverb probe.wav");
    let input = AudioBuffer { sample_rate: 48_000, channels: vec![samples] };
    std::fs::write(&audio, craft_audio::encode(&input, &EncodeOptions::new(EncodeFormat::Wav)).unwrap()).unwrap();
    let mut engine = Engine::default();
    engine.execute("track.new", &json!({"kind":"audio","format":"mono","name":"Reverb Probe"})).unwrap();
    let track = engine.session().track_by_name("Reverb Probe").unwrap().id;
    engine.execute("file.import_audio", &json!({"track":track,"path":audio,"at":0})).unwrap();
    engine.execute("mix.insert", &json!({"track":track,"slot":0,"plugin":"room_reverb","params":params})).unwrap();
    let mut app = SoundApp::new(engine, None, Services::default());
    app.ui.plugin_windows.push((track, 0));
    let mut harness =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(6);
    (harness, track)
}

fn slider(harness: &mut Harness<'_, SoundApp>, name: &str, value: f64) {
    harness.get_by_role_and_label(Role::Slider, name).scroll_to_me();
    harness.run_steps(4);
    harness.get_by_role_and_label(Role::Slider, name).set_value_accesskit(value);
    harness.run_steps(2);
}

fn render(session: &Session, frames: usize, block: usize) -> Vec<f32> {
    let mut mix = MixEngine::new(48_000.0, block);
    let mut pcm = Vec::with_capacity(frames);
    let mut output = vec![vec![0.0; block]; 2];
    let mut position = 0;
    while position < frames {
        let count = block.min(frames - position);
        mix.render(session, position as i64, count, &mut output);
        pcm.extend_from_slice(&output[0][..count]);
        position += count;
    }
    pcm
}

fn rms(pcm: &[f32]) -> f32 {
    (pcm.iter().map(|x| x * x).sum::<f32>() / pcm.len() as f32).sqrt()
}

#[test]
fn room_reverb_decay_dynamics_follows_threshold_and_ratio_of_original_bursts() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-reverb-dynamics").unwrap();
    let mut input = vec![0.0; 210_000];
    for (start, gain) in [(24_000, 0.035), (168_000, 0.8)] {
        for (i, x) in input[start..start + 1024].iter_mut().enumerate() {
            let t = i as f32 / 48_000.0;
            *x = gain * ((std::f32::consts::TAU * 350.0 * t).sin() + (std::f32::consts::TAU * 711.0 * t).sin()) * 0.5;
        }
    }
    let (mut harness, track) = reverb(&root, input, json!({"mix":100,"pre_delay":0,"decay":1.5,"early_reflections":0}));
    let control = render(harness.state().engine.session(), 210_000, 257);

    slider(&mut harness, "Decay Ratio", 4.0);
    let path = root.join("Reverb dynamics.scraft");
    harness.state_mut().engine.execute("session.save_as", &json!({"path":path})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path":path})).unwrap();
    let settings = &reopened.session().track(track).unwrap().mixer.inserts[0].as_ref().unwrap().params;
    assert!((settings["decay_ratio"] - 4.0).abs() < 0.001);

    let slope = |pcm: &[f32], burst: usize| rms(&pcm[burst + 17_000..burst + 25_000]) / rms(&pcm[burst + 4_500..burst + 8_500]);
    let quiet = slope(&control, 24_000);
    let loud = slope(&control, 168_000);
    assert!(quiet > 0.05 && loud > 0.05);
    for block in [127, 997] {
        let shaped = render(reopened.session(), 210_000, block);
        assert!((slope(&shaped, 24_000) - quiet).abs() < 0.002);
        assert!(slope(&shaped, 168_000) < loud * 0.2);
    }
    slider(&mut harness, "Decay Threshold", -48.0);
    let low_threshold = render(harness.state().engine.session(), 210_000, 257);
    assert!(slope(&low_threshold, 24_000) < quiet * 0.4);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn reverb_wet_eq_shapes_reflections_and_tail_without_treating_the_dry_signal() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-reverb-wet-eq").unwrap();
    let mut impulse = vec![0.0; 146_000];
    impulse[24_000] = 0.8;
    let (mut harness, track) = reverb(&root, impulse, json!({"mix":100,"pre_delay":0,"decay":1.45,"early_reflections":100,"late_tail":0}));
    let tone = |pcm: &[f32], hz: f32| {
        let (a, b) = pcm.iter().enumerate().fold((0.0f32, 0.0f32), |(a, b), (frame, &value)| {
            let (s, c) = (std::f32::consts::TAU * hz * frame as f32 / 48_000.0).sin_cos();
            (a + s * value, b + c * value)
        });
        a.hypot(b)
    };
    let read = |harness: &Harness<'_, SoundApp>| render(harness.state().engine.session(), 146_000, 997);
    let eq_mode = |harness: &mut Harness<'_, SoundApp>, name: &str| {
        harness.get_by_role_and_label(Role::ComboBox, "Wet EQ").scroll_to_me();
        harness.run_steps(4);
        harness.get_by_role_and_label(Role::ComboBox, "Wet EQ").click();
        harness.run_steps(2);
        harness.get_by_label(name).click();
        harness.run_steps(2);
    };
    let set = |harness: &mut Harness<'_, SoundApp>, name, value| {
        harness.state_mut().engine.execute("mix.insert_param", &json!({"track":track,"slot":0,"param":name,"value":value})).unwrap();
    };
    let assert_mid_band = |flat: &[f32], shaped: &[f32]| {
        let flat_mid = tone(flat, 1000.0);
        let flat_high = tone(flat, 9000.0);
        assert!(flat_mid > 0.001 && flat_high > 0.001);
        let mid_ratio = tone(shaped, 1000.0) / flat_mid;
        let high_ratio = tone(shaped, 9000.0) / flat_high;
        assert!((3.8..4.2).contains(&mid_ratio), "mid gain ratio {mid_ratio}");
        assert!((0.9..1.15).contains(&high_ratio), "high gain ratio {high_ratio}");
    };

    let early_flat = read(&harness);
    slider(&mut harness, "Wet Mid Gain", 12.0);
    eq_mode(&mut harness, "EQ On");
    let early_shaped = read(&harness);
    assert_mid_band(&early_flat[24_000..32_000], &early_shaped[24_000..32_000]);

    set(&mut harness, "early_reflections", 0);
    set(&mut harness, "late_tail", 100);
    harness.run_steps(2);
    let late_shaped = read(&harness);
    eq_mode(&mut harness, "EQ Bypass");
    let late_flat = read(&harness);
    assert_mid_band(&late_flat[24_000..145_000], &late_shaped[24_000..145_000]);

    set(&mut harness, "mix", 0);
    harness.run_steps(2);
    let dry = read(&harness);
    eq_mode(&mut harness, "EQ On");
    let dry_with_eq = read(&harness);
    assert!(dry[24_000] > 0.4);
    assert_eq!(dry, dry_with_eq);
    std::fs::remove_dir_all(root).unwrap();
}
