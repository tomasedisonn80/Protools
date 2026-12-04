use super::*;
use soundcraft_model::{Clip, FileFormat, Speaker, TrackId};
use soundcraft_time::Range;

fn fixture() -> (Engine, TrackId) {
    let mut engine = Engine::default();
    engine.execute("setup.main_format", &json!({"format":"7.1.4"})).unwrap();
    engine.execute("track.new", &json!({"name":"Original object","format":"mono"})).unwrap();
    let track = engine.session().track_by_name("Original object").unwrap().id;
    engine.execute("track.object", &json!({"track":track,"object":true})).unwrap();
    let session = engine.session_mut();
    let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 1024]] };
    let source = crate::io::add_source(session, "Original signal", audio, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Original signal", source, 0, 0, 1024);
    session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
    (engine, track)
}

fn speaker_levels(engine: &Engine) -> Vec<(Speaker, f32)> {
    let session = engine.session();
    let audio = soundcraft_mix::render_range(session, Range::new(0, 1024), 128);
    session.main_format().speakers().iter().copied().zip(audio.into_iter().map(|channel| channel[200])).collect()
}

#[test]
fn an_object_stays_in_the_selected_front_speaker_zone_after_moving_to_the_rear() {
    let (mut engine, track) = fixture();
    engine.execute("mix.surround_pan", &json!({"track":track,"y":-1.0,"lfe_db":-6.0})).unwrap();
    let normal = speaker_levels(&engine);
    assert!(normal.iter().any(|(speaker, level)| speaker.azimuth().abs() > 90.0 && level.abs() > 0.05));
    engine.execute(ID, &json!({"track": track,"zone":"front"})).unwrap();
    let limited = speaker_levels(&engine);
    assert!(limited.iter().any(|(speaker, level)| SpeakerZone::Front.allows(*speaker) && level.abs() > 0.05));
    assert!(limited.iter().all(|(speaker, level)| SpeakerZone::Front.allows(*speaker) || level.abs() < 1e-8));
    let pan = engine.session().track(track).unwrap().mixer.surround.unwrap();
    assert_eq!(pan.y, -1.0);
    engine.execute(ID, &json!({"track": track,"zone":"all"})).unwrap();
    assert_eq!(speaker_levels(&engine), normal);
}

#[test]
fn object_extent_spreads_signal_without_moving_the_center_and_survives_reopen() {
    let (mut engine, track) = fixture();
    engine.execute("mix.surround_pan", &json!({"track":track,"x":0.0,"y":1.0,"z":0.25})).unwrap();
    let point = speaker_levels(&engine);
    let center = engine.session().track(track).unwrap().mixer.surround;
    engine.execute(ID, &json!({"track":track,"extent":0.85})).unwrap();
    let spread = speaker_levels(&engine);
    let count = |channels: &[(Speaker, f32)]| channels.iter().filter(|(_, level)| level.abs() > 0.025).count();
    assert!(count(&spread) > count(&point));
    assert_eq!(engine.session().track(track).unwrap().mixer.surround, center);
    let (bytes, _) = crate::io::session_bundle(engine.session()).unwrap();
    let mut reopened = Engine::default();
    crate::io::open_session_bytes(&mut reopened, "Wider object.scraftz", &bytes).unwrap();
    assert_eq!(ObjectPresentation::read(&reopened.session().edit, track).extent, 0.85);
    assert_eq!(reopened.session().track(track).unwrap().mixer.surround, center);
    assert_eq!(speaker_levels(&reopened), spread);
}
