use craft_audio::AudioBuffer;
use serde_json::json;
use soundcraft_engine::{Engine, autosave, edit, io};
use soundcraft_model::{AutoParam, ChannelFormat, Clip, FileFormat, TrackKind, surround_automation::SurroundLane};

#[test]
fn adm_export_preserves_sound_channel_order_motion_and_the_broadcast_start() {
    let folder = autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Export-ADM").unwrap();
    let path = folder.join("Delivered.wav");
    let mut engine = Engine::default();
    let (bed, object);
    {
        let session = engine.session_mut();
        session.name = "Edit & mix".into();
        session.timecode_start = 48_000;
        session.frame_rate = soundcraft_time::FrameRate::Fps25;
        bed = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Bed & Room"));
        object = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Moving FX"));
        session.edit.set_flag(&format!("object.{object}"), true);
        for (track, values) in [(bed, vec![0.25, -0.125]), (object, vec![0.5])] {
            let buffer = AudioBuffer { sample_rate: 48_000, channels: values.iter().map(|&value| vec![value; 15_000]).collect() };
            let source = io::add_source(session, "Stem.wav", buffer, None, FileFormat::Wav);
            let clip = session.new_clip_id();
            edit::place_clip(session, track, Clip::audio(clip, "Stem".into(), source, 0, 0, 15_000));
        }
        let pan = session.track_mut(object).unwrap();
        let x = AutoParam::parse(SurroundLane::LeftRight.id()).unwrap();
        pan.lane_mut(&x).set_point(4_800, -0.5);
        pan.lane_mut(&x).set_point(7_200, 0.5);
        pan.lane_mut(&x).set_point(9_599, 0.0);
    }
    let params = json!({"path":path,"tracks":[bed,object],"start":4800,"end":9600});
    let before = engine.session().to_json().unwrap();
    let report = engine.execute("file.export_adm", &params).unwrap();
    assert_eq!(report["channels"], 3);
    assert_eq!(report["frames"], 4800);
    assert_eq!(report["time_reference"], 52800);
    assert_eq!(engine.session().to_json().unwrap(), before);
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(&bytes[..4], b"BW64");
    let (info, audio) = craft_audio::decode(&bytes, Some("wav")).unwrap();
    assert_eq!((info.sample_rate, info.frames, info.channels), (48000, 4800, 3));
    assert_eq!(info.bwf.unwrap().time_reference, 52_800);
    for (channel, value) in audio.channels.iter().zip([0.25, -0.125, 0.5]) {
        assert!((channel[2000] - value).abs() < 1e-6);
    }
    assert!(engine.execute("file.export_adm", &params).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    let mut reopened = Engine::default();
    let preview = reopened.execute("file.preview_adm", &json!({"path":path})).unwrap();
    assert_eq!((preview["beds"].as_u64(), preview["objects"].as_u64()), (Some(1), Some(1)));
    assert_eq!(preview["tracks"][0]["channels"], json!([1, 2]));
    assert_eq!(preview["timecode_rate"], "25/1");
    reopened.execute("file.import_adm", &json!({"path":path,"use_timestamp":true})).unwrap();
    let session = reopened.session();
    let track = session.tracks.iter().find(|track| track.name == "Moving FX").unwrap();
    let x = AutoParam::parse(SurroundLane::LeftRight.id()).unwrap();
    let lane = track.lane(&x).unwrap();
    assert_eq!(track.clips()[0].start, 52_800);
    for (sample, value) in [(52_800, -0.5), (55_200, 0.5), (57_599, 0.0)] {
        assert!((lane.value_at(sample, 0.0) - value).abs() < 1e-5);
    }
    if let Some(destination) = std::env::var_os("SOUNDCRAFT_SAVE_ADM_EXPORT_FIXTURE") {
        std::fs::copy(&path, destination).unwrap();
    }
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn adm_delivery_bundle_writes_sample_aligned_stereo_and_surround_and_rolls_back_collisions() {
    let folder = autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-ADM-Versions").unwrap();
    let mut engine = Engine::default();
    let object;
    {
        let session = engine.session_mut();
        session.timecode_start = 96_000;
        object = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Moving Cue"));
        session.edit.set_flag(&format!("object.{object}"), true);
        let buffer = AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.375; 9600]] };
        let source = io::add_source(session, "Moving Cue", buffer, None, FileFormat::Wav);
        let clip = session.new_clip_id();
        edit::place_clip(session, object, Clip::audio(clip, "Cue".into(), source, 0, 2400, 9600));
        let track = session.track_mut(object).unwrap();
        let x = AutoParam::parse(SurroundLane::LeftRight.id()).unwrap();
        track.lane_mut(&x).set_point(2400, -0.9);
        track.lane_mut(&x).set_point(11999, 0.9);
    }
    let master = folder.join("Mix.wav");
    let args = json!({"path":master,"tracks":[object],"start":2400,"end":12000});
    let before = engine.session().to_json().unwrap();
    let result = engine.execute("file.export_adm_bundle", &args).unwrap();
    let files = result["renders"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    let read = |path: &std::path::Path, channels| {
        let bytes = std::fs::read(path).unwrap();
        let (info, audio) = craft_audio::decode(&bytes, Some("wav")).unwrap();
        assert_eq!((info.channels, info.frames, info.sample_rate), (channels, 9600, 48000));
        assert_eq!(info.bwf.unwrap().time_reference, 98_400);
        audio
    };
    read(&master, 1);
    let stereo = read(&folder.join("Mix Stereo.wav"), 2);
    let surround = read(&folder.join("Mix 5.1.wav"), 6);
    let correct_fold = soundcraft_mix::fold_down_stereo(ChannelFormat::Surround51, &surround.channels);
    for (found, expected) in stereo.channels.iter().zip(&correct_fold) {
        assert!(found.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-6));
    }
    assert!(stereo.channels[0][1000].abs() > stereo.channels[1][1000].abs());
    assert!(stereo.channels[1][8500].abs() > stereo.channels[0][8500].abs());
    assert_eq!(engine.session().to_json().unwrap(), before);
    let existing = folder.join("Collision 5.1.wav");
    std::fs::write(&existing, b"existing delivery").unwrap();
    let blocked = folder.join("Collision.wav");
    let args = json!({"path":blocked,"tracks":[object],"start":2400,"end":12000});
    assert!(engine.execute("file.export_adm_bundle", &args).is_err());
    assert!(!blocked.exists());
    assert!(!folder.join("Collision Stereo.wav").exists());
    assert_eq!(std::fs::read(existing).unwrap(), b"existing delivery");
    std::fs::remove_dir_all(folder).unwrap();
}
