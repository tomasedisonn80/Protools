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

/// Create two short, original PCM pulses, one per output channel, for exact onset measurement.
fn pattern_kit(root: &Path) -> (Harness<'static, SoundApp>, TrackId) {
    let (mut harness, track) = kit([]);
    for (note, channel) in [(36, 0), (38, 1)] {
        let path = root.join(format!("Pulse {note}.wav"));
        let mut channels = vec![vec![0.0; 32]; 2];
        channels[channel][..8].fill(0.75);
        let buffer = AudioBuffer { sample_rate: 48_000, channels };
        let options = EncodeOptions::new(EncodeFormat::Wav).with_bit_depth(BitDepth::Int16);
        std::fs::write(&path, craft_audio::encode(&buffer, &options).unwrap()).unwrap();
        harness.state_mut().engine.execute("mix.drum_pad_load", &json!({"track":track,"note":note,"path":path})).unwrap();
        std::fs::remove_file(path).unwrap();
    }
    harness.run_steps(2);
    harness.get_by_label("Step Sequencer").click();
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::Button, "Add Pattern Lane").click();
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::SpinButton, "Pattern MIDI Note").set_value_accesskit(38.0);
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::Button, "Add Pattern Lane").click();
    harness.run_steps(2);
    (harness, track)
}

fn pattern_onsets(mix: &mut MixEngine, session: &Session, start: i64, end: i64, block: usize) -> [Vec<i64>; 2] {
    let mut output = vec![vec![0.0; block]; 2];
    let mut onsets = [Vec::new(), Vec::new()];
    let mut sounding = [false; 2];
    let mut position = start;
    while position < end {
        let count = block.min((end - position) as usize);
        mix.render(session, position, count, &mut output);
        for (channel, pcm) in output.iter().enumerate() {
            for (offset, &sample) in pcm[..count].iter().enumerate() {
                let active = sample.abs() > 0.05;
                if active && !sounding[channel] {
                    onsets[channel].push(position + offset as i64);
                }
                sounding[channel] = active;
            }
        }
        position += count as i64;
    }
    onsets
}

