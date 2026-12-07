use super::{Range, SoundApp, json};
use soundcraft_engine::io::{Recording, Take};
use soundcraft_model::{AutoParam, Clip, FileFormat, renderer_inputs::PositionUpdate, surround_automation::SurroundLane};

#[test]
fn renderer_punch_commits_matching_audio_and_object_curves_with_one_undo() {
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
    app.run("setup.create_renderer_inputs", json!({})).unwrap();
    app.run("track.new", json!({"name":"Recorded object","format":"mono"})).unwrap();
    let target = app.engine.session().track_by_name("Recorded object").unwrap().id;
    app.run("mix.assign_renderer_object", json!({"track":target,"address":1})).unwrap();
    let original = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.125; 2_000]] };
    let session = app.engine.session_mut();
    let source = soundcraft_engine::io::add_source(session, "Original object", original, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Original object", source, 0, 0, 2_000);
    soundcraft_engine::edit::place_clip(session, target, clip);
    let param = AutoParam::parse(SurroundLane::LeftRight.id()).unwrap();
    let lane = session.track_mut(target).unwrap().lane_mut(&param);
    lane.set_point(0, -0.75);
    lane.set_point(2_000, -0.75);
    let before = app.engine.session_arc();

    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Renderer-Punch").unwrap();
    let take = dir.join("Recorded object.wav");
    let input = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![-0.25; 1_000]] };
    let opts = craft_audio::EncodeOptions::new(craft_audio::EncodeFormat::Wav);
    std::fs::write(&take, craft_audio::encode(&input, &opts).unwrap()).unwrap();
    let punch = Range::new(900, 1_400);
    app.record_start = 600;
    app.punch = Some(punch);
    app.take_plan = Some(Recording {
        start: 600,
        pass: None,
        punch: Some(punch),
        rate: 48_000,
        takes: vec![Take { track: target, path: take, channels: 1, split_mono: false }],
        regions: Vec::new(),
    });
    app.engine.transport.recording = true;
    app.start_play(600, None, None);
    app.receive_renderer_positions(vec![
        PositionUpdate { address: 1, sample: 898, position: [1.0, 1.0, 1.0] },
        PositionUpdate { address: 1, sample: 950, position: [-0.5, 0.0, 0.0] },
        PositionUpdate { address: 2, sample: 1_150, position: [1.0, 1.0, 1.0] },
        PositionUpdate { address: 1, sample: 1_150, position: [0.5, 1.0, 0.5] },
        PositionUpdate { address: 1, sample: 1_375, position: [0.75, -0.5, 1.0] },
        PositionUpdate { address: 1, sample: 1_405, position: [1.0, 1.0, 1.0] },
    ]);
    assert_eq!(app.engine.session(), before.as_ref());
    app.engine.transport.position = 1_500;
    app.run("transport.stop", json!({})).unwrap();
    app.handle_transport(0.0);
    let recorded = app.engine.session();
    let track = recorded.track(target).unwrap();
    assert_eq!(track.clips().iter().map(Clip::range).collect::<Vec<_>>(), [Range::new(0, 900), punch, Range::new(1_400, 2_000)]);
    assert_eq!(track.clips()[1].source_offset(), 300);
    let curve = track.lane(&param).unwrap();
    for (sample, expected) in [(899, -0.75), (900, -0.5), (1_050, 0.0), (1_150, 0.5), (1_399, 0.75), (1_400, -0.75)] {
        assert_eq!(curve.value_at(sample, 0.0), expected);
    }
    let position = SurroundLane::read_position(track, &recorded.edit, 1_150);
    assert_eq!([position.x, position.y, position.z], [0.5, 1.0, 0.5]);
    let rendered = soundcraft_mix::render_clips(recorded, target, Range::new(0, 2_000));
    assert!(rendered[0][..900].iter().all(|&sample| (sample - 0.125).abs() < 1e-5));
    assert!(rendered[0][900..1_400].iter().all(|&sample| (sample + 0.25).abs() < 1e-5));
    assert!(rendered[0][1_400..].iter().all(|&sample| (sample - 0.125).abs() < 1e-5));
    assert!(app.engine.undo());
    assert_eq!(app.engine.session(), before.as_ref());
    std::fs::remove_dir_all(dir).unwrap();
}
