use std::sync::Arc;

use craft_audio::AudioBuffer;
use egui::{accesskit::Role, vec2};
use egui_kittest::{Harness, kittest::Queryable as _};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::{ChannelFormat, Clip, SourceAudio, SourceId, TrackKind};
use soundcraft_playback::{Player, record::Recorder};
use soundcraft_time::FrameRate;
use soundcraft_ui_egui::{Services, SoundApp};

const FRAME: usize = 48_000 / 25;
const HALF_BIT: usize = FRAME / 160;

/// Generate forward 25 fps LTC waveforms independently of the product encoder.
fn biphase(frame_numbers: &[u8], selected_channel: usize) -> Vec<f32> {
    let mut pulse = 0.31;
    let mut output = Vec::new();
    for &number in frame_numbers {
        let mut bits = [false; 80];
        for (start, digit) in [(0, number % 10), (8, number / 10), (48, 1)] {
            for i in 0..4 {
                bits[start + i] = digit & (1 << i) != 0;
            }
        }
        for (bit, &digit) in bits[64..].iter_mut().zip(b"0011111111111101") {
            *bit = digit == b'1';
        }
        bits[59] = !bits.iter().filter(|&&one| one).count().is_multiple_of(2);
        for one in bits {
            pulse = -pulse;
            let end = if one { -pulse } else { pulse };
            for part in [pulse, end] {
                for _ in 0..HALF_BIT {
                    let mut stereo = [0.0; 2];
                    stereo[selected_channel] = part;
                    output.extend_from_slice(&stereo);
                }
            }
            pulse = end;
        }
    }
    output
}

#[test]
fn hardware_ltc_input_locks_to_adjacent_frames_and_surfaces_a_discontinuity() {
    let mut engine = Engine::default();
    let session = engine.session_mut();
    session.frame_rate = FrameRate::Fps25;
    session.timecode_start = 3600 * 48_000;
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
    let mut pilot = vec![0.0; 24 * FRAME];
    pilot[8 * FRAME..8 * FRAME + 32].fill(0.7);
    pilot[22 * FRAME..22 * FRAME + 32].fill(-0.7);
    let source = SourceId(1);
    session.pool.insert(source, Arc::new(SourceAudio::new(AudioBuffer { sample_rate: 48_000, channels: vec![pilot] })));
    let clip = session.new_clip_id();
    session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::audio(clip, "Original lock cues", source, 0, 0, (24 * FRAME) as i64));

    let (player, mut output) = Player::callback_fixture(engine.session_arc());
    let (recorder, mut input) = Recorder::callback_fixture(48_000, 2);
    let mut app = SoundApp::new(engine, Some(player), Services::default());
    app.recorder = Some(recorder);
    app.ui.show_playback_engine = true;
    let mut harness =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1400.0, 1120.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(4);
    harness.get_by_label("Linear Timecode Input").click();
    harness.run_steps(3);
    harness.get_by_role_and_label(Role::CheckBox, "Use Linear Timecode for Online Transport").click();
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::SpinButton, "LTC Input Channel").set_value_accesskit(2.0);
    harness.run_steps(3);
    assert_eq!(harness.state_mut().run("setup.linear_timecode_input", json!({})).unwrap()["channel"], 2);
    harness.state_mut().run("options.transport_online", json!({"value":true})).unwrap();
    harness.state_mut().run("transport.play", json!({})).unwrap();
    harness.run_steps(2);

    let alternate = biphase(&[2, 3, 4, 5], 0);
    for block in alternate.chunks(2 * 257) {
        input(block);
    }
    harness.run_steps(2);
    output(&mut [0.0; 64]);
    assert!(!harness.state().player.as_ref().unwrap().is_playing());

    let stream = biphase(&[6, 7, 20, 21, 22], 1);
    let mut offset = 0;
    let mut feed_frames = |through: usize| {
        let end = (through * FRAME + 1) * 2;
        for block in stream[offset..end].chunks(2 * 257) {
            input(block);
        }
        offset = end;
    };
    feed_frames(1);
    harness.run_steps(2);
    output(&mut [0.0; 64]);
    assert!(!harness.state().player.as_ref().unwrap().is_playing());

    feed_frames(2);
    harness.run_steps(2);
    let mut pcm = [0.0; 128];
    output(&mut pcm);
    assert!(pcm[0] > 0.25, "playback starts on the frame 8 cue");
    assert!(harness.state().ui.status.contains("01:00:00:07"));

    feed_frames(3);
    harness.run_steps(2);
    output(&mut pcm);
    let player = harness.state().player.as_ref().unwrap();
    assert!(!player.is_playing());
    assert!(player.position() < (20 * FRAME) as i64);
    assert!(harness.state().ui.status.contains("Linear Timecode discontinuity"));

    feed_frames(4);
    harness.run_steps(2);
    output(&mut pcm);
    assert!(pcm[0] < -0.25, "playback reacquires at the frame 22 cue");
    assert!(harness.state().ui.status.contains("01:00:00:21"));
}

