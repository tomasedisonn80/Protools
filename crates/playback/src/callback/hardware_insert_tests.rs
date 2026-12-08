use crate::{MeterSnapshot, Player};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackId, TrackKind, hardware_insert};
use std::sync::Arc;

const BLOCK_FRAMES: usize = 64;
const OUTPUTS: usize = 6;
const INPUTS: usize = 4;
const PULSE: usize = 9;

fn pulse(engine: &mut Engine, name: &str, channel: usize) -> TrackId {
    let s = engine.session_mut();
    s.edit.click = false;
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some(name));
    let mut samples = vec![vec![0.0; 2048]; 2];
    samples[channel][PULSE] = 0.25;
    let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: samples };
    let source = soundcraft_engine::io::add_source(s, "Original hardware-loop test pulse", audio, None, FileFormat::Wav);
    let clip = Clip::audio(s.new_clip_id(), "Pulse", source, 0, 0, 2048);
    soundcraft_engine::edit::place_clip(s, track, clip);
    track
}

fn assign(e: &mut Engine, track: TrackId, send: usize, input: usize, latency: usize) {
    e.execute("mix.hardware_insert", &json!({"track":track,"slot":0,"send":send,"return":input,"latency":latency})).unwrap();
}

/// Model the cable on the other side of the output callback. Returned samples enter through
/// the same input ring as capture from a physical device. No code under test can read the dry signal here.
fn cable(session: Arc<Session>, paths: &[(usize, usize, usize, f32)]) -> (Vec<[f32; OUTPUTS]>, MeterSnapshot) {
    const COUNT: usize = BLOCK_FRAMES * 5;
    let (player, mut callback) = Player::callback_fixture_with_channels(Arc::clone(&session), OUTPUTS as u16);
    player.update_session(session);
    let input = crate::record::InputRing::new(INPUTS, 48_000);
    player.set_input(Arc::clone(&input));
    player.play(0, None, None);
    let mut frames = Vec::with_capacity(COUNT);
    let mut scheduled = vec![[0.0; INPUTS]; COUNT * 2];
    input.push(&vec![0.0; (BLOCK_FRAMES + 1) * INPUTS]);
    for block in 0..COUNT / BLOCK_FRAMES {
        let mut rendered = [0.0; BLOCK_FRAMES * OUTPUTS];
        callback(&mut rendered);
        for (offset, frame) in rendered.chunks_exact(OUTPUTS).enumerate() {
            let absolute = block * BLOCK_FRAMES + offset;
            for &(send, input, delay, gain) in paths {
                for c in 0..2 {
                    scheduled[absolute + delay][input + c] += frame[send + c] * gain;
                }
            }
            frames.push(std::array::from_fn(|ch| frame[ch]));
        }
        let next = (block + 1) * BLOCK_FRAMES + 1;
        let input_frames: Vec<_> = scheduled[next..next + BLOCK_FRAMES].iter().flatten().copied().collect();
        input.push(&input_frames);
    }
    (frames, player.meters())
}

#[test]
fn hardware_insert_round_trip_reaches_the_next_insert_and_reopens_with_the_same_ports() {
    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let dir = Scratch(soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-hardware-loop").unwrap());
    let mut engine = Engine::default();
    let audio = pulse(&mut engine, "External voice", 0);
    assign(&mut engine, audio, 3, 1, BLOCK_FRAMES);
    engine.execute("mix.insert", &json!({"track":audio,"slot":1,"plugin":"invert"})).unwrap();
    let document = dir.0.join("Loop.sc");
    engine.execute("session.save_as", &json!({"path":document})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path":document})).unwrap();
    let track = reopened.session().track(audio).unwrap();
    let assignment = hardware_insert::Ports::of(track.mixer.inserts[0].as_ref().unwrap()).unwrap();
    assert_eq!(assignment, hardware_insert::Ports { send: 2, input: 0, latency: BLOCK_FRAMES });
    assert_eq!(track.mixer.inserts[1].as_ref().unwrap().plugin, "invert");

    let (pcm, meters) = cable(reopened.session_arc(), &[(2, 0, BLOCK_FRAMES, 0.5)]);
    assert_eq!(pcm[PULSE][2], 0.25, "untouched signal left on the dedicated send before invert");
    assert_eq!(pcm[PULSE][0], 0.0, "dry program must not appear in the main mix");
    assert_eq!(pcm[PULSE + BLOCK_FRAMES][0], -0.125, "the downstream insert inverted the attenuated return");
    assert_eq!(pcm.iter().filter(|frame| frame[0].abs() > 1.0e-6).count(), 1);
    assert_eq!(meters.tracks[&audio].hardware_insert, Some((0, true)));

    let (player, mut callback) = Player::callback_fixture_with_channels(reopened.session_arc(), OUTPUTS as u16);
    player.update_session(reopened.session_arc());
    let missing = crate::record::InputRing::new(1, 48_000);
    missing.push(&[0.9; BLOCK_FRAMES + 1]);
    player.set_input(missing);
    player.play(0, None, None);
    let mut output = [1.0; BLOCK_FRAMES * OUTPUTS];
    callback(&mut output);
    assert!(output.iter().all(|&sample| sample == 0.0));
    assert_eq!(player.meters().tracks[&audio].hardware_insert, Some((0, false)));
}

#[test]
fn hardware_insert_round_trip_compensates_two_independent_physical_paths() {
    let mut engine = Engine::default();
    let left = pulse(&mut engine, "Fast loop", 0);
    let right = pulse(&mut engine, "Slow loop", 1);
    let fast = BLOCK_FRAMES;
    let slow = 2 * BLOCK_FRAMES + 13;
    assign(&mut engine, left, 3, 1, fast);
    assign(&mut engine, right, 5, 3, slow);
    let paths = [(2, 0, fast, 0.5), (4, 2, slow, 0.25)];
    engine.session_mut().edit.delay_compensation = false;
    let (off, _) = cable(engine.session_arc(), &paths);
    assert_eq!(off[PULSE + fast][0], 0.125);
    assert_eq!(off[PULSE + fast][1], 0.0);
    assert_eq!(off[PULSE + slow][0], 0.0);
    assert_eq!(off[PULSE + slow][1], 0.0625);

    engine.session_mut().edit.delay_compensation = true;
    let (on, meters) = cable(engine.session_arc(), &paths);
    assert_eq!(&on[PULSE + fast][..2], &[0.0; 2]);
    assert_eq!(&on[PULSE + slow][..2], &[0.125, 0.0625]);
    assert_eq!(meters.tracks[&left].delay.unwrap().reported, fast);
    assert_eq!(meters.tracks[&left].delay.unwrap().compensation, slow - fast);
    assert_eq!(meters.tracks[&right].delay.unwrap().reported, slow);
    assert_eq!(meters.tracks[&right].delay.unwrap().compensation, 0);
}
