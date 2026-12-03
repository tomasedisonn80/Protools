//! Generated BWF and iXML fixtures for matching a guide edit to a production channel.

use craft_audio::{AudioBuffer, BitDepth, BwfInfo, EncodeFormat, EncodeOptions};
use serde_json::json;
use soundcraft_engine::{Engine, io};
use soundcraft_model::{ClipContent, ClipId, SourceId, TrackId};
use soundcraft_time::Range;

fn wave(take: &str, reference: Option<u64>, channels: Vec<Vec<f32>>) -> Vec<u8> {
    let xml = format!(
        "<BWFXML><SCENE>37B &amp; 38</SCENE><TAKE>{take}</TAKE><TRACK_LIST>\
         <TRACK><CHANNEL_INDEX>7</CHANNEL_INDEX><INTERLEAVE_INDEX>1</INTERLEAVE_INDEX><NAME>Boom</NAME></TRACK>\
         <TRACK><CHANNEL_INDEX>9</CHANNEL_INDEX><INTERLEAVE_INDEX>2</INTERLEAVE_INDEX><NAME>Lav</NAME></TRACK>\
         </TRACK_LIST></BWFXML>"
    );
    let audio = AudioBuffer { sample_rate: 48_000, channels };
    let mut encode = EncodeOptions::new(EncodeFormat::Wav).with_bit_depth(BitDepth::Int24);
    if let Some(reference) = reference {
        encode = encode.with_bwf(BwfInfo::default().with_time_reference(reference));
    }
    let mut bytes = craft_audio::encode(&audio, &encode).unwrap();
    bytes.extend_from_slice(b"iXML");
    bytes.extend_from_slice(&(xml.len() as u32).to_le_bytes());
    bytes.extend_from_slice(xml.as_bytes());
    if !xml.len().is_multiple_of(2) {
        bytes.push(0);
    }
    let container_length = (bytes.len() - 8) as u32;
    bytes[4..8].copy_from_slice(&container_length.to_le_bytes());
    bytes
}

