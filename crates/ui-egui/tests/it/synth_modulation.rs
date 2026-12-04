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

fn render_note(session: &Session, pitch: u8, frames: usize, block: usize) -> Vec<f32> {
    let mut mix = MixEngine::new(session.sample_rate.hz() as f32, block);
    mix.monitor_only = true;
    let mut pcm = Vec::with_capacity(frames);
    let mut output = vec![vec![0.0; block]; 2];
    mix.midi.push(LiveMidi { offset: 0, port: 0, status: 0x90, data1: pitch, data2: 127 });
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

    let render = |engine: &Engine| render_note(engine.session(), 60, 63_000, 127);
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

#[test]
fn synth_lfo_pitch_follows_host_subdivision_and_restarts_at_authored_note_phase() {
    let (mut harness, track) = synth();
    harness.state_mut().engine.execute("mix.instrument_param", &json!({"track":track,"param":"cutoff","value":16000})).unwrap();
    harness.state_mut().engine.execute("mix.instrument_param", &json!({"track":track,"param":"amp_release","value":2})).unwrap();
    choose(&mut harness, "Source 1", "LFO");
    choose(&mut harness, "LFO Mode", "Tempo Sync");
    choose(&mut harness, "LFO Subdivision", "1/8");
    harness.get_by_role_and_label(Role::SpinButton, "LFO Start Phase (°)").set_value_accesskit(90.0);
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::SpinButton, "Amount (%) for Route 1").set_value_accesskit(50.0);
    harness.run_steps(2);

    let render = |session: &Session, events: &[(usize, u8)], block: usize| {
        let mut mix = MixEngine::new(session.sample_rate.hz() as f32, block);
        let mut pcm = Vec::with_capacity(20_000);
        let mut output = vec![vec![0.0; block]; 2];
        let mut position = 0;
        while position < 20_000 {
            let count = block.min(20_000 - position);
            for &(frame, status) in events {
                if (position..position + count).contains(&frame) {
                    mix.midi.push(LiveMidi { offset: (frame - position) as u32, port: 0, status, data1: 60, data2: 127 });
                }
            }
            mix.render(session, position as i64, count, &mut output);
            mix.midi.clear();
            pcm.extend_from_slice(&output[0][..count]);
            position += count;
        }
        pcm
    };

    let set_tempo = |harness: &mut Harness<'_, SoundApp>, bpm| {
        harness.state_mut().engine.execute("event.tempo", &json!({"at":0,"bpm":bpm})).unwrap();
    };
    set_tempo(&mut harness, 120);
    let fast = render(harness.state().engine.session(), &[(0, 0x90)], 127);
    set_tempo(&mut harness, 90);
    let slow = render(harness.state().engine.session(), &[(0, 0x90)], 997);
    // An eighth-note LFO repeats after 12,000 frames at 120 BPM and 16,000 frames at 90 BPM.
    // At 90 degrees and 50% depth, the highest pitch is half an octave above the note.
    assert!(frequency(&fast[11_600..12_400]) > 350.0 && frequency(&fast[5_600..6_400]) < 205.0);
    assert!(frequency(&slow[15_600..16_400]) > 350.0 && frequency(&slow[7_600..8_400]) < 205.0);
    assert!((245.0..280.0).contains(&frequency(&slow[11_600..12_400])));

    set_tempo(&mut harness, 120);
    let repeated = [(0, 0x90), (3_000, 0x80), (7_000, 0x90)];
    let free = render(harness.state().engine.session(), &repeated, 127);
    choose(&mut harness, "LFO Restart", "Per Note");
    for block in [127, 997] {
        let restarted = render(harness.state().engine.session(), &repeated, block);
        let first_pitch = frequency(&restarted[150..950]);
        let second_pitch = frequency(&restarted[7_150..7_950]);
        assert!(first_pitch > 350.0 && (second_pitch - first_pitch).abs() < 1.5);
        assert!(frequency(&free[7_150..7_950]) < 245.0);
    }
}