#[test]
fn drum_step_pattern_uses_host_positions_across_block_sizes_stop_and_locate() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-drum-step-pattern").unwrap();
    let (mut harness, _) = pattern_kit(&root);
    for (step, note) in [(1, 36), (4, 36), (3, 38), (5, 38)] {
        harness.get_by_role_and_label(Role::Button, &format!("Step {step} for Pad {note}")).click();
        harness.run_steps(2);
    }
    harness.get_by_role_and_label(Role::CheckBox, "Play Step Pattern").click();
    harness.run_steps(2);
    harness.state_mut().engine.session_mut().tempo.set_tempo(0, 123.0).unwrap();
    let path = root.join("Step kit.scraft");
    harness.state_mut().engine.execute("session.save_as", &json!({"path":path})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path":path})).unwrap();
    let session = reopened.session();

    let sample = |step| (f64::from(step) * 48_000.0 * 60.0 / (123.0 * 4.0)).round() as i64;
    let end = sample(19);
    let expected = [[0, 3, 16], [2, 4, 18]].map(|steps| steps.into_iter().map(sample).collect::<Vec<_>>());
    for block in [127, 1_021] {
        let mut mix = MixEngine::new(48_000.0, block);
        assert_eq!(pattern_onsets(&mut mix, session, 0, end, block), expected);
        mix.reset();
        mix.monitor_only = true;
        assert_eq!(pattern_onsets(&mut mix, session, sample(3) - 11, sample(4) + 8, block), [Vec::<i64>::new(), Vec::<i64>::new()]);
        mix.monitor_only = false;
        let start = sample(3) + 13;
        assert_eq!(pattern_onsets(&mut mix, session, start, sample(5), block), [Vec::<i64>::new(), vec![sample(4)]]);
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn coprime_drum_lane_cycles_realign_without_restarting_at_bars_or_tempo_changes() {
    use soundcraft_time::TICKS_PER_QUARTER;

    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-drum-lane-cycles").unwrap();
    let (mut harness, _) = pattern_kit(&root);
    for (note, length) in [(36, 5), (38, 7)] {
        harness.get_by_role_and_label(Role::SpinButton, &format!("Cycle Length for Pad {note}")).set_value_accesskit(f64::from(length));
        harness.run_steps(2);
        harness.get_by_role_and_label(Role::Button, &format!("Step 1 for Pad {note}")).click();
        harness.run_steps(2);
    }
    harness.get_by_role_and_label(Role::CheckBox, "Play Step Pattern").click();
    harness.run_steps(2);
    let tempo = &mut harness.state_mut().engine.session_mut().tempo;
    tempo.set_tempo(0, 110.0).unwrap();
    tempo.set_tempo(TICKS_PER_QUARTER / 8 * 23, 135.0).unwrap();
    let path = root.join("Coprime kit.scraft");
    harness.state_mut().engine.execute("session.save_as", &json!({"path":path})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path":path})).unwrap();
    let session = reopened.session();

    let sample = |step: f64| {
        let before = step.min(11.5) * 48_000.0 * 60.0 / (110.0 * 4.0);
        let after = (step - 11.5).max(0.0) * 48_000.0 * 60.0 / (135.0 * 4.0);
        (before + after).round() as i64
    };
    let expected = [5, 7].map(|length| (0..=35).step_by(length).map(|step| sample(f64::from(step))).collect::<Vec<_>>());
    for block in [193, 997] {
        let mut mix = MixEngine::new(48_000.0, block);
        assert_eq!(pattern_onsets(&mut mix, session, 0, sample(36.0), block), expected);
        mix.reset();
        let common = vec![sample(35.0)];
        assert_eq!(pattern_onsets(&mut mix, session, sample(34.25), sample(36.0), block), [common.clone(), common]);
    }
    std::fs::remove_dir_all(root).unwrap();
}

fn pattern_cells(session: &Session, track: TrackId) -> Vec<(u8, u16, u8)> {
    soundcraft_model::drum_pattern::lanes(session.track(track).unwrap().instrument.as_ref().unwrap())
        .map(|lane| (lane.note, lane.steps, lane.length))
        .collect()
}

#[test]
fn lane_swing_moves_only_offbeats_and_preserves_pattern_cells_and_locate_phase() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-drum-lane-swing").unwrap();
    let (mut harness, track) = pattern_kit(&root);
    for note in [36, 38] {
        for step in [1, 2, 3, 4, 16] {
            harness.get_by_role_and_label(Role::Button, &format!("Step {step} for Pad {note}")).click();
            harness.run_steps(2);
        }
    }
    let cells = pattern_cells(harness.state().engine.session(), track);
    harness.get_by_role_and_label(Role::SpinButton, "Swing (%) for Pad 36").set_value_accesskit(75.0);
    harness.run_steps(2);
    assert_eq!(pattern_cells(harness.state().engine.session(), track), cells);
    harness.get_by_role_and_label(Role::CheckBox, "Play Step Pattern").click();
    harness.run_steps(2);

    let path = root.join("Swung kit.scraft");
    harness.state_mut().engine.execute("session.save_as", &json!({"path": path})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path": path})).unwrap();
    let session = reopened.session();
    assert_eq!(pattern_cells(session, track), cells);

    // At 120 BPM a sixteenth is 6,000 samples. 75% swing delays offbeats by 1,500.
    let expected = [vec![0, 7_500, 12_000, 19_500, 91_500, 96_000, 103_500], vec![0, 6_000, 12_000, 18_000, 90_000, 96_000, 102_000]];
    for block in [127, 1_025] {
        let mut mix = MixEngine::new(48_000.0, block);
        assert_eq!(pattern_onsets(&mut mix, session, 0, 108_000, block), expected);
        mix.reset();
        assert_eq!(pattern_onsets(&mut mix, session, 6_305, 8_500, block), [vec![7_500], Vec::<i64>::new()]);
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn signed_lane_offset_advances_and_delays_hits_without_reprogramming_steps() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-drum-lane-offset").unwrap();
    let (mut harness, track) = pattern_kit(&root);
    for note in [36, 38] {
        for step in [2, 3, 16] {
            harness.get_by_role_and_label(Role::Button, &format!("Step {step} for Pad {note}")).click();
            harness.run_steps(2);
        }
    }
    let cells = pattern_cells(harness.state().engine.session(), track);
    harness.get_by_role_and_label(Role::SpinButton, "Timing Offset (ticks) for Pad 36").set_value_accesskit(-72.0);
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::CheckBox, "Play Step Pattern").click();
    harness.run_steps(2);
    assert_eq!(pattern_cells(harness.state().engine.session(), track), cells);
    let path = root.join("Nudged kit.scraft");
    harness.state_mut().engine.execute("session.save_as", &json!({"path": path})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path": path})).unwrap();
    let early = reopened.session();
    assert_eq!(pattern_cells(early, track), cells);

    harness.get_by_role_and_label(Role::SpinButton, "Timing Offset (ticks) for Pad 36").set_value_accesskit(48.0);
    harness.run_steps(2);
    let late = harness.state().engine.session();
    assert_eq!(pattern_cells(late, track), cells);

    // 120 BPM and 960 ticks per quarter note give 25 samples per tick.
    // The step on the render end is excluded on the grid, but can advance into the window.
    let end = 108_000;
    let nominal: [i64; 5] = [6_000, 12_000, 90_000, 102_000, 108_000];
    let within = |offset: i64| nominal.iter().map(|at| at + offset).filter(|&at| at < end).collect::<Vec<_>>();
    for block in [127, 997] {
        let mut mix = MixEngine::new(48_000.0, block);
        for (session, difference) in [(early, -1_800), (late, 1_200)] {
            assert_eq!(pattern_onsets(&mut mix, session, 0, end, block), [within(difference), within(0)]);
            mix.reset();
        }
        assert_eq!(pattern_onsets(&mut mix, early, 3_950, 6_150, block), [vec![4_200], vec![6_000]]);
        mix.reset();
        assert_eq!(pattern_onsets(&mut mix, early, 4_300, 6_150, block), [Vec::<i64>::new(), vec![6_000]]);
        mix.reset();
        assert_eq!(pattern_onsets(&mut mix, late, 6_300, 8_200, block), [vec![7_200], Vec::<i64>::new()]);
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn independent_lane_subdivisions_keep_eighths_and_triplets_on_host_time() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-drum-lane-subdivision").unwrap();
    let (mut harness, track) = pattern_kit(&root);
    for note in [36, 38] {
        harness.get_by_role_and_label(Role::SpinButton, &format!("Cycle Length for Pad {note}")).set_value_accesskit(3.0);
        harness.run_steps(2);
        for step in 1..=3 {
            harness.get_by_role_and_label(Role::Button, &format!("Step {step} for Pad {note}")).click();
            harness.run_steps(2);
        }
    }
    let cells = pattern_cells(harness.state().engine.session(), track);
    for (note, label) in [(36, "1/8"), (38, "1/8 triplet")] {
        harness.get_by_role_and_label(Role::Button, &format!("Subdivision for Pad {note} · 1/16")).click();
        harness.run_steps(2);
        harness.get_by_label(label).click();
        harness.run_steps(2);
    }
    harness.get_by_role_and_label(Role::CheckBox, "Play Step Pattern").click();
    harness.run_steps(2);
    assert_eq!(pattern_cells(harness.state().engine.session(), track), cells);
    let path = root.join("Subdivision kit.scraft");
    harness.state_mut().engine.execute("session.save_as", &json!({"path": path})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path": path})).unwrap();
    let session = reopened.session();
    assert_eq!(pattern_cells(session, track), cells);

    // An eighth is half a quarter, and an eighth triplet is one third at 120 BPM.
    let expected = [(0..76_000).step_by(12_000).collect::<Vec<i64>>(), (0..76_000).step_by(8_000).collect::<Vec<i64>>()];
    for block in [131, 1_021] {
        let mut mix = MixEngine::new(48_000.0, block);
        assert_eq!(pattern_onsets(&mut mix, session, 0, 76_000, block), expected);
        mix.reset();
        assert_eq!(pattern_onsets(&mut mix, session, 13_000, 36_100, block), [vec![24_000, 36_000], vec![16_000, 24_000, 32_000]]);
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn drum_lane_direction_changes_sparse_step_order_without_repeating_endpoints() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-drum-lane-direction").unwrap();
    let (mut harness, track) = pattern_kit(&root);
    for note in [36, 38] {
        harness.get_by_role_and_label(Role::SpinButton, &format!("Cycle Length for Pad {note}")).set_value_accesskit(6.0);
        harness.run_steps(2);
        for step in [1, 3, 6] {
            harness.get_by_role_and_label(Role::Button, &format!("Step {step} for Pad {note}")).click();
            harness.run_steps(2);
        }
    }
    harness.get_by_role_and_label(Role::CheckBox, "Play Step Pattern").click();
    harness.run_steps(2);
    let forward = harness.state().engine.session_arc();
    let cells = pattern_cells(&forward, track);
    harness.get_by_role_and_label(Role::Button, "Direction for Pad 36 · Forward").click();
    harness.run_steps(2);
    harness.get_by_label("Reverse").click();
    harness.run_steps(2);
    let reverse = harness.state().engine.session_arc();
    assert_eq!(pattern_cells(&reverse, track), cells);
    harness.get_by_role_and_label(Role::Button, "Direction for Pad 36 · Reverse").click();
    harness.run_steps(2);
    harness.get_by_label("Alternating").click();
    harness.run_steps(2);

    let path = root.join("Alternating kit.scraft");
    harness.state_mut().engine.execute("session.save_as", &json!({"path": path})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path": path})).unwrap();
    let alternating = reopened.session();
    assert_eq!(pattern_cells(alternating, track), cells);

    let original = [0, 2, 5, 6, 8, 11, 12, 14, 17];
    for block in [127, 1_031] {
        for (session, ordered) in
            [(forward.as_ref(), original.as_slice()), (reverse.as_ref(), &[0, 3, 5, 6, 9, 11, 12, 15, 17]), (alternating, &[0, 2, 5, 8, 10, 12, 15])]
        {
            let mut mix = MixEngine::new(48_000.0, block);
            let expected = [ordered, original.as_slice()].map(|steps| steps.iter().map(|&step| step * 6_000).collect::<Vec<i64>>());
            assert_eq!(pattern_onsets(&mut mix, session, 0, 108_000, block), expected);
            mix.reset();
            let begin = 25_000;
            let located = expected.map(|samples| samples.into_iter().filter(|&sample| sample >= begin).collect::<Vec<_>>());
            assert_eq!(pattern_onsets(&mut mix, session, begin, 108_000, block), located);
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn drum_step_probability_respects_zero_certainty_and_a_repeatable_pattern_seed() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-drum-step-probability").unwrap();
    let (mut harness, track) = pattern_kit(&root);
    harness.get_by_role_and_label(Role::SpinButton, "Cycle Length for Pad 36").set_value_accesskit(3.0);
    harness.run_steps(2);
    for step in 1..=3 {
        harness.get_by_role_and_label(Role::Button, &format!("Step {step} for Pad 36")).click();
        harness.run_steps(2);
    }
    let cells = pattern_cells(harness.state().engine.session(), track);
    harness.get_by_role_and_label(Role::SpinButton, "Pattern Seed").set_value_accesskit(71.0);
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::Button, "Step Settings for Pad 36").click();
    harness.run_steps(2);
    for (step, probability) in [(1, 0), (3, 50)] {
        harness.get_by_role_and_label(Role::SpinButton, "Step Number for Pad 36").set_value_accesskit(f64::from(step));
        harness.run_steps(2);
        harness.get_by_role_and_label(Role::SpinButton, "Probability (%) for Pad 36").set_value_accesskit(f64::from(probability));
        harness.run_steps(2);
    }
    assert_eq!(pattern_cells(harness.state().engine.session(), track), cells);
    harness.get_by_role_and_label(Role::CheckBox, "Play Step Pattern").click();
    harness.run_steps(2);
    let path = root.join("Seeded kit.scraft");
    harness.state_mut().engine.execute("session.save_as", &json!({"path": path})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path": path})).unwrap();
    let session = reopened.session();
    assert_eq!(pattern_cells(session, track), cells);

    // Seed 71 plays the 50% cell at absolute steps 2, 8, 20 and 23 in this span.
    let expected = [1, 2, 4, 7, 8, 10, 13, 16, 19, 20, 22, 23].map(|step| step * 6_000).to_vec();
    for block in [127, 1_021] {
        let mut mix = MixEngine::new(48_000.0, block);
        assert_eq!(pattern_onsets(&mut mix, session, 0, 144_000, block), [expected.clone(), Vec::<i64>::new()]);
        mix.reset();
        let begin = 46_700;
        let located = expected.iter().copied().filter(|&sample| sample >= begin).collect::<Vec<_>>();
        assert_eq!(pattern_onsets(&mut mix, session, begin, 144_000, block), [located, Vec::<i64>::new()]);
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn sequencer_step_pitch_transposes_only_that_hit_and_keeps_the_assigned_pad() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-drum-step-pitch").unwrap();
    let (mut harness, track) = pattern_kit(&root);
    let original = root.join("Pure tone.wav");
    wav(&original, &[(440.0, 0.7)]);
    let assigned = harness.state_mut().engine.execute("mix.drum_pad_load", &json!({"track":track,"note":36,"path":original})).unwrap();
    std::fs::remove_file(original).unwrap();
    harness.run_steps(2);
    for step in [1, 3] {
        harness.get_by_role_and_label(Role::Button, &format!("Step {step} for Pad 36")).click();
        harness.run_steps(2);
    }
    let cells = pattern_cells(harness.state().engine.session(), track);
    harness.get_by_role_and_label(Role::Button, "Step Settings for Pad 36").click();
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::SpinButton, "Step Number for Pad 36").set_value_accesskit(3.0);
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::SpinButton, "Pitch (semitones) for Pad 36").set_value_accesskit(12.0);
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::CheckBox, "Play Step Pattern").click();
    harness.run_steps(2);
    let path = root.join("Pitched steps.scraft");
    harness.state_mut().engine.execute("session.save_as", &json!({"path":path})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path":path})).unwrap();
    reopened.execute("mix.record_arm", &json!({"track":track,"value":true})).unwrap();
    let session = reopened.session();
    let instrument = session.track(track).unwrap().instrument.as_ref().unwrap();
    let sample = drum_samples(instrument).find(|(layer, _)| layer.note == 36).unwrap().1;
    assert_eq!(Some(sample.source.0), assigned["source"].as_u64());
    assert_eq!(pattern_cells(session, track), cells);

    let check_pitch = |wave: &[f32], pitch, other| {
        assert!(amplitude(wave, pitch) > 0.08);
        assert!(amplitude(wave, other) < 0.008);
    };
    for block in [127, 1_021] {
        let mut mix = MixEngine::new(48_000.0, block);
        let mut position = 0;
        let mut output = vec![vec![0.0; block]; 2];
        let mut recorded = Vec::new();
        while position < 14_400 {
            let frames = block.min((14_400 - position) as usize);
            mix.render(session, position, frames, &mut output);
            recorded.extend_from_slice(&output[0][..frames]);
            position += frames as i64;
        }
        check_pitch(&recorded[..2_400], 440.0, 880.0);
        assert!(recorded[4_800..12_000].iter().all(|&sample| sample == 0.0));
        check_pitch(&recorded[12_000..14_400], 880.0, 440.0);
    }
    check_pitch(&hit(session, 36, 100)[0], 440.0, 880.0);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn sequencer_step_pan_places_individual_hits_left_center_and_right() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-drum-step-pan").unwrap();
    let (mut harness, track) = pattern_kit(&root);
    let original = root.join("Centered pulse.wav");
    let mut pulse = vec![0.0; 32];
    pulse[..8].fill(0.75);
    let pcm = AudioBuffer { sample_rate: 48_000, channels: vec![pulse] };
    std::fs::write(&original, craft_audio::encode(&pcm, &EncodeOptions::new(EncodeFormat::Wav)).unwrap()).unwrap();
    harness.state_mut().engine.execute("mix.drum_pad_load", &json!({"track":track, "note":36, "path":original})).unwrap();
    std::fs::remove_file(original).unwrap();
    harness.run_steps(2);
    for step in [1, 3, 5] {
        harness.get_by_role_and_label(Role::Button, &format!("Step {step} for Pad 36")).click();
        harness.run_steps(2);
    }
    let cells = pattern_cells(harness.state().engine.session(), track);
    harness.get_by_role_and_label(Role::Button, "Step Settings for Pad 36").click();
    harness.run_steps(2);
    for (step, pan) in [(1, -100), (5, 100)] {
        harness.get_by_role_and_label(Role::SpinButton, "Step Number for Pad 36").set_value_accesskit(f64::from(step));
        harness.run_steps(2);
        harness.get_by_role_and_label(Role::SpinButton, "Pan (%) for Pad 36").set_value_accesskit(f64::from(pan));
        harness.run_steps(2);
    }
    harness.get_by_role_and_label(Role::CheckBox, "Play Step Pattern").click();
    harness.run_steps(2);
    let path = root.join("Panned hits.scraft");
    harness.state_mut().engine.execute("session.save_as", &json!({"path": path})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path": path})).unwrap();
    reopened.execute("mix.record_arm", &json!({"track": track, "value": true})).unwrap();
    let session = reopened.session();
    assert_eq!(pattern_cells(session, track), cells);
    for block in [127, 997] {
        let mut mix = MixEngine::new(48_000.0, block);
        assert_eq!(pattern_onsets(&mut mix, session, 0, 25_000, block), [vec![0, 12_000], vec![12_000, 24_000]]);
    }
    let live = hit(session, 36, 100);
    assert_eq!(live[0], live[1]);
    assert!(live[0].iter().any(|sample| sample.abs() > 0.05));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn export_pattern_midi_keeps_rows_velocities_timing_and_selected_length() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-drum-pattern-midi").unwrap();
    let path = root.join("Sequencer.mid");
    let (mut harness, _track) = pattern_kit(&root);
    let output = path.clone();
    harness.state_mut().services.pick_save = Some(Box::new(move |purpose, suggested| {
        assert_eq!(purpose, "file.export_drum_pattern");
        assert_eq!(suggested, Path::new("Drum Pattern.mid"));
        Some(output.clone())
    }));
    for (note, step) in [(36, 1), (36, 4), (38, 2), (38, 3)] {
        harness.get_by_role_and_label(Role::Button, &format!("Step {step} for Pad {note}")).click();
        harness.run_steps(2);
    }
    harness.get_by_role_and_label(Role::SpinButton, "Swing (%) for Pad 36").set_value_accesskit(75.0);
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::Button, "Subdivision for Pad 38 · 1/16").click();
    harness.run_steps(2);
    harness.get_by_label("1/8 triplet").click();
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::SpinButton, "Timing Offset (ticks) for Pad 38").set_value_accesskit(-40.0);
    harness.run_steps(2);
    for (note, step, velocity) in [(36, 4.0, 79.0), (38, 2.0, 53.0)] {
        let header = format!("Step Settings for Pad {note}");
        harness.get_by_role_and_label(Role::Button, &header).click();
        harness.run_steps(2);
        harness.get_by_role_and_label(Role::SpinButton, &format!("Step Number for Pad {note}")).set_value_accesskit(step);
        harness.run_steps(2);
        harness.get_by_role_and_label(Role::SpinButton, &format!("Velocity for Pad {note}")).set_value_accesskit(velocity);
        harness.run_steps(2);
        harness.get_by_role_and_label(Role::Button, &header).click();
        harness.run_steps(2);
    }
    harness.get_by_role_and_label(Role::SpinButton, "Export Bars").set_value_accesskit(2.0);
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::Button, "Export Pattern MIDI…").click();
    harness.run_steps(2);

    let bytes = std::fs::read(path).unwrap();
    let decoded = soundcraft_midi::read_smf_lenient(&bytes).unwrap();
    assert!(decoded.warnings.is_empty());
    assert_eq!((decoded.smf.format, decoded.smf.tracks.len(), decoded.end), (0, 1, 7_680));
    let notes = &decoded.smf.tracks[0].sequence.notes;
    assert!(notes.iter().all(|note| note.channel == 9 && note.end() < decoded.end));
    let events: Vec<_> = notes.iter().map(|note| (note.start, note.pitch, note.velocity)).collect();
    assert_eq!(
        events,
        [(0, 36, 100), (280, 38, 53), (600, 38, 100), (780, 36, 79), (3_840, 36, 100), (4_620, 36, 79), (5_400, 38, 53), (5_720, 38, 100)]
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn export_pattern_lane_audio_delivers_isolated_pads_with_common_start_and_length() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-drum-lane-audio").unwrap();
    let (mut harness, track) = pattern_kit(&root);
    let folder = root.join("Lane Audio");
    std::fs::create_dir(&folder).unwrap();
    let existing = folder.join("Kit - Pad 036.wav");
    std::fs::write(&existing, b"Existing file").unwrap();
    let time_reference = 48_000 * 3600;
    harness.state_mut().engine.session_mut().timecode_start = time_reference;
    let destination = folder.clone();
    harness.state_mut().services.pick_folder = Some(Box::new(move |_| Some(destination.clone())));
    for (note, step) in [(36, 1), (36, 5), (38, 3)] {
        harness.get_by_role_and_label(Role::Button, &format!("Step {step} for Pad {note}")).click();
        harness.run_steps(2);
    }
    let cells = pattern_cells(harness.state().engine.session(), track);
    harness.get_by_role_and_label(Role::SpinButton, "Export Bars").set_value_accesskit(2.0);
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::Button, "Export Lane Audio…").click();
    harness.run_steps(2);

    let files = std::fs::read_dir(&folder).unwrap().collect::<Result<Vec<_>, _>>().unwrap();
    assert_eq!(files.len(), 3);
    assert_eq!(std::fs::read(existing).unwrap(), b"Existing file");
    for (name, channel, expected) in [("036-2", 0, vec![0, 24_000, 96_000, 120_000]), ("038", 1, vec![12_000, 108_000])] {
        let path = folder.join(format!("Kit - Pad {name}.wav"));
        let bytes = std::fs::read(path).unwrap();
        let (info, audio) = craft_audio::decode(&bytes, Some("wav")).unwrap();
        assert_eq!(info.bwf.unwrap().time_reference, time_reference as u64);
        assert_eq!((audio.sample_rate, audio.channels.len(), audio.frames()), (48_000, 2, 192_000));
        assert!(audio.channels[1 - channel].iter().all(|sample| sample.abs() < 0.000_01));
        let mut was_active = false;
        let onsets: Vec<_> = audio.channels[channel]
            .iter()
            .enumerate()
            .filter_map(|(frame, sample)| {
                let active = sample.abs() > 0.05;
                let onset = active && !was_active;
                was_active = active;
                onset.then_some(frame)
            })
            .collect();
        assert_eq!(onsets, expected);
    }
    assert_eq!(pattern_cells(harness.state().engine.session(), track), cells);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn internal_delay_send_echoes_one_pad_while_the_other_remains_dry() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-drum-pad-delay").unwrap();
    let (mut harness, track) = pattern_kit(&root);
    for (note, step) in [(36, 1), (38, 2)] {
        harness.get_by_role_and_label(Role::Button, &format!("Step {step} for Pad {note}")).click();
        harness.run_steps(2);
    }
    harness.get_by_role_and_label(Role::SpinButton, "Delay Send (%) for Pad 36").set_value_accesskit(50.0);
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::CheckBox, "Play Step Pattern").click();
    harness.run_steps(2);
    let cells = pattern_cells(harness.state().engine.session(), track);
    let path = root.join("Delay kit.scraft");
    harness.state_mut().engine.execute("session.save_as", &json!({"path":path})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path":path})).unwrap();
    let session = reopened.session();
    assert_eq!(pattern_cells(session, track), cells);

    // The default 250 ms return is 12,000 frames. A 50% send into a 40% return
    // adds a 20% first echo, with the next echo attenuated by the 35% feedback.
    for block in [127, 997] {
        let mut mix = MixEngine::new(48_000.0, block);
        let mut pcm = [Vec::new(), Vec::new()];
        let mut buffer = vec![vec![0.0; block]; 2];
        let mut position = 0;
        while position < 30_000 {
            let count = block.min(30_000 - position);
            mix.render(session, position as i64, count, &mut buffer);
            for (channel, data) in pcm.iter_mut().zip(&buffer) {
                channel.extend_from_slice(&data[..count]);
            }
            position += count;
        }
        let [wet, dry] = &pcm;
        assert!(wet[0] > 0.2 && dry[6_000] > 0.2);
        assert!((wet[12_000] / wet[0] - 0.2).abs() < 0.000_1);
        assert!((wet[24_000] / wet[12_000] - 0.35).abs() < 0.000_1);
        assert!(wet[8..12_000].iter().all(|sample| sample.abs() < 0.000_01));
        assert!(dry[..6_000].iter().chain(&dry[6_008..]).all(|sample| sample.abs() < 0.000_01));
        mix.reset();
        assert!(pattern_onsets(&mut mix, session, 14_000, 30_000, block).iter().all(Vec::is_empty));
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn drum_pad_aux_output_routes_isolated_pcm_through_the_return_mixer() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-drum-aux").unwrap();
    let (mut harness, track) = pattern_kit(&root);
    let engine = &mut harness.state_mut().engine;
    engine.execute("mix.new_bus", &json!({"name":"Kick Isolation","format":"stereo"})).unwrap();
    let bus = engine.session().busses.iter().find(|entry| entry.name == "Kick Isolation").unwrap().id;
    engine.execute("track.new", &json!({"kind":"aux","format":"stereo","name":"Kick Return"})).unwrap();
    let aux = engine.session().track_by_name("Kick Return").unwrap().id;
    engine.execute("track.input", &json!({"track":aux,"input":"Kick Isolation"})).unwrap();
    engine.execute("mix.insert", &json!({"track":aux,"slot":0,"plugin":"gain","params":{"gain":-6.0}})).unwrap();
    harness.run_steps(2);

    for (note, step) in [(36, 3), (38, 1)] {
        harness.get_by_role_and_label(Role::Button, &format!("Step {step} for Pad {note}")).click();
        harness.run_steps(2);
    }
    harness.get_by_role_and_label(Role::CheckBox, "Play Step Pattern").click();
    harness.run_steps(2);
    let span = soundcraft_time::Range::new(0, 24_000);
    let baseline = soundcraft_mix::render_range(harness.state().engine.session(), span, 127);
    assert!(baseline[0][12_000] > 0.2 && baseline[1][0] > 0.2);

    harness.get_by_role_and_label(Role::ComboBox, "Pad Output").click();
    harness.run_steps(2);
    harness.get_by_label("Kick Isolation").click();
    harness.run_steps(2);
    let path = root.join("Routed kit.scraft");
    harness.state_mut().engine.execute("session.save_as", &json!({"path":path})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path":path})).unwrap();

    for block in [127, 997] {
        let combined = soundcraft_mix::render_range(reopened.session(), span, block);
        let isolated = soundcraft_mix::render_bus(reopened.session(), bus, span, block);
        assert!((isolated[0][12_000] - baseline[0][12_000]).abs() < 0.000_01);
        assert!(isolated[1].iter().all(|x| x.abs() < 0.000_01));
        assert!((combined[0][12_000] / baseline[0][12_000] - 10.0f32.powf(-6.0 / 20.0)).abs() < 0.000_2);
        assert_eq!(combined[1], baseline[1]);
    }
    reopened.execute("mix.mute", &json!({"track":aux,"value":true})).unwrap();
    let main = soundcraft_mix::render_range(reopened.session(), span, 127);
    assert!(main[0].iter().all(|x| x.abs() < 0.000_01));
    assert_eq!(main[1], baseline[1]);
    let route = soundcraft_model::plugin_aux::routes(&reopened.session().edit).find(|route| route.track == track).unwrap();
    assert_eq!((route.port, route.bus), (36, bus));
    std::fs::remove_dir_all(root).unwrap();
}
