//! Original two-language scene for ADM tests. No third-party media.
use craft_audio::AudioBuffer;
use serde_json::json;
use soundcraft_engine::{Engine, edit, io};
use soundcraft_model::{AutoParam, ChannelFormat, Clip, FileFormat, TrackKind, surround_automation::SurroundLane};
use std::path::Path;

pub const FREQUENCIES: [u32; 4] = [310, 510, 710, 910];
pub const LEVELS: [f32; 4] = [0.1, 0.15, 0.23, 0.27];
pub const RATE: u32 = 48_000;
pub const START: i64 = 4_800;
pub const FRAMES: u64 = 4_800;

pub fn tone(sample: usize, channel: usize) -> f32 {
    LEVELS[channel] * (std::f64::consts::TAU * f64::from(FREQUENCIES[channel]) * sample as f64 / f64::from(RATE)).sin() as f32
}

pub fn plan(path: &Path) -> (Engine, serde_json::Value) {
    let mut engine = Engine::default();
    let session = engine.session_mut();
    session.name = "Original language scene".into();
    session.timecode_start = 96_000;
    let bed = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Shared Atmosphere"));
    let eng = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("English Dialogue"));
    let fra = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("French Dialogue"));
    for (track, channels) in [(bed, 0..2), (eng, 2..3), (fra, 3..4)] {
        if track != bed {
            session.edit.set_flag(&format!("object.{track}"), true);
        }
        let pcm = channels.map(|channel| (0..14_400).map(|i| tone(i, channel)).collect()).collect();
        let source = io::add_source(session, "Test tone.wav", AudioBuffer { sample_rate: RATE, channels: pcm }, None, FileFormat::Wav);
        let clip = session.new_clip_id();
        edit::place_clip(session, track, Clip::audio(clip, "Tone", source, 0, 0, 14_400));
    }
    let lane = session.track_mut(eng).unwrap().lane_mut(&AutoParam::parse(SurroundLane::LeftRight.id()).unwrap());
    lane.set_point(START, -0.25);
    lane.set_point(START + FRAMES as i64 / 2, 0.25);
    lane.set_point(START + FRAMES as i64 - 1, 0.);
    (
        engine,
        json!({"path":path,"start":START,"end":START + FRAMES as i64,"bed":bed,
            "dialogue":[{"track":eng,"language":"eng","name":"English"},{"track":fra,"language":"fra","name":"French"}]}),
    )
}
