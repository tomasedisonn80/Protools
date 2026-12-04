use super::*;
use soundcraft_model::{Clip, FileFormat, Speaker};
use soundcraft_time::Range;

#[test]
fn writes_a_one_second_glide_from_the_playhead_and_replays_the_same_motion_after_reopen() {
    let mut engine = Engine::default();
    engine.execute("setup.main_format", &json!({"format":"5.1"})).unwrap();
    engine.execute("track.new", &json!({"name":"Glide fixture","format":"mono"})).unwrap();
    let id = engine.session().track_by_name("Glide fixture").unwrap().id;
    engine.execute("mix.surround_pan", &json!({"track":id,"x":-1.0,"y":1.0})).unwrap();
    let session = engine.session_mut();
    let data = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 56_000]] };
    let source = crate::io::add_source(session, "Glide fixture", data, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Glide fixture", source, 0, 0, 56_000);
    session.track_mut(id).unwrap().playlist_mut().unwrap().clips.push(clip);

    let command = json!({"track":id,"seconds":1.0,"x":-1.0,"y":-1.0});
    assert!(engine.execute(ID, &command).is_err());
    assert!(engine.session().track(id).unwrap().automation.is_empty());
    engine.transport.playing = true;
    engine.transport.position = 4800;
    let response = engine.execute(ID, &command).unwrap();
    assert_eq!(response["start"], 4800);
    assert_eq!(response["end"], 52_800);
    let param = AutoParam::parse(SurroundLane::FrontBack.id()).unwrap();
    let points = &engine.session().track(id).unwrap().lane(&param).unwrap().points;
    assert_eq!(points.iter().map(|point| (point.at, point.value)).collect::<Vec<_>>(), [(4799, 1.0), (4800, 1.0), (52_800, -1.0)]);

    let rendered = soundcraft_mix::render_range(engine.session(), Range::new(0, 56_000), 127);
    let speakers = engine.session().main_format().speakers();
    let channel = |speaker| speakers.iter().position(|item| *item == speaker).unwrap();
    let (left, rear) = (channel(Speaker::L), channel(Speaker::Ls));
    assert!(rendered[left][4800] > 0.24 && rendered[rear][4800] < 0.001);
    assert!(rendered[left][28_800] > 0.04 && rendered[rear][28_800] > 0.04);
    assert!(rendered[rear][52_800] > 0.24 && rendered[left][52_800] < 0.001);

    let (bytes, _) = crate::io::session_bundle(engine.session()).unwrap();
    let mut reopened = Engine::default();
    crate::io::open_session_bytes(&mut reopened, "Glide.scraftz", &bytes).unwrap();
    assert_eq!(soundcraft_mix::render_range(reopened.session(), Range::new(0, 56_000), 1024), rendered);
}
