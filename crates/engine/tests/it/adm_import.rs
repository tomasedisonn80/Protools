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

#[test]
fn adm_motion_only_rebases_automation_without_replacing_trimmed_dialogue() {
    use craft_audio::AudioBuffer;
    use soundcraft_model::{Clip, FileFormat, TrackKind};
    let folder = autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-ADM-Motion").unwrap();
    let master = folder.join("Motion.bw64");
    std::fs::write(&master, fixture::mixed_master()).unwrap();
    let mut engine = Engine::default();
    let track_id;
    let param = AutoParam::parse(SurroundLane::LeftRight.id()).unwrap();
    {
        let session = engine.session_mut();
        let source = soundcraft_engine::io::add_source(
            session,
            "Dialogue.wav",
            AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.375; 16_000]] },
            None,
            FileFormat::Wav,
        );
        track_id = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Dialogue"));
        let id = session.new_clip_id();
        soundcraft_engine::edit::place_clip(session, track_id, Clip::audio(id, "Trimmed line".into(), source, 997, 49_000, 10_000));
        let lane = session.track_mut(track_id).unwrap().lane_mut(&param);
        for (time, value) in [(49_000, 0.1), (51_000, 0.25), (59_000, 0.5)] {
            lane.set_point(time, value);
        }
    }
    let before = engine.session().clone();
    let args = json!({"path":master,"at":48_000,"targets":[{"part":1,"track":track_id}]});
    let report = engine.execute("file.apply_adm_motion", &args).unwrap();
    assert_eq!((report["tracks"][0]["start"].as_i64(), report["tracks"][0]["end"].as_i64()), (Some(50_400), Some(57_600)));
    let after = engine.session();
    assert_eq!(serde_json::to_value(&after.sources).unwrap(), serde_json::to_value(&before.sources).unwrap());
    let old = before.track(track_id).unwrap();
    let current = after.track(track_id).unwrap();
    assert_eq!(serde_json::to_value(current.clips()).unwrap(), serde_json::to_value(old.clips()).unwrap());
    let previous = old.lane(&param).unwrap();
    let result = current.lane(&param).unwrap();
    for sample in [49_000, 50_100, 50_399, 57_600, 58_100, 59_000] {
        assert!((result.value_at(sample, 0.0) - previous.value_at(sample, 0.0)).abs() < 1e-6);
    }
    assert_eq!(result.value_at(50_400, 0.0), -0.75);
    assert_eq!(result.value_at(52_800, 0.0), 0.5);
    assert!(engine.undo());
    assert_eq!(engine.session().to_json().unwrap(), before.to_json().unwrap());
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn linked_adm_master_reopens_logical_channels_and_reports_a_missing_original() {
    let folder = autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-ADM-Link").unwrap();
    let master = folder.join("Delivery.bw64");
    let fixture_bytes = fixture::mixed_master();
    std::fs::write(&master, &fixture_bytes).unwrap();
    let session = folder.join("Editing.scraft");
    let portable = folder.join("Portable/Copy.scraft");
    let mut engine = Engine::default();
    let imported = engine.execute("file.import_adm", &json!({"path":master,"link_media":true})).unwrap();
    assert_eq!(imported["tracks"].as_array().unwrap().len(), 2);
    assert!(engine.session().sources.iter().all(|source| std::path::Path::new(&source.path) == master));
    let written = engine.execute("session.save_as", &json!({"path":session})).unwrap();
    assert_eq!(written["audio_files_written"], 0);
    assert!(!folder.join("Audio Files").exists());
    let mut fresh = Engine::default();
    assert!(fresh.execute("session.open", &json!({"path":session})).unwrap()["missing"].as_array().unwrap().is_empty());
    let bed = fresh.session().sources.iter().find(|source| source.name == "Music Bed").unwrap();
    let bed_audio = fresh.session().pool.get(bed.id).unwrap();
    assert_eq!((bed_audio.buffer.channels[0][4000], bed_audio.buffer.channels[1][4000]), (0.5, -0.25));
    let object = fresh.session().sources.iter().find(|source| source.name == "Traveling Tone").unwrap();
    let object_audio = fresh.session().pool.get(object.id).unwrap();
    assert_eq!(object_audio.buffer.channels[0][4000], 0.125);
    fresh.execute("session.save_copy", &json!({"path":portable})).unwrap();
    assert_eq!(std::fs::read(&master).unwrap(), fixture_bytes);
    let moved = folder.join("Disconnected.bw64");
    std::fs::rename(&master, &moved).unwrap();
    let mut offline = Engine::default();
    let missing = offline.execute("session.open", &json!({"path":session})).unwrap();
    let entries = missing["missing"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert!(entries.iter().all(|entry| entry.as_str().unwrap().contains("restore the original ADM master")));
    assert!(offline.session().pool.get(bed.id).is_none());
    assert!(offline.execute("session.open", &json!({"path":portable})).unwrap()["missing"].as_array().unwrap().is_empty());
    let rendered_bed = offline.session().pool.get(bed.id).unwrap();
    assert_eq!((rendered_bed.buffer.channels[0][4000], rendered_bed.buffer.channels[1][4000]), (0.5, -0.25));
    let rendered_object = offline.session().pool.get(object.id).unwrap();
    assert_eq!(rendered_object.buffer.channels[0][4000], 0.125);
    std::fs::remove_dir_all(folder).unwrap();
}
