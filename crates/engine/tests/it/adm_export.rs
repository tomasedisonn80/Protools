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
            edit::place_clip(session, track, Clip::audio(clip, "Stem", source, 0, 0, 15_000));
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
        edit::place_clip(session, object, Clip::audio(clip, "Cue", source, 0, 2400, 9600));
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

#[test]
fn adm_round_trips_independent_headphone_metadata_for_two_object_channels() {
    use soundcraft_model::object_presentation::HeadphoneRender;
    let folder = autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-ADM-Headphones").unwrap();
    let mut engine = Engine::default();
    let mut objects = Vec::new();
    let settings =
        [HeadphoneRender { bypass: true, direct_to_reverberant_db: 130.0 }, HeadphoneRender { bypass: false, direct_to_reverberant_db: -8.5 }];
    for (index, name) in ["Dialogue", "Room effects"].into_iter().enumerate() {
        let session = engine.session_mut();
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(name));
        session.edit.set_flag(&format!("object.{track}"), true);
        let buffer = AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.125 * (index + 1) as f32; 2048]] };
        let source = io::add_source(session, name, buffer, None, FileFormat::Wav);
        let clip = session.new_clip_id();
        edit::place_clip(session, track, Clip::audio(clip, name, source, 0, 0, 2048));
        engine.execute("mix.object_presentation", &json!({"track":track,"headphone":settings[index]})).unwrap();
        objects.push(track);
    }
    assert!(
        engine.execute("mix.object_presentation", &json!({"track":objects[1],"headphone":{"bypass":false,"direct_to_reverberant_db":131}})).is_err()
    );
    let session_path = folder.join("Cue mix.scraft");
    engine.execute("session.save", &json!({"path":session_path})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path":session_path})).unwrap();
    for (track, expected) in objects.iter().zip(settings) {
        assert_eq!(HeadphoneRender::read(&reopened.session().edit, *track), Some(expected));
    }

    let path = folder.join("Spatial cue master.wav");
    reopened.execute("file.export_adm", &json!({"path":path,"tracks":objects,"start":0,"end":2048})).unwrap();
    let disk = std::fs::read(&path).unwrap();
    let (wave, audio) = craft_audio::decode(&disk, Some("wav")).unwrap();
    assert_eq!((wave.channels, wave.frames, wave.sample_rate), (2, 2048, 48_000));
    assert!((audio.channels[0][200] - 0.125).abs() < 1e-6 && (audio.channels[1][200] - 0.25).abs() < 1e-6);
    let at = disk.windows(4).position(|bytes| bytes == b"axml").unwrap();
    let len = u32::from_le_bytes(disk[at + 4..at + 8].try_into().unwrap()) as usize;
    let xml = std::str::from_utf8(&disk[at + 8..at + 8 + len]).unwrap();
    for ((name, bypass), ratio) in [("Dialogue", 1), ("Room effects", 0)].into_iter().zip([130.0, -8.5]) {
        let named = format!("audioChannelFormatName=\"{name} 1\"");
        let channel = xml.split_once(&named).unwrap().1.split_once("</audioChannelFormat>").unwrap().0;
        assert!(channel.contains(&format!("<headphoneVirtualise bypass=\"{bypass}\" DRR=\"{ratio}\"")));
    }

    let mut imported = Engine::default();
    let preview = imported.execute("file.preview_adm", &json!({"path":path})).unwrap();
    for (index, metadata) in settings.into_iter().enumerate() {
        assert_eq!(preview["tracks"][index]["headphone"], json!(metadata));
        assert_eq!(preview["tracks"][index]["channels"], json!([index + 1]));
    }
    let report = imported.execute("file.import_adm", &json!({"path":path,"link_media":true})).unwrap();
    let ids = report["tracks"].as_array().unwrap().iter().map(|row| row["track"].clone()).collect::<Vec<_>>();
    for (index, track) in imported.session().tracks.iter().enumerate() {
        assert_eq!(HeadphoneRender::read(&imported.session().edit, track.id), Some(settings[index]));
    }
    let round_trip = folder.join("Round trip.wav");
    imported.execute("file.export_adm", &json!({"path":round_trip,"tracks":ids,"start":0,"end":2048})).unwrap();
    let preview = imported.execute("file.preview_adm", &json!({"path":round_trip})).unwrap();
    assert_eq!(preview["tracks"][0]["headphone"], json!(settings[0]));
    assert_eq!(preview["tracks"][1]["headphone"], json!(settings[1]));
    if let Some(destination) = std::env::var_os("SOUNDCRAFT_SAVE_ADM_HEADPHONE_FIXTURE") {
        std::fs::copy(&path, destination).unwrap();
    }
    std::fs::remove_dir_all(folder).unwrap();
}
