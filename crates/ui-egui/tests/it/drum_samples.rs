use craft_audio::{AudioBuffer, BitDepth, EncodeFormat, EncodeOptions};
use egui::{accesskit::Role, vec2};
use egui_kittest::{Harness, kittest::Queryable as _};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_mix::{INSTRUMENT_SLOT, LiveMidi, MixEngine};
use soundcraft_model::{Session, TrackId, drum_samples::drum_samples};
use soundcraft_ui_egui::{Services, SoundApp};
use std::{cell::RefCell, collections::VecDeque, path::Path, rc::Rc};

/// Original WAV fixture. Each channel is a continuous generated tone for one short drum hit.
fn wav(path: &Path, channels: &[(f32, f32)]) {
    let sample_rate = 48_000;
    let channels = channels
        .iter()
        .map(|&(freq, gain)| (0..4_800).map(|index| gain * (std::f32::consts::TAU * freq * index as f32 / sample_rate as f32).sin()).collect())
        .collect();
    let samples = AudioBuffer { sample_rate, channels };
    let options = EncodeOptions::new(EncodeFormat::Wav).with_bit_depth(BitDepth::Int16);
    std::fs::write(path, craft_audio::encode(&samples, &options).unwrap()).unwrap();
}

fn kit(paths: impl IntoIterator<Item = std::path::PathBuf>) -> (Harness<'static, SoundApp>, TrackId) {
    let mut engine = Engine::default();
    engine.execute("track.new", &json!({"kind": "instrument", "format": "stereo", "name": "Kit"})).unwrap();
    let track = engine.session().track_by_name("Kit").unwrap().id;
    engine.execute("mix.instrument", &json!({"track": track, "plugin": "drum_synth"})).unwrap();
    engine.execute("mix.record_arm", &json!({"track": track, "value": true})).unwrap();
    let files = Rc::new(RefCell::new(paths.into_iter().collect::<VecDeque<_>>()));
    let services = Services {
        pick_open: Some(Box::new(move |purpose, _| {
            assert_eq!(purpose, "mix.drum_pad_load");
            files.borrow_mut().pop_front()
        })),
        ..Services::default()
    };
    let mut app = SoundApp::new(engine, None, services);
    app.ui.plugin_windows.push((track, INSTRUMENT_SLOT));
    let mut harness =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1200.0, 900.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(6);
    (harness, track)
}

fn hit(session: &Session, pitch: u8, velocity: u8) -> Vec<Vec<f32>> {
    let mut mix = MixEngine::new(session.sample_rate.hz() as f32, 4_096);
    mix.monitor_only = true;
    mix.midi.push(LiveMidi { offset: 37, port: 0, status: 0x90, data1: pitch, data2: velocity });
    let mut pcm = vec![vec![0.0; 4_096]; 2];
    mix.render(session, 0, 4_096, &mut pcm);
    assert!(pcm.iter().all(|channel| channel[..37].iter().all(|&sample| sample == 0.0)));
    pcm
}

fn amplitude(samples: &[f32], freq: f32) -> f32 {
    let (sine, cosine) = samples[37..].iter().enumerate().fold((0.0, 0.0), |(sine, cosine), (index, &sample)| {
        let (s, c) = (std::f32::consts::TAU * freq * index as f32 / 48_000.0).sin_cos();
        (sine + sample * s, cosine + sample * c)
    });
    sine.hypot(cosine) / samples.len() as f32
}