#[test]
fn synth_arpeggiator_follows_played_order_gate_and_release_at_host_tempo() {
    let (mut harness, track) = synth();
    for (param, value) in [("cutoff", 16000.0), ("amp_release", 1.0)] {
        harness.state_mut().engine.execute("mix.instrument_param", &json!({"track":track,"param":param,"value":value})).unwrap();
    }
    harness.state_mut().engine.execute("event.tempo", &json!({"at":0,"bpm":120})).unwrap();
    harness.run_steps(2);
    harness.get_by_label("Arpeggiator").click();
    harness.run_steps(2);
    choose(&mut harness, "Arpeggiator Order", "As Played");
    choose(&mut harness, "Arpeggiator Subdivision", "1/16");
    harness.get_by_role_and_label(Role::SpinButton, "Arpeggiator Gate (%)").set_value_accesskit(25.0);
    harness.run_steps(2);

    let render = |session: &Session, block: usize| {
        let mut mix = MixEngine::new(session.sample_rate.hz() as f32, block);
        let mut output = vec![vec![0.0; block]; 2];
        let mut pcm = Vec::new();
        let events = [(197, 0x90, 67), (197, 0x90, 60), (197, 0x90, 64), (19_100, 0x80, 67), (19_100, 0x80, 60), (19_100, 0x80, 64)];
        let mut position = 0;
        while position < 28_000 {
            let count = block.min(28_000 - position);
            for (frame, status, note) in events {
                if (position..position + count).contains(&frame) {
                    mix.midi.push(LiveMidi { offset: (frame - position) as u32, port: 0, status, data1: note, data2: 127 });
                }
            }
            mix.render(session, position as i64, count, &mut output);
            mix.midi.clear();
            pcm.extend_from_slice(&output[0][..count]);
            position += count;
        }
        pcm
    };
    let ordinary = render(harness.state().engine.session(), 127);
    // Disabled arpeggiation plays all three held notes together in the would-be gate gap.
    let held = &ordinary[2_000..5_500];
    for expected in [261.63, 329.63, 392.0] {
        let (sin, cos) = held.iter().enumerate().fold((0.0, 0.0), |(sin, cos), (frame, &sample)| {
            let (s, c) = (std::f32::consts::TAU * expected * frame as f32 / 48_000.0).sin_cos();
            (sin + s * sample, cos + c * sample)
        });
        assert!(sin.hypot(cos) / held.len() as f32 > 0.03);
    }

    harness.get_by_role_and_label(Role::CheckBox, "Enable Arpeggiator").click();
    harness.run_steps(2);
    for block in [127, 997] {
        let arp = render(harness.state().engine.session(), block);
        assert!(arp[..197].iter().all(|&value| value == 0.0));
        // At 120 BPM a sixteenth note is 6,000 frames. The 25% gate ends 1,500 frames later.
        for (step, expected) in [392.0, 261.63, 329.63, 392.0].into_iter().enumerate() {
            let start = 197 + step * 6_000;
            assert!((frequency(&arp[start + 150..start + 850]) - expected).abs() < 2.0);
            if step < 3 {
                let gate_end = start + 1_500;
                assert!(rms(&arp[gate_end - 180..gate_end]) > 0.04);
                assert!(rms(&arp[gate_end + 120..start + 5_500]) < 0.000_01);
            }
        }
        assert!(rms(&arp[18_800..19_100]) > 0.04);
        assert!(rms(&arp[19_250..]) < 0.000_01);
    }
}

fn tone_amplitude(pcm: &[f32], hz: f64) -> f64 {
    let angle = std::f64::consts::TAU * hz / 48_000.0;
    let (cosine, sine) = pcm.iter().enumerate().fold((0.0, 0.0), |(cosine, sine), (i, &sample)| {
        let i = i as f64;
        let weight = 0.5 - 0.5 * (std::f64::consts::TAU * i / pcm.len() as f64).cos();
        let (s, c) = (angle * i).sin_cos();
        (cosine + c * weight * f64::from(sample), sine + s * weight * f64::from(sample))
    });
    cosine.hypot(sine) * 4.0 / pcm.len() as f64
}

fn synth_slider(harness: &mut Harness<'_, SoundApp>, name: &str, value: f64) {
    harness.get_by_role_and_label(Role::Slider, name).scroll_to_me();
    harness.run_steps(4);
    harness.get_by_role_and_label(Role::Slider, name).set_value_accesskit(value);
    harness.run_steps(2);
}

#[test]
fn synth_noise_level_raises_broadband_floor_and_keeps_the_pitched_oscillator() {
    let (mut harness, track) = synth();
    harness.get_by_label("Modulation Matrix").click();
    harness.run_steps(2);
    harness.state_mut().engine.execute("mix.instrument_param", &json!({"track": track, "param":"cutoff", "value":12_000.0})).unwrap();

    let render = |harness: &Harness<'_, SoundApp>, block| render_note(harness.state().engine.session(), 60, 30_000, block).split_off(6000);
    let clean = render(&harness, 127);
    synth_slider(&mut harness, "Noise Level", 30.0);
    let quiet_noise = render(&harness, 127);
    synth_slider(&mut harness, "Noise Level", 60.0);
    let louder_noise = render(&harness, 997);
    assert_eq!(louder_noise, render(&harness, 127));

    let tone = |pcm: &[f32]| tone_amplitude(pcm, 261.6256);
    let floor = |pcm: &[f32], start| ((0..8).map(|i| tone_amplitude(pcm, start + 37.0 * f64::from(i)).powi(2)).sum::<f64>() / 8.0).sqrt();
    for band in [720.0, 1900.0, 4600.0] {
        let quiet = floor(&quiet_noise, band);
        let loud = floor(&louder_noise, band);
        assert!(quiet > (20.0 * floor(&clean, band)).max(0.000_04), "{band} Hz floor {quiet}");
        assert!((1.9..2.1).contains(&(loud / quiet)), "{band} Hz level ratio");
    }
    assert!(tone(&clean) > 0.05);
    assert!((0.95..1.05).contains(&(tone(&louder_noise) / tone(&clean))));
}

