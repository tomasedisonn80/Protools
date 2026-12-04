use super::*;
use soundcraft_playback::{Player, record::Recorder};

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn half_speed_recording_saves_continuous_device_samples_and_plays_an_octave_higher() {
    let root = Fixture(soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-HalfSpeed").unwrap());
    let mut app = SoundApp::new(crate::Engine::default(), None, crate::Services::default());
    app.run("session.new", json!({"name":"Half-speed capture","location":root.0})).unwrap();
    app.handle_transport(0.0);
    let track = TrackId(app.run("track.new", json!({"name":"Device tone","format":"mono"})).unwrap()["tracks"][0].as_u64().unwrap());
    app.run("track.input", json!({"track":track,"input":"In 1"})).unwrap();
    app.run("mix.record_arm", json!({"track":track,"value":true})).unwrap();
    let start = 2_000;
    app.run("edit.select", json!({"start":start})).unwrap();
    let (player, mut output) = Player::callback_fixture(app.engine.session_arc());
    let (recorder, mut input) = Recorder::callback_fixture(48_000, 1);
    app.player = Some(player);
    app.recorder = Some(recorder);
    let undo_before = app.engine.undo_history().len();
    app.run("options.record_half_speed", json!({"value":true})).unwrap();
    app.run("transport.record", json!({})).unwrap();
    app.handle_transport(0.0);
    assert!(app.engine.transport.recording, "{}", app.ui.status);
    assert_eq!(app.player.as_ref().unwrap().speed(), 0.5);
    let plan = app.take_plan.as_ref().unwrap();
    assert_eq!(plan.rate, 96_000);
    let file = plan.takes[0].path.clone();

    // The independent input and output callbacks see unmodified 48 kHz device samples.
    let tone: Vec<_> = (0..4_800).map(|frame| 0.4 * (frame as f32 * std::f32::consts::TAU / 128.0).sin()).collect();
    for block in tone.chunks_exact(480) {
        input(block);
        output(&mut [0.0; 960]);
        app.handle_transport(0.0);
    }
    assert_eq!(app.position(), start + 2_400);
    app.run("transport.stop", json!({})).unwrap();
    app.handle_transport(0.0);
    assert!(!app.engine.transport.recording);
    assert_eq!(app.player.as_ref().unwrap().speed(), 1.0);
    let (_, source) = craft_audio::decode(&std::fs::read(file).unwrap(), None).unwrap();
    assert_eq!(source.sample_rate, 96_000);
    assert_eq!(source.channels[0], tone);
    let [clip] = app.engine.session().track(track).unwrap().clips() else { panic!("expected one take") };
    assert_eq!((clip.start, clip.end()), (start, start + 2_400));
    assert_eq!(app.engine.undo_history().len(), undo_before + 1);

    app.run("transport.play", json!({"from":start})).unwrap();
    app.handle_transport(0.0);
    let mut playback = [0.0; 4_800];
    output(&mut playback);
    let left: Vec<_> = playback.iter().step_by(2).copied().collect();
    let crossings: Vec<_> = left.windows(2).enumerate().filter_map(|(frame, pair)| (pair[0] < 0.0 && pair[1] >= 0.0).then_some(frame)).collect();
    assert!(crossings.len() > 30);
    assert!(crossings.windows(2).skip(1).all(|pair| (63..=65).contains(&(pair[1] - pair[0]))), "twice the input frequency: {crossings:?}");
    app.run("transport.stop", json!({})).unwrap();
    app.handle_transport(0.0);
    app.run("edit.undo", json!({})).unwrap();
    assert!(app.engine.session().track(track).unwrap().clips().is_empty());
}
