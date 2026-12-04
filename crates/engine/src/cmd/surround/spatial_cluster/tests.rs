use super::*;
use soundcraft_dsp::pan::{SpeakerPos, SurroundParams, surround_gains};
use soundcraft_model::{Clip, FileFormat, Session, TrackId};
use soundcraft_time::Range;

fn fixture() -> (Engine, TrackId) {
    let mut engine = Engine::default();
    engine.execute("setup.main_format", &json!({"format":"7.1.4"})).unwrap();
    engine.execute("track.new", &json!({"name":"Cluster input","format":"stereo"})).unwrap();
    let track = engine.session().track_by_name("Cluster input").unwrap().id;
    let session = engine.session_mut();
    let source = crate::io::add_source(
        session,
        "Original channel pulses",
        craft_audio::AudioBuffer {
            sample_rate: 48_000,
            channels: vec![[vec![0.25; 512], vec![0.0; 512]].concat(), [vec![0.0; 512], vec![0.5; 512]].concat()],
        },
        None,
        FileFormat::Wav,
    );
    let clip = Clip::audio(session.new_clip_id(), "Original channel pulses", source, 0, 0, 1024);
    session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
    engine.execute(ID, &json!({"track":track,"enabled":true,"anchor":{"x":0.1,"y":0.2,"z":0.25}})).unwrap();
    engine.execute(ID, &json!({"track":track,"channel":0,"position":{"x":-0.2,"y":0.25,"z":0.1}})).unwrap();
    engine.execute(ID, &json!({"track":track,"channel":1,"position":{"x":0.35,"y":-0.15,"z":0.2}})).unwrap();
    (engine, track)
}

fn read(engine: &Engine, track: TrackId) -> SpatialCluster {
    let session = engine.session();
    SpatialCluster::read(&session.edit, track, session.track(track).unwrap().format)
}

fn position(got: [f32; 3], expected: [f32; 3]) {
    for (i, (got, expected)) in got.into_iter().zip(expected).enumerate() {
        assert!((got - expected).abs() < 0.000_001, "axis {i}: {got} vs {expected}");
    }
}

fn routed(session: &Session, points: [[f32; 3]; 2]) -> Vec<Vec<f32>> {
    let pcm = soundcraft_mix::render_range(session, Range::new(0, 1024), 128);
    let speakers: Vec<_> =
        session.main_format().speakers().iter().map(|s| SpeakerPos { az: s.azimuth(), el: s.elevation(), lfe: s.is_lfe() }).collect();
    assert_eq!(pcm.len(), 12);
    for (i, [x, y, z]) in points.into_iter().enumerate() {
        let mut gains = [0.0; 12];
        surround_gains(&speakers, &SurroundParams { x, y, z, divergence: 0.0, center: 1.0 }, &mut gains);
        let level = [0.25, 0.5][i];
        let sample = [200, 800][i];
        for (channel, gain) in gains.into_iter().enumerate() {
            assert!((pcm[channel][sample] - gain * level).abs() < 0.000_01, "source {i}, speaker {channel}");
        }
    }
    pcm
}

#[test]
fn moving_a_cluster_translates_linked_channels_and_an_unlinked_channel_moves_independently() {
    let (mut engine, track) = fixture();
    let original = read(&engine, track);
    let original_pcm = routed(engine.session(), [[-0.1, 0.45, 0.35], [0.45, 0.05, 0.45]]);
    engine.execute(ID, &json!({"track":track,"anchor":{"x":0.2,"y":0.1}})).unwrap();
    let moved = read(&engine, track);
    assert_eq!(moved.channels, original.channels);
    assert_ne!(routed(engine.session(), [[0.0, 0.35, 0.35], [0.55, -0.05, 0.45]]), original_pcm);
    engine.execute(ID, &json!({"track":track,"channel":1,"linked":false})).unwrap();
    let unlinked = read(&engine, track);
    position(unlinked.position(1).unwrap(), moved.position(1).unwrap());
    engine.execute(ID, &json!({"track":track,"anchor":{"x":-0.2}})).unwrap();
    position(read(&engine, track).position(1).unwrap(), [0.55, -0.05, 0.45]);
    engine.execute(ID, &json!({"track":track,"channel":1,"position":{"x":0.8,"z":0.65}})).unwrap();
    routed(engine.session(), [[-0.4, 0.35, 0.35], [0.8, -0.05, 0.65]]);
    let original = read(&engine, track);
    assert!(engine.execute(ID, &json!({"track":track,"anchor":{"x":0.5},"channel":2,"linked":false})).is_err());
    assert_eq!(read(&engine, track), original);
}