#[test]
fn selects_the_matching_take_and_replaces_its_channel_at_the_original_edit_clock() {
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Field-Recorder-Match").unwrap();
    let mut engine = Engine::default();
    let guide_offset = 800;
    let recorder_clock = 264;
    let aligned_offset = 536;
    let transient = 47;
    let mut lav = vec![0.5; 2_400];
    lav[aligned_offset + transient] = -0.75;
    let mut import = |name: &str, wave: Vec<u8>| {
        let path = dir.join(name);
        std::fs::write(&path, wave).unwrap();
        engine.execute("file.import_audio", &json!({"path": path})).unwrap()["imported"][0].clone()
    };
    // Filenames, physical input indexes and channel labels cannot identify the correct take.
    // The guide was recorded at midnight, which is a valid BWF reference.
    let guide = import("Guide mix.wav", wave("04", Some(0), vec![vec![0.125; 2_400]]));
    let wrong = import("Preferred Production.wav", wave("05", Some(recorder_clock), vec![vec![0.875; 2_400], vec![-0.875; 2_400]]));
    let correct = import("Random Production.wav", wave("04", Some(recorder_clock), vec![vec![0.25; 2_400], lav.clone()]));
    let guide_id = ClipId(guide["clip"].as_u64().unwrap());
    let guide_track = TrackId(guide["track"].as_u64().unwrap());
    let guide_source = SourceId(guide["source"].as_u64().unwrap());
    let destination = SourceId(correct["source"].as_u64().unwrap());
    let start = 6_003;
    let length = 271;
    let guide_edit = engine.session_mut().find_clip_mut(guide_id).unwrap();
    guide_edit.start = start;
    guide_edit.length = length;
    guide_edit.content = ClipContent::Audio { source: guide_source, offset: guide_offset };
    guide_edit.fade_in.len = 7;
    guide_edit.fade_out.len = 13;
    guide_edit.sync_point = 45;
    let original = guide_edit.clone();
    engine.execute("clip.set_user_timestamp", &json!({"source": guide_source, "timestamp": 99_001})).unwrap();
    engine.execute("edit.select", &json!({"clips":[guide_id]})).unwrap();

    let matches = engine.execute("clip.field_recorder_matches", &json!({})).unwrap();
    assert_eq!(matches["scene"], "37B & 38");
    assert_eq!(matches["take"], "04");
    let [recording] = matches["recordings"].as_array().unwrap().as_slice() else { panic!("{matches}") };
    assert_eq!(recording["source"], json!(destination));
    assert_eq!(recording["source_offset"], aligned_offset);
    assert_eq!(recording["channels"], json!([{"index":1,"name":"Boom"},{"index":2,"name":"Lav"}]));

    let before = engine.session().to_json().unwrap();
    let old_undo = engine.undo_history().len();
    for (source, channel) in [(wrong["source"].as_u64().unwrap(), 2), (destination.0, 3)] {
        assert!(engine.execute("clip.replace_field_recorder_channel", &json!({"clip": guide_id, "source": source, "channel": channel})).is_err());
        assert_eq!(engine.session().to_json().unwrap(), before);
        assert_eq!(engine.undo_history().len(), old_undo);
    }

    let replaced = engine.execute("clip.replace_field_recorder_channel", &json!({"source": destination, "channel": 2})).unwrap();
    let extracted = SourceId(replaced["source"].as_u64().unwrap());
    assert_ne!(extracted, destination);
    assert_eq!(replaced["source_offset"], aligned_offset);
    let verify = |engine: &Engine| {
        let session = engine.session();
        let mut expected = original.clone();
        expected.content = ClipContent::Audio { source: extracted, offset: aligned_offset as i64 };
        assert_eq!(session.find_clip(guide_id), Some((guide_track, &expected)));
        assert_eq!(session.source(extracted).unwrap().time_reference, recorder_clock);
        let metadata = io::field_recorder_metadata(session, extracted).unwrap();
        assert!(metadata.extracted_channel);
        assert_eq!(metadata.channels[&1], "Lav");
        assert_eq!(session.pool.get(extracted).unwrap().channel(0).unwrap(), lav);
        assert_eq!(session.pool.get(destination).unwrap().channel(0).unwrap()[aligned_offset], 0.25);
        let audio = soundcraft_mix::render_clips(session, guide_track, Range::new(start, start + length));
        assert_eq!(audio[0][transient], -0.75);
        assert_eq!(audio[0][transient - 1], 0.5);
    };
    verify(&engine);
    assert_eq!(engine.undo_history().len(), old_undo + 1);
    assert!(engine.undo());
    assert_eq!(engine.session().to_json().unwrap(), before);
    assert!(engine.redo());
    verify(&engine);

    let path = dir.join("Synced Production/Matched.scraft");
    engine.execute("session.save_as", &json!({"path": path})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path": path})).unwrap();
    verify(&reopened);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn omits_recordings_without_a_clock_or_without_the_full_synchronized_edit() {
    let mut engine = Engine::default();
    let guide = wave("04", Some(100), vec![vec![0.125; 1_000]]);
    let untimed = wave("04", None, vec![vec![0.5; 1_000]]);
    let too_late = wave("04", Some(200), vec![vec![0.75; 1_000]]);
    let too_short = wave("04", Some(50), vec![vec![0.875; 500]]);
    let id = io::import_audio_bytes(&mut engine, "Guide.wav", &guide, None, None, 0).unwrap()["clip"].as_u64().unwrap();
    for (name, bytes) in [("Untimed.wav", untimed), ("Late.wav", too_late), ("Short.wav", too_short)] {
        io::import_audio_bytes(&mut engine, name, &bytes, None, None, 0).unwrap();
    }
    let matches = engine.execute("clip.field_recorder_matches", &json!({"clip": id})).unwrap();
    assert_eq!(matches["recordings"], json!([]));
}
