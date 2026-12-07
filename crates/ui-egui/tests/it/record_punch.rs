use std::path::{Path, PathBuf};

use serde_json::json;
use soundcraft_engine::{
    Engine,
    io::{Recording, Take, place_recording},
};
use soundcraft_model::{ChannelFormat, ClipContent, Route, TrackKind};
use soundcraft_playback::record::{Recorder, TakeFiles};
use soundcraft_time::Range;

fn one_file(first: &Path, _: usize) -> PathBuf {
    first.to_path_buf()
}

#[test]
fn a_captured_punch_take_keeps_pre_punch_material_for_an_earlier_extension() {
    let dir = std::env::temp_dir().join(format!("soundcraft-captured-punch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("Audio Files")).unwrap();
    let path = dir.join("Audio Files/Punch.wav");

    let mut engine = Engine::default();
    let track = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Input"));
    let mixer = &mut engine.session_mut().track_mut(track).unwrap().mixer;
    mixer.input = Route::Hardware("In 1".into());
    mixer.record_arm = true;

    // The input runs before the punch: these two impulses are captured from the playback start.
    let mut input = vec![0.0; 700];
    input[120] = 0.75;
    input[600] = 0.6;
    let (mut recorder, mut callback) = Recorder::callback_fixture(48_000, 1);
    recorder.arm(vec![(track, vec![0], path.clone())], TakeFiles { samples: u64::MAX, part: one_file }).unwrap();
    callback(&input);
    let (takes, problem) = recorder.finish();
    assert_eq!(problem, None);
    assert_eq!(takes, vec![(track, path.clone())]);

    let take = Take { track, path: path.clone(), channels: 1, split_mono: false };
    let plan = Recording { start: 0, pass: None, punch: Some(Range::new(500, 700)), rate: 48_000, takes: vec![take], regions: Vec::new() };
    let clip = place_recording(&mut engine, &plan, vec![(track, path)])[0];
    let before = engine.session().find_clip(clip).unwrap().1.clone();
    let ClipContent::Audio { source, offset } = before.content else { panic!("audio") };
    assert_eq!((before.start, before.length, offset), (500, 200, 500));
    assert_eq!(engine.session().pool.get(source).unwrap().buffer.channels[0][120], 0.75, "capture wrote the pre-punch event");

    engine.execute("edit.trim_clip", &json!({"clip": clip, "start": 100})).unwrap();
    let (_, extended) = engine.session().find_clip(clip).unwrap();
    let ClipContent::Audio { offset, .. } = extended.content else { panic!("audio") };
    assert_eq!((extended.start, offset), (100, 100));
    assert!(extended.range().contains(120), "the earlier handle exposes the captured pre-punch event");
    assert_eq!(engine.session().pool.get(source).unwrap().buffer.channels[0][120], 0.75, "extending uses captured audio, not silence");
    std::fs::remove_dir_all(dir).unwrap();
}