#[test]
fn rotating_a_cluster_changes_speaker_levels_without_rewriting_local_coordinates() {
    let (mut engine, track) = fixture();
    let original = read(&engine, track);
    let before = routed(engine.session(), [[-0.1, 0.45, 0.35], [0.45, 0.05, 0.45]]);
    engine.execute(ID, &json!({"track":track,"angle":90})).unwrap();
    let rotated = read(&engine, track);
    assert_eq!((rotated.anchor, rotated.channels), (original.anchor, original.channels));
    position(rotated.position(0).unwrap(), [0.35, 0.4, 0.35]);
    position(rotated.position(1).unwrap(), [-0.05, -0.15, 0.45]);
    assert_ne!(routed(engine.session(), [[0.35, 0.4, 0.35], [-0.05, -0.15, 0.45]]), before);
    engine.execute(ID, &json!({"track":track,"channel":0,"position":{"y":0.4}})).unwrap();
    position(read(&engine, track).position(0).unwrap(), [0.5, 0.4, 0.35]);
    assert!(engine.undo());
    assert_eq!(read(&engine, track), rotated);
}

#[test]
fn width_scaling_preserves_depth_and_height_and_all_scale_values_survive_reopen() {
    let (mut engine, track) = fixture();
    let points = [[-0.3, 0.45, 0.35], [0.8, 0.05, 0.45]];
    engine.execute(ID, &json!({"track":track,"scale":{"x":2.0}})).unwrap();
    let width = read(&engine, track);
    for (index, expected) in points.into_iter().enumerate() {
        position(width.position(index).unwrap(), expected);
    }
    routed(engine.session(), points);
    engine.execute(ID, &json!({"track":track,"scale":{"y":1.5,"z":0.5}})).unwrap();
    let scaled = read(&engine, track);
    assert_eq!(scaled.scale, [2.0, 1.5, 0.5]);
    let points = [[-0.3, 0.575, 0.3], [0.8, -0.025, 0.35]];
    let pcm = routed(engine.session(), points);
    let (bytes, _) = crate::io::session_bundle(engine.session()).unwrap();
    let mut reopened = Engine::default();
    crate::io::open_session_bytes(&mut reopened, "Scaled stage.scraftz", &bytes).unwrap();
    assert_eq!(read(&reopened, track), scaled);
    assert_eq!(routed(reopened.session(), points), pcm);
}

#[test]
fn a_cluster_turns_once_per_bar_through_a_tempo_change_and_seeks_consistently() {
    use soundcraft_time::TICKS_PER_QUARTER;
    let (mut engine, track) = fixture();
    let first_beat = 25_600;
    let second_beat = 51_200;
    let second_bar = 4 * first_beat;
    let third_bar = second_bar + 4 * second_beat;
    let length = third_bar + 1024;
    let session = engine.session_mut();
    session.tempo.set_tempo(0, 112.5).unwrap();
    session.tempo.set_tempo(4 * TICKS_PER_QUARTER, 56.25).unwrap();
    let pulse = [vec![0.25; length as usize], vec![0.0; length as usize]].to_vec();
    let source = crate::io::add_source(
        session,
        "Original orbit signal",
        craft_audio::AudioBuffer { sample_rate: 48_000, channels: pulse },
        None,
        FileFormat::Wav,
    );
    let clip = Clip::audio(session.new_clip_id(), "Original orbit signal", source, 0, 0, length);
    session.track_mut(track).unwrap().playlist_mut().unwrap().clips = vec![clip];
    let stationary = read(&engine, track);
    let slice = |engine: &Engine, at, block| soundcraft_mix::render_range(engine.session(), Range::new(at, at + 257), block);
    let sample = |channels: &[Vec<f32>]| channels.iter().map(|channel| channel[0]).collect::<Vec<_>>();
    let reference = sample(&slice(&engine, 0, 128));
    assert!(reference.iter().any(|gain| gain.abs() > 0.02));
    engine.execute(ID, &json!({"track":track,"orbit":"bar"})).unwrap();
    for boundary in [0, second_bar, third_bar] {
        assert_eq!(sample(&slice(&engine, boundary, 128)), reference);
    }
    let turned = sample(&slice(&engine, first_beat, 128));
    assert_ne!(turned, reference);
    assert_eq!(sample(&slice(&engine, second_bar + second_beat, 128)), turned);
    let shifted = second_bar + second_beat + 3;
    assert_eq!(slice(&engine, shifted, 257), slice(&engine, shifted, 47));
    let active = read(&engine, track);
    assert_eq!((active.anchor, active.angle, active.channels), (stationary.anchor, stationary.angle, stationary.channels));
    engine.execute(ID, &json!({"track":track,"orbit":"stationary"})).unwrap();
    assert_eq!(sample(&slice(&engine, first_beat, 128)), reference);
    assert_eq!(read(&engine, track), stationary);
}
