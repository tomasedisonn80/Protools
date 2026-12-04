use super::*;
use soundcraft_model::{Clip, FileFormat, Speaker};
use soundcraft_time::Range;

#[test]
fn committing_automatic_height_matches_multichannel_pcm_and_exposes_an_editable_lane() {
    let mut engine = Engine::default();
    engine.execute("setup.main_format", &json!({"format":"7.1.4"})).unwrap();
    engine.execute("track.new", &json!({"name":"Elevation signal","format":"mono"})).unwrap();
    let track = engine.session().track_by_name("Elevation signal").unwrap().id;
    let session = engine.session_mut();
    let data = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 4096]] };
    let source = crate::io::add_source(session, "Elevation signal", data, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Elevation signal", source, 0, 0, 4096);
    session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
    for (at, value) in [(0, -1.0), (3072, 1.0)] {
        engine.execute("automation.set_point", &json!({"track":track,"param":SurroundLane::LeftRight.id(),"at":at,"value":value})).unwrap();
    }
    engine.execute("mix.surround_pan", &json!({"track":track,"y":0.25,"height_mode":"edges_rise"})).unwrap();
    let original = soundcraft_mix::render_range(engine.session(), Range::new(0, 4096), 127);
    let result = engine.execute(COMMAND, &json!({"track":track})).unwrap();
    assert_eq!(result["points"], 4);
    assert_eq!(HeightMode::read(&engine.session().edit, track), HeightMode::Manual);
    let param = AutoParam::parse(SurroundLane::Height.id()).unwrap();
    let lane = engine.session().track(track).unwrap().lane(&param).unwrap();
    assert_eq!(
        lane.points,
        [
            AutomationPoint { at: 0, value: 1.0 },
            AutomationPoint { at: 1152, value: 0.25 },
            AutomationPoint { at: 1920, value: 0.25 },
            AutomationPoint { at: 3072, value: 1.0 },
        ]
    );
    let actual = soundcraft_mix::render_range(engine.session(), Range::new(0, 4096), 1024);
    let distance = original.iter().flatten().zip(actual.iter().flatten()).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
    assert!(distance < 1e-6, "peak sample change {distance}");
    engine.execute("automation.set_point", &json!({"track":track,"param":SurroundLane::Height.id(),"at":1536,"value":1.0})).unwrap();
    let edited = soundcraft_mix::render_range(engine.session(), Range::new(0, 4096), 1024);
    let speakers = engine.session().main_format().speakers();
    let overhead = [Speaker::Ltf, Speaker::Rtf, Speaker::Ltr, Speaker::Rtr];
    let power = |pcm: &[Vec<f32>]| {
        speakers.iter().zip(pcm).filter(|(speaker, _)| overhead.contains(speaker)).map(|(_, samples)| samples[1536].powi(2)).sum::<f32>()
    };
    assert!(power(&edited) > power(&original) + 0.02);
}
