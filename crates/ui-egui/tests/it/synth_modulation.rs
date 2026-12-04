use egui::{accesskit::Role, vec2};
use egui_kittest::{Harness, kittest::Queryable as _};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_mix::{INSTRUMENT_SLOT, LiveMidi, MixEngine};
use soundcraft_model::{Session, TrackId};
use soundcraft_ui_egui::{Services, SoundApp};

fn synth() -> (Harness<'static, SoundApp>, TrackId) {
    let mut engine = Engine::default();
    engine.execute("track.new", &json!({"kind":"instrument","format":"stereo","name":"Original Synth"})).unwrap();
    let track = engine.session().track_by_name("Original Synth").unwrap().id;
    engine.execute("mix.instrument", &json!({"track":track,"plugin":"subtractive_synth"})).unwrap();
    for (param, value) in [
        ("osc1_wave", 2.0),
        ("osc_mix", 0.0),
        ("cutoff", 400.0),
        ("resonance", 0.0),
        ("amp_attack", 0.5),
        ("amp_sustain", 100.0),
        ("filter_env_amount", 0.0),
        ("filter_attack", 120.0),
        ("filter_sustain", 100.0),
    ] {
        engine.execute("mix.instrument_param", &json!({"track":track,"param":param,"value":value})).unwrap();
    }
    engine.execute("mix.record_arm", &json!({"track":track,"value":true})).unwrap();
    let mut app = SoundApp::new(engine, None, Services::default());
    app.ui.plugin_windows.push((track, INSTRUMENT_SLOT));
    let mut harness =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(6);
    harness.get_by_label("Modulation Matrix").click();
    harness.run_steps(2);
    (harness, track)
}

fn choose(harness: &mut Harness<'_, SoundApp>, name: &str, option: &str) {
    harness.get_by_role_and_label(Role::ComboBox, name).click();
    harness.run_steps(2);
    harness.get_by_label(option).click();
    harness.run_steps(2);
}

fn render_note(session: &Session, frames: usize, block: usize) -> Vec<f32> {
    let mut mix = MixEngine::new(session.sample_rate.hz() as f32, block);
    mix.monitor_only = true;
    let mut pcm = Vec::with_capacity(frames);
    let mut output = vec![vec![0.0; block]; 2];
    mix.midi.push(LiveMidi { offset: 0, port: 0, status: 0x90, data1: 60, data2: 127 });
    let mut position = 0;
    while position < frames {
        let count = block.min(frames - position);
        mix.render(session, position as i64, count, &mut output);
        mix.midi.clear();
        pcm.extend_from_slice(&output[0][..count]);
        position += count;
    }
    pcm
}

fn frequency(samples: &[f32]) -> f32 {
    let zeros: Vec<_> = samples
        .windows(2)
        .enumerate()
        .filter_map(|(frame, pair)| {
            let (a, b) = (pair[0], pair[1]);
            (a <= 0.0 && b > 0.0).then(|| frame as f32 - a / (b - a))
        })
        .collect();
    48_000.0 * (zeros.len() - 1) as f32 / (zeros.last().unwrap() - zeros.first().unwrap())
}

fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|value| value * value).sum::<f32>() / samples.len() as f32).sqrt()
}

#[test]
fn synth_matrix_recalls_independent_envelope_pitch_and_lfo_cutoff_routes() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-synth-matrix").unwrap();
    let (mut harness, track) = synth();
    choose(&mut harness, "Source 1", "Filter Envelope");
    choose(&mut harness, "Source 2", "LFO");
    choose(&mut harness, "Destination 2", "Filter Cutoff");
    for route in [1, 2] {
        harness.get_by_role_and_label(Role::SpinButton, &format!("Amount (%) for Route {route}")).set_value_accesskit(100.0);
        harness.run_steps(2);
    }
    let path = root.join("Original routing.scraft");
    harness.state_mut().engine.execute("session.save_as", &json!({"path":path})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path":path})).unwrap();
    reopened.execute("mix.record_arm", &json!({"track":track,"value":true})).unwrap();

    let render = |engine: &Engine| render_note(engine.session(), 63_000, 127);
    let both = render(&reopened);
    assert!((frequency(&both[54_000..59_000]) - 523.25).abs() < 2.0);
    assert!(rms(&both[9_000..13_000]) > 8.0 * rms(&both[33_000..37_000]));

    reopened.execute("mix.instrument_param", &json!({"track":track,"param":"mod_1_amount","value":0})).unwrap();
    let cutoff_only = render(&reopened);
    assert!((frequency(&cutoff_only[54_000..59_000]) - 261.63).abs() < 2.0);
    assert!(rms(&cutoff_only[9_000..13_000]) > 8.0 * rms(&cutoff_only[33_000..37_000]));

    reopened.execute("mix.instrument_param", &json!({"track":track,"param":"mod_1_amount","value":100})).unwrap();
    reopened.execute("mix.instrument_param", &json!({"track":track,"param":"mod_2_amount","value":0})).unwrap();
    let pitch_only = render(&reopened);
    assert!((frequency(&pitch_only[54_000..59_000]) - 523.25).abs() < 2.0);
    let settled_ratio = rms(&pitch_only[9_000..13_000]) / rms(&pitch_only[33_000..37_000]);
    assert!((0.9..1.1).contains(&settled_ratio));
    std::fs::remove_dir_all(root).unwrap();
}