#[test]
fn separate_drum_pad_assignments_render_only_their_own_samples_after_reopen() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-drum-pad-samples").unwrap();
    let stereo = root.join("Split tone.wav");
    let mono = root.join("Mono tone.wav");
    wav(&stereo, &[(440.0, 0.6), (770.0, 0.5)]);
    wav(&mono, &[(1_270.0, 0.6)]);
    let (mut harness, track) = kit([stereo.clone(), mono.clone()]);
    harness.get_by_role_and_label(Role::Button, "Load Pad Sample…").click();
    harness.run_steps(2);
    let _ = harness.get_by_label("Split tone");
    harness.get_by_role_and_label(Role::SpinButton, "Pad MIDI Note").set_value_accesskit(38.0);
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::Button, "Load Pad Sample…").click();
    harness.run_steps(2);
    let _ = harness.get_by_label("Mono tone");
    let assignments: Vec<_> = drum_samples(harness.state().engine.session().track(track).unwrap().instrument.as_ref().unwrap()).collect();
    assert_eq!(assignments.iter().map(|(layer, _)| layer.note).collect::<Vec<_>>(), [36, 38]);
    assert_ne!(assignments[0].1.source, assignments[1].1.source);
    let path = root.join("Kit.scraft");
    harness.state_mut().engine.execute("session.save_as", &json!({"path": path})).unwrap();
    std::fs::remove_file(stereo).unwrap();
    std::fs::remove_file(mono).unwrap();

    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path": path})).unwrap();
    reopened.execute("mix.record_arm", &json!({"track": track, "value": true})).unwrap();
    let s = reopened.session();
    let split = hit(s, 36, 117);
    assert!(amplitude(&split[0], 440.0) > 0.08 && amplitude(&split[1], 770.0) > 0.07);
    assert!(amplitude(&split[1], 440.0) < 0.003 && amplitude(&split[0], 770.0) < 0.003);
    assert!(split.iter().all(|ch| amplitude(ch, 1_270.0) < 0.003));
    let mono = hit(s, 38, 117);
    assert_eq!(mono[0], mono[1]);
    assert!(amplitude(&mono[0], 1_270.0) > 0.08 && amplitude(&mono[0], 440.0) < 0.003 && amplitude(&mono[0], 770.0) < 0.003);
    let default_hat = hit(s, 42, 117);
    assert!(default_hat[0].iter().any(|x| x.abs() > 0.02));
    assert_eq!(default_hat[0], default_hat[1]);

    reopened.execute("mix.drum_pad_clear", &json!({"track": track, "note": 38})).unwrap();
    assert_eq!(hit(reopened.session(), 36, 117), split);
    assert!(amplitude(&hit(reopened.session(), 38, 117)[0], 1_270.0) < 0.02);
    reopened.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(hit(reopened.session(), 38, 117), mono);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn pad_velocity_layer_switches_on_the_exact_boundary_after_reopen() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-drum-pad-layers").unwrap();
    let soft = root.join("Soft strike.wav");
    let hard = root.join("Hard strike.wav");
    wav(&soft, &[(440.0, 0.8)]);
    wav(&hard, &[(1_270.0, 0.8), (770.0, 0.8)]);
    let (mut harness, track) = kit([soft.clone(), hard.clone()]);
    harness.get_by_role_and_label(Role::Button, "Load Pad Sample…").click();
    harness.run_steps(2);
    let _ = harness.get_by_label("Soft strike");
    harness.get_by_role_and_label(Role::SpinButton, "Minimum Velocity").set_value_accesskit(65.0);
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::Button, "Load Pad Sample…").click();
    harness.run_steps(2);
    let _ = harness.get_by_label("Hard strike");

    let path = root.join("Layered kit.scraft");
    harness.state_mut().engine.execute("session.save_as", &json!({"path": path})).unwrap();
    for file in [soft, hard] {
        std::fs::remove_file(file).unwrap();
    }
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path": path})).unwrap();
    reopened.execute("mix.record_arm", &json!({"track": track, "value": true})).unwrap();
    let session = reopened.session();
    let soft = hit(session, 36, 64);
    assert_eq!(soft[0], soft[1]);
    assert!(amplitude(&soft[0], 440.0) > 0.04 && amplitude(&soft[0], 1_270.0) < 0.003);
    let hard = hit(session, 36, 65);
    assert!(amplitude(&hard[0], 1_270.0) > 0.04 && amplitude(&hard[1], 770.0) > 0.04);
    assert!(hard.iter().all(|channel| amplitude(channel, 440.0) < 0.003));
    let velvet = hit(session, 36, 0);
    assert!(velvet.iter().flatten().all(|&sample| sample == 0.0));
    let soft_source = drum_samples(session.track(track).unwrap().instrument.as_ref().unwrap())
        .find_map(|(layer, sample)| (layer.minimum_velocity == 1).then_some(sample.source))
        .unwrap();

    assert!(reopened.execute("mix.drum_pad_load", &json!({"track": track, "note": 36, "minimum_velocity": 128, "source": soft_source})).is_err());
    assert_eq!(hit(reopened.session(), 36, 65), hard);
    reopened.execute("mix.drum_pad_clear", &json!({"track": track, "note": 36, "minimum_velocity": 65})).unwrap();
    assert!(amplitude(&hit(reopened.session(), 36, 65)[0], 440.0) > 0.04);
    reopened.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(hit(reopened.session(), 36, 65), hard);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn one_drum_hit_sums_both_sample_slots_with_their_own_gains_after_reopen() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-drum-pad-stack").unwrap();
    let low = root.join("Low body.wav");
    let high = root.join("High attack.wav");
    wav(&low, &[(440.0, 0.6)]);
    wav(&high, &[(1_270.0, 0.6), (770.0, 0.6)]);
    let (mut harness, track) = kit([low.clone(), high.clone()]);
    harness.get_by_role_and_label(Role::Button, "Load Pad Sample…").click();
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::SpinButton, "Sample Slot").set_value_accesskit(2.0);
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::Button, "Load Pad Sample…").click();
    harness.run_steps(2);
    let _ = harness.get_by_label("High attack");
    harness.get_by_role_and_label(Role::SpinButton, "Sample Gain (%)").set_value_accesskit(50.0);
    harness.run_steps(2);

    let path = root.join("Stacked kit.scraft");
    harness.state_mut().engine.execute("session.save_as", &json!({"path": path})).unwrap();
    for file in [low, high] {
        std::fs::remove_file(file).unwrap();
    }
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path": path})).unwrap();
    reopened.execute("mix.record_arm", &json!({"track": track, "value": true})).unwrap();
    let stack = hit(reopened.session(), 36, 110);
    for (channel, high_frequency) in stack.iter().zip([1_270.0, 770.0]) {
        let low = amplitude(channel, 440.0);
        let high = amplitude(channel, high_frequency);
        assert!(low > 0.08 && high > 0.04);
        assert!((high / low - 0.5).abs() < 0.03, "slot 2 is half gain");
    }
    reopened.execute("mix.drum_pad_clear", &json!({"track": track, "note": 36, "slot": 2})).unwrap();
    let body = hit(reopened.session(), 36, 110);
    assert!((amplitude(&body[0], 440.0) - amplitude(&stack[0], 440.0)).abs() < 0.003);
    assert!(amplitude(&body[0], 1_270.0) < 0.003);
    reopened.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(hit(reopened.session(), 36, 110), stack);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn round_robin_repeats_slot_order_and_restarts_after_mixer_reset() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-drum-round-robin").unwrap();
    let files = [root.join("First.wav"), root.join("Second.wav"), root.join("Third.wav")];
    let frequencies = [440.0, 770.0, 1_270.0];
    for (file, frequency) in files.iter().zip(frequencies) {
        wav(file, &[(frequency, 0.7)]);
    }
    let (mut harness, track) = kit(files.clone());
    for slot in 1..=3 {
        harness.get_by_role_and_label(Role::SpinButton, "Sample Slot").set_value_accesskit(f64::from(slot));
        harness.run_steps(2);
        harness.get_by_role_and_label(Role::Button, "Load Pad Sample…").click();
        harness.run_steps(2);
    }
    harness.get_by_role_and_label(Role::CheckBox, "Round Robin").click();
    harness.run_steps(2);
    let path = root.join("Cycling kit.scraft");
    harness.state_mut().engine.execute("session.save_as", &json!({"path": path})).unwrap();
    for path in files {
        std::fs::remove_file(path).unwrap();
    }
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path": path})).unwrap();
    reopened.execute("mix.record_arm", &json!({"track": track, "value": true})).unwrap();
    let session = reopened.session();

    let mut mix = MixEngine::new(48_000.0, 8_192);
    mix.monitor_only = true;
    let mut pcm = vec![vec![0.0; 8_192]; 2];
    let cycle_hit = |mix: &mut MixEngine, pcm: &mut [Vec<f32>], expected: usize| {
        mix.midi.extend([
            LiveMidi { offset: 37, port: 0, status: 0x90, data1: 36, data2: 110 },
            LiveMidi { offset: 512, port: 0, status: 0x80, data1: 36, data2: 0 },
        ]);
        mix.render(session, 0, 8_192, pcm);
        mix.midi.clear();
        assert!(pcm[0][..37].iter().all(|&sample| sample == 0.0));
        for (slot, frequency) in frequencies.into_iter().enumerate() {
            let level = amplitude(&pcm[0][..4_096], frequency);
            if slot == expected {
                assert!(level > 0.1, "slot {slot}: {level}");
            } else {
                assert!(level < 0.003, "unselected slot {slot}: {level}");
            }
        }
    };
    for index in [0, 1, 2, 0] {
        cycle_hit(&mut mix, &mut pcm, index);
    }
    mix.reset();
    cycle_hit(&mut mix, &mut pcm, 0);
    cycle_hit(&mut mix, &mut pcm, 1);
    std::fs::remove_dir_all(root).unwrap();
}