#[test]
fn picture_reference_presents_the_external_frame_and_holds_it_on_loss() {
    use soundcraft_ui_egui::video_track::MovieKey;

    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-picture-reference").unwrap();
    let path = root.join("Original frame reference.mov");
    let clock = soundcraft_video::isobmff::TimecodeConfig { timescale: 25, frame_duration: 1, frames_per_second: 25, ..Default::default() };
    std::fs::write(&path, soundcraft_video::synth::mjpeg_timecode_mov(25, clock, 0).unwrap()).unwrap();
    let mut engine = Engine::default();
    engine.execute("file.import_video", &json!({"path":path,"at":0,"import_audio":false})).unwrap();
    engine.session_mut().frame_rate = FrameRate::Fps25;
    engine.session_mut().timecode_start = 3600 * 48_000;
    engine.execute("setup.linear_timecode_input", &json!({"channel":2})).unwrap();
    let key = MovieKey::new(engine.session().videos[0].id, path.to_str().unwrap());
    let (player, _playback) = Player::callback_fixture(engine.session_arc());
    let (recorder, mut input) = Recorder::callback_fixture(48_000, 2);
    let mut app = SoundApp::new(engine, Some(player), Services::default());
    app.recorder = Some(recorder);
    app.ui.show_video = true;
    let mut harness =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1400.0, 900.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(3);
    harness.get_by_role_and_label(Role::CheckBox, "Reference Picture to Linear Timecode").click();
    harness.run_steps(3);
    assert!(harness.query_by_label("Waiting for picture reference").is_some());

    let signal = biphase(&[6, 7, 8, 9], 1);
    for chunk in signal[..(2 * FRAME + 1) * 2].chunks(2 * 257) {
        input(chunk);
    }
    harness.run_steps(2);
    assert!(harness.query_by_label("Picture reference locked at 01:00:00:08").is_some());

    let wait_frame = |harness: &mut Harness<'_, SoundApp>, expected| {
        for _ in 0..100 {
            if harness.state().video.current_frame(key) == Some(expected) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(3));
            harness.run_steps(1);
        }
        assert_eq!(harness.state().video.current_frame(key), Some(expected));
    };
    wait_frame(&mut harness, 8);
    for chunk in signal[(2 * FRAME + 1) * 2..(3 * FRAME + 1) * 2].chunks(2 * 257) {
        input(chunk);
    }
    wait_frame(&mut harness, 9);
    input(&vec![0.0; 4 * FRAME]);
    harness.run_steps(3);
    assert!(harness.query_by_label("Waiting for picture reference").is_some());
    assert_eq!(harness.state().video.current_frame(key), Some(9));
    assert_eq!(harness.state().position(), 0);
    assert!(!harness.state().player.as_ref().unwrap().is_playing());

    harness.get_by_role_and_label(Role::CheckBox, "Reference Picture to Linear Timecode").click();
    harness.run_steps(3);
    wait_frame(&mut harness, 0);
    std::fs::remove_dir_all(root).unwrap();
}
