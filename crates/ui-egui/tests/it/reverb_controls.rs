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
