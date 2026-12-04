use serde_json::json;
use soundcraft_engine::{Engine, autosave};
use soundcraft_model::{AutoParam, ChannelFormat, object_presentation, surround_automation::SurroundLane};

#[path = "../support/adm_wave_fixture.rs"]
mod fixture;

#[test]
fn adm_import_maps_interleaved_bed_and_object_audio_and_reopens_motion_lanes() {
    let folder = autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-BW64").unwrap();
    let master = folder.join("Master.bw64");
    std::fs::write(&master, fixture::mixed_master()).unwrap();
    let mut engine = Engine::default();
    let empty = engine.session().to_json().unwrap();
    let result = engine.execute("file.import_adm", &json!({"path":master,"at":48_000})).unwrap();
    assert_eq!(result["tracks"][1]["id"], "AO_1002");
    let bed = engine.session().tracks.iter().find(|track| track.name == "Music Bed").unwrap().id;
    let object = engine.session().tracks.iter().find(|track| track.name == "Traveling Tone").unwrap().id;
    assert!(engine.undo());
    assert_eq!(engine.session().to_json().unwrap(), empty);
    assert!(engine.redo());
    let path = folder.join("Mix.scraft");
    engine.execute("session.save_as", &json!({"path":path})).unwrap();
    std::fs::remove_file(&master).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path":path})).unwrap();
    let session = reopened.session();
    let track = session.track(bed).unwrap();
    assert_eq!(track.format, ChannelFormat::Stereo);
    let [clip] = track.clips() else { panic!("expected one bed clip") };
    assert_eq!((clip.start, clip.length, clip.source_offset()), (48_000, 9600, 0));
    let bed_source = clip.source().unwrap();
    let audio = session.pool.get(bed_source).unwrap();
    assert_eq!(audio.buffer.channels.iter().map(|channel| channel[4000]).collect::<Vec<_>>(), [0.5, -0.25]);
    assert_eq!(session.source(bed_source).unwrap().time_reference, 96_000);
    let track = session.track(object).unwrap();
    assert_eq!(track.format, ChannelFormat::Mono);
    assert!(object_presentation::is_object(&session.edit, object));
    assert!(session.edit.flag(&format!("adm.track.{object}=AO_1002")));
    let [clip] = track.clips() else { panic!("expected one object clip") };
    assert_eq!((clip.start, clip.length, clip.source_offset()), (50_400, 7200, 2400));
    let audio = session.pool.get(clip.source().unwrap()).unwrap();
    assert_eq!(audio.buffer.channels[0][2399..2402], [0.0, 0.125, 0.125]);
    let param = AutoParam::parse(SurroundLane::LeftRight.id()).unwrap();
    let x = track.automation.iter().find(|lane| lane.param == param).unwrap();
    assert_eq!(x.value_at(50_400, 0.0), -0.75);
    assert_eq!(x.value_at(52_799, 0.0), -0.75);
    assert_eq!(x.value_at(52_800, 0.0), 0.5);
    assert!((x.value_at(56_400, 0.0) - 0.0).abs() < 0.001);
    assert!((x.value_at(57_599, 0.0) + 0.5).abs() < 1e-5);
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn adm_chna_conflict_is_reported_without_changing_the_session() {
    let folder = autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-BW64-Reject").unwrap();
    let master = folder.join("Conflicting.bw64");
    let mut bytes = fixture::mixed_master();
    let at = bytes.windows(4).position(|tag| tag == b"chna").unwrap();
    bytes[at + 12..at + 14].copy_from_slice(&1_u16.to_le_bytes());
    std::fs::write(&master, bytes).unwrap();
    let mut engine = Engine::default();
    let before = engine.session().to_json().unwrap();
    let error = engine.execute("file.import_adm", &json!({"path":master})).unwrap_err().to_string();
    assert!(error.contains("ambiguous or conflicting physical channel"), "{error}");
    assert_eq!(engine.session().to_json().unwrap(), before);
    assert!(!engine.undo());
    std::fs::remove_dir_all(folder).unwrap();
}
