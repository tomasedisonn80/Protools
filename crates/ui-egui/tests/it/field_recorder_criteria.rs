//! Generated BWF takes exercise matching in the selected guide's channel dialog.
#![cfg(not(target_arch = "wasm32"))]

use craft_audio::{AudioBuffer, BitDepth, BwfInfo, EncodeFormat, EncodeOptions};
use egui::Role;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::{ClipId, SourceId};
use soundcraft_ui_egui::{Services, SoundApp, menus::invoke_menu};

fn recording(scene: &str, take: &str, roll: &str, stamp: u64, level: f32) -> Vec<u8> {
    let audio = AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.125; 320], vec![level; 320]] };
    let options = EncodeOptions::new(EncodeFormat::Wav).with_bit_depth(BitDepth::Int24).with_bwf(BwfInfo::default().with_time_reference(stamp));
    let mut bytes = craft_audio::encode(&audio, &options).unwrap();
    let xml = format!(
        "<BWFXML><SCENE>{scene}</SCENE><TAKE>{take}</TAKE><TAPE>{roll}</TAPE><TRACK_LIST><TRACK><INTERLEAVE_INDEX>2</INTERLEAVE_INDEX><NAME>Lav</NAME></TRACK></TRACK_LIST></BWFXML>"
    );
    bytes.extend_from_slice(b"iXML");
    bytes.extend_from_slice(&(xml.len() as u32).to_le_bytes());
    bytes.extend_from_slice(xml.as_bytes());
    if !xml.len().is_multiple_of(2) {
        bytes.push(0);
    }
    let riff_size = (bytes.len() - 8) as u32;
    bytes[4..8].copy_from_slice(&riff_size.to_le_bytes());
    bytes
}

#[test]
fn selected_guide_criteria_filter_overlapping_takes_and_guard_channel_replacement() {
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Production-Criteria").unwrap();
    let mut engine = Engine::default();
    let takes = [
        ("Guide.wav", "42", "7", "Card-A", 100, 0.0625),
        ("Complete.wav", "42", "7", "Card-A", 60, 0.25),
        ("Different Scene.wav", "43", "7", "Card-A", 60, 0.375),
        ("Different Take.wav", "42", "8", "Card-A", 60, -0.5),
        ("Different Roll.wav", "42", "7", "Card-B", 60, 0.625),
        ("Late.wav", "42", "7", "Card-A", 150, 0.75),
    ];
    let mut imported = Vec::new();
    for (name, scene, take, roll, stamp, level) in takes {
        let path = dir.join(name);
        std::fs::write(&path, recording(scene, take, roll, stamp, level)).unwrap();
        imported.push(engine.execute("file.import_audio", &json!({"path":path})).unwrap()["imported"][0].clone());
    }
    let guide = ClipId(imported[0]["clip"].as_u64().unwrap());
    engine.session_mut().find_clip_mut(guide).unwrap().length = 128;
    engine.execute("edit.select", &json!({"clips":[guide]})).unwrap();

    let mut app = SoundApp::new(engine, None, Services::default());
    invoke_menu(&mut app, "clip.replace_field_recorder_channel", "Clip > Replace with Field Recorder Channel...");
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1440.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    let before = h.state().engine.session_arc();
    let cases = [
        (None, [true, true, false], [true, false, false, true, false]),
        (Some("Match Roll"), [true, true, true], [true, false, false, false, false]),
        (Some("Match Scene"), [false, true, true], [true, true, false, false, false]),
        (Some("Match Scene"), [true, true, true], [true, false, false, false, false]),
        (Some("Match Take"), [true, false, true], [true, false, true, false, false]),
    ];
    for (toggle, [scene, take, roll], expected) in cases {
        if let Some(toggle) = toggle {
            h.get_by_label(toggle).click();
            h.run_steps(2);
        }
        h.get_by_label("Recording").click();
        h.run_steps(2);
        let options = h.get_by_role(Role::ListBox);
        for ((filename, ..), is_match) in takes[1..].iter().zip(expected) {
            let label = filename.strip_suffix(".wav").unwrap();
            assert_eq!(options.query_by_label(label).is_some(), is_match, "{label} with scene={scene} take={take} roll={roll}");
        }
        options.get_by_label("Complete").click();
        h.run_steps(2);
        let report = h.state_mut().run("clip.field_recorder_matches", json!({"criteria":{"scene":scene,"take":take,"roll":roll}})).unwrap();
        let actual = report["recordings"].as_array().unwrap().iter().map(|row| row["source"].clone()).collect::<Vec<_>>();
        let expected = imported[1..].iter().zip(expected).filter(|(_, include)| *include).map(|(row, _)| row["source"].clone()).collect::<Vec<_>>();
        assert_eq!(actual, expected);
    }
    assert!(std::sync::Arc::ptr_eq(&h.state().engine.session_arc(), &before));
    let alternative = SourceId(imported[3]["source"].as_u64().unwrap());
    assert!(h.state_mut().run("clip.replace_field_recorder_channel", json!({"source":alternative,"channel":2})).is_err());
    h.get_by_label("Recording").click();
    h.run_steps(2);
    h.get_by_role(Role::ListBox).get_by_label("Different Take").click();
    h.run_steps(2);
    h.get_by_label("Channel").click();
    h.run_steps(2);
    h.get_by_role(Role::ListBox).get_by_label("2 — Lav").click();
    h.run_steps(2);
    h.get_by_label("Replace Guide Clip").click();
    h.run_steps(3);

    let changed = h.state().engine.session().find_clip(guide).unwrap().1;
    assert_eq!(changed.source_offset(), 40);
    assert_eq!(changed.length, 128);
    let channel = changed.source().unwrap();
    let session = h.state().engine.session();
    assert_eq!(session.pool.get(channel).unwrap().channel(0).unwrap()[40..168], [-0.5; 128]);
    assert_eq!(soundcraft_engine::io::field_recorder_metadata(session, channel).unwrap().roll.as_deref(), Some("Card-A"));
    std::fs::remove_dir_all(dir).unwrap();
}
