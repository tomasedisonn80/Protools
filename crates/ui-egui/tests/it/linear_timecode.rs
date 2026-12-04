use craft_audio::{AudioBuffer, EncodeFormat, EncodeOptions};
use egui::{accesskit::Role, vec2};
use egui_kittest::{Harness, kittest::Queryable as _};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_playback::Player;
use soundcraft_time::{FrameRate, Range};
use soundcraft_ui_egui::{Services, SoundApp};

const RATE: usize = 48_000;

/// Recover biphase bits from sign-transition intervals, with no calls to the source encoder.
fn decode(pcm: &[f32], frame_samples: usize) -> Vec<(usize, [u8; 4])> {
    let edges: Vec<_> = std::iter::once(0)
        .chain(pcm.windows(2).enumerate().filter_map(|(index, pair)| (pair[0].is_sign_negative() != pair[1].is_sign_negative()).then_some(index + 1)))
        .collect();
    let half_bit = frame_samples as f64 / 160.0;
    let short = |duration: usize| (duration as f64 - half_bit).abs() < 1.1;
    let mut bits = Vec::new();
    let mut edge = 0;
    while edge + 1 < edges.len() {
        let duration = edges[edge + 1] - edges[edge];
        let one = short(duration);
        if one {
            if edge + 2 >= edges.len() {
                break;
            }
            assert!(short(edges[edge + 2] - edges[edge + 1]));
        } else {
            assert!((duration as f64 - 2.0 * half_bit).abs() < 1.1);
        }
        bits.push((edges[edge], u8::from(one)));
        edge += 1 + usize::from(one);
    }
    let sync = b"0011111111111101";
    bits.chunks_exact(80)
        .map(|word| {
            assert!(word[64..].iter().zip(sync).all(|(&(_, bit), &expected)| bit == expected - b'0'));
            let digit = |base: usize, width: usize| word[base..base + width].iter().enumerate().map(|(bit, &(_, value))| value << bit).sum::<u8>();
            let label = [48, 32, 16, 0].map(|start| digit(start, 4) + 10 * digit(start + 8, if start == 48 || start == 0 { 2 } else { 3 }));
            (word[0].0, label)
        })
        .collect()
}

#[test]
fn hardware_ltc_output_encodes_located_frame_labels_and_leaves_the_project_mix_clean() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-linear-timecode").unwrap();
    let wav = root.join("Original stereo pilot.wav");
    let pcm = AudioBuffer { sample_rate: RATE as u32, channels: vec![vec![0.1; 3 * RATE], vec![0.05; 3 * RATE]] };
    std::fs::write(&wav, craft_audio::encode(&pcm, &EncodeOptions::new(EncodeFormat::Wav)).unwrap()).unwrap();
    let mut engine = Engine::default();
    engine.execute("track.new", &json!({"name":"Pilot","kind":"audio","format":"stereo"})).unwrap();
    let track = engine.session().track_by_name("Pilot").unwrap().id;
    engine.execute("file.import_audio", &json!({"track":track,"path":wav,"at":0})).unwrap();
    engine.session_mut().frame_rate = FrameRate::Fps25;
    engine.session_mut().timecode_start = (3600 + 2 * 60 + 3) * RATE as i64;
    let (player, mut callback) = Player::callback_fixture(engine.session_arc());
    let mut app = SoundApp::new(engine, Some(player), Services::default());
    app.ui.show_playback_engine = true;
    let mut harness =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1400.0, 1120.0)).build_ui_state(
            |ui, app| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(4);
    let start = 2 * RATE as i64;
    let frame_samples = RATE / 25;
    let duration = frame_samples * 9 + 3;
    let span = Range::new(start, start + duration as i64);
    let project_before = soundcraft_mix::render_range(harness.state().engine.session(), span, 387);

    let mut record = |app: &SoundApp| {
        let player = app.player.as_ref().unwrap();
        player.play(start, Some(span.end), None);
        let mut output = vec![0.0; duration * 2];
        for chunk in output.chunks_mut(2 * 387) {
            callback(chunk);
        }
        player.stop();
        callback(&mut [0.0; 128]);
        output
    };
    let unassigned = record(harness.state());
    assert!(unassigned.chunks_exact(2).all(|f| f[0] > 0.055 && f[1] > 0.025));

    harness.get_by_label("Linear Timecode Output").click();
    harness.run_steps(3);
    harness.get_by_role_and_label(Role::ComboBox, "LTC Output Channel").click();
    harness.run_steps(2);
    harness.get_by_label("Hardware Output 2").click();
    harness.run_steps(3);
    let assigned = record(harness.state());
    let mut ltc = Vec::with_capacity(duration);
    for (first, second) in unassigned.chunks_exact(2).zip(assigned.chunks_exact(2)) {
        assert_eq!(first[0], second[0]);
        ltc.push(second[1]);
    }
    let frames = decode(&ltc, frame_samples);
    assert_eq!(frames.len(), 9);
    for (index, (sample, label)) in frames.into_iter().enumerate() {
        assert!(sample.abs_diff(index * frame_samples) <= 1);
        assert_eq!(label, [1, 2, 5, index as u8]);
    }
    assert_eq!(soundcraft_mix::render_range(harness.state().engine.session(), span, 997), project_before);

    // Leaving the route unassigned restores the normal right channel and the ordinary clock.
    harness.state_mut().run("setup.linear_timecode_output", json!({"channel":null})).unwrap();
    harness.run_steps(3);
    assert_eq!(record(harness.state()), unassigned);
    std::fs::remove_dir_all(root).unwrap();
}