#[test]
fn synth_sub_oscillator_tracks_an_octave_down_and_preserves_both_main_tones() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-synth-sub").unwrap();
    let (mut harness, track) = synth();
    harness.get_by_label("Modulation Matrix").click();
    harness.run_steps(2);
    for (param, value) in [("osc2_wave", 2.0), ("osc2_semitones", 7.0), ("osc2_detune", 0.0), ("osc_mix", 45.0), ("cutoff", 2_400.0)] {
        harness.state_mut().engine.execute("mix.instrument_param", &json!({"track":track,"param":param,"value":value})).unwrap();
    }
    let notes = [(60, 127), (65, 997)];
    let render = |session: &Session, note, block| render_note(session, note, 30_000, block).split_off(6000);
    let clean = notes.map(|(note, block)| render(harness.state().engine.session(), note, block));

    synth_slider(&mut harness, "Sub Oscillator Level", 50.0);
    let path = root.join("Three oscillators.scraft");
    harness.state_mut().engine.execute("session.save_as", &json!({"path":path})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path":path})).unwrap();
    reopened.execute("mix.record_arm", &json!({"track":track,"value":true})).unwrap();

    for ((note, block), baseline) in notes.into_iter().zip(clean) {
        let fundamental = 440.0 * 2.0f64.powf((f64::from(note) - 69.0) / 12.0);
        let second = fundamental * 2.0f64.powf(7.0 / 12.0);
        let sub = fundamental / 2.0;
        let shifted = render(reopened.session(), note, block);
        for hz in [fundamental, second] {
            let before = tone_amplitude(&baseline, hz);
            assert!(before > 0.035, "{hz} Hz main oscillator");
            assert!((0.99..1.01).contains(&(tone_amplitude(&shifted, hz) / before)), "{hz} Hz main oscillator level");
        }
        let new = tone_amplitude(&shifted, sub);
        assert!(new > 0.05 && new > 40.0 * tone_amplitude(&baseline, sub), "{sub} Hz sub oscillator");
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn synth_saw_stack_adds_detuned_peaks_at_a_controlled_level() {
    let (mut harness, track) = synth();
    harness.get_by_label("Modulation Matrix").click();
    harness.run_steps(2);
    for (param, value) in [("osc1_wave", 0.0), ("cutoff", 6_000.0)] {
        harness.state_mut().engine.execute("mix.instrument_param", &json!({"track":track,"param":param,"value":value})).unwrap();
    }
    let render = |harness: &Harness<'_, SoundApp>, block| render_note(harness.state().engine.session(), 84, 72_000, block).split_off(12_000);
    let single = render(&harness, 127);
    let mut renders = Vec::new();
    for (option, block) in [("3 Saws", 127), ("7 Saws", 997)] {
        harness.get_by_role_and_label(Role::ComboBox, "Osc 1 Saw Stack").scroll_to_me();
        harness.run_steps(4);
        choose(&mut harness, "Osc 1 Saw Stack", option);
        renders.push(render(&harness, block));
    }
    let center = 440.0 * 2.0f64.powf(15.0 / 12.0);
    let partial = |pcm: &[f32], cents| tone_amplitude(pcm, center * 2.0f64.powf(cents / 1200.0));
    for (samples, count) in renders.iter().zip([3.0f64, 7.0]) {
        let relative_level = rms(samples) / rms(&single);
        assert!((0.85..1.15).contains(&relative_level), "{count} saws RMS ratio {relative_level}");
        let expected_component = partial(&single, 0.0) / count.sqrt();
        for cents in [-24.0, 0.0, 24.0] {
            assert!((0.85..1.15).contains(&(partial(samples, cents) / expected_component)), "{count} saws at {cents} cents");
        }
    }
    for cents in [-16.0, -8.0, 8.0, 16.0] {
        assert!(partial(&renders[1], cents) > 15.0 * partial(&renders[0], cents), "additional saw at {cents} cents");
        assert!(partial(&renders[1], cents) > 0.85 * partial(&single, 0.0) / 7.0f64.sqrt());
    }
}
