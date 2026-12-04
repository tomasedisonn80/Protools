//! Original unlabeled BWF recordings exercise the selected guide and alternate take workflow.
#![cfg(not(target_arch = "wasm32"))]

use craft_audio::{AudioBuffer, BitDepth, BwfInfo, EncodeFormat, EncodeOptions};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::{Engine, edit::place_clip};
use soundcraft_model::{Clip, ClipId, SourceId, TrackId};
use soundcraft_time::Range;
use soundcraft_ui_egui::{Services, SoundApp, menus::invoke_menu};

fn wave(clock: Option<u64>, level: f32, named_channel: bool) -> Vec<u8> {
    let mut signal = vec![level; 400];
    signal[132] = -level;
    let audio = AudioBuffer { sample_rate: 48_000, channels: vec![signal] };
    let mut options = EncodeOptions::new(EncodeFormat::Wav).with_bit_depth(BitDepth::Int24);
    if let Some(reference) = clock {
        options = options.with_bwf(BwfInfo::default().with_time_reference(reference));
    }
    let mut bytes = craft_audio::encode(&audio, &options).unwrap();
    if named_channel {
        let xml = br#"<BWFXML><TRACK_LIST><TRACK><INTERLEAVE_INDEX>1</INTERLEAVE_INDEX><NAME>Boom</NAME></TRACK></TRACK_LIST></BWFXML>"#;
        bytes.extend_from_slice(b"iXML");
        bytes.extend_from_slice(&(xml.len() as u32).to_le_bytes());
        bytes.extend_from_slice(xml);
        if !xml.len().is_multiple_of(2) {
            bytes.push(0);
        }
        let size = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&size.to_le_bytes());
    }
    bytes
}

#[test]
fn unlabeled_timecode_matches_create_switchable_alternate_takes_without_replacing_the_guide() {
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Timecode-Takes").unwrap();
    let mut engine = Engine::default();
    let mut imported = Vec::new();
    for (name, clock, level, labeled) in [
        ("Guide.wav", Some(0), 0.125, false),
        ("First recording.wav", Some(0), 0.375, false),
        ("Second recording.wav", Some(0), -0.5, false),
        ("Without timecode.wav", None, 0.625, false),
        ("After the guide.wav", Some(160), -0.75, false),
        ("Named microphone.wav", Some(0), 0.75, true),
    ] {
        let path = dir.join(name);
        std::fs::write(&path, wave(clock, level, labeled)).unwrap();
        imported.push(engine.execute("file.import_audio", &json!({"path":path})).unwrap()["imported"][0].clone());
    }
    let guide = ClipId(imported[0]["clip"].as_u64().unwrap());
    let track = TrackId(imported[0]["track"].as_u64().unwrap());
    let guide_source = SourceId(imported[0]["source"].as_u64().unwrap());
    let guide_edit = engine.session_mut().find_clip_mut(guide).unwrap();
    guide_edit.trim_start_to(100);
    guide_edit.trim_end_to(228);
    guide_edit.start = 300;
    guide_edit.fade_in.len = 4;
    guide_edit.sync_point = 20;
    let original = guide_edit.clone();
    let unrelated = Clip::audio(engine.session_mut().new_clip_id(), "Before the guide", guide_source, 0, 12, 24);
    place_clip(engine.session_mut(), track, unrelated.clone());
    engine.execute("edit.select", &json!({"clips":[guide]})).unwrap();

    let expected_sources = [imported[1]["source"].clone(), imported[2]["source"].clone()];
    let report = engine.execute("clip.field_recorder_timecode_takes", &json!({})).unwrap();
    assert_eq!(report["takes"].as_array().unwrap().iter().map(|take| take["source"].clone()).collect::<Vec<_>>(), expected_sources);
    let before = engine.session_arc();
    assert!(engine.execute("clip.expand_field_recorder_takes", &json!({"recordings":[expected_sources[0],imported[3]["source"]]})).is_err());
    assert!(std::sync::Arc::ptr_eq(&before, &engine.session_arc()));

    let mut app = SoundApp::new(engine, None, Services::default());
    invoke_menu(&mut app, "clip.expand_field_recorder_takes", "Clip > Expand Timecode Matches to Alternate Takes...");
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1440.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    for label in ["Add First recording", "Add Second recording"] {
        assert!(h.query_by_label(label).is_some());
    }
    for label in ["Add Without timecode", "Add After the guide", "Add Named microphone"] {
        assert!(h.query_by_label(label).is_none());
    }
    h.get_by_label("Create Alternate Takes").click();
    h.run_steps(3);
    let app = h.state_mut();
    let edited = app.engine.session().track(track).unwrap();
    assert_eq!(edited.active_playlist, 0);
    assert_eq!(edited.playlists.len(), 3, "{}", app.ui.status);
    assert_eq!(edited.playlists[0].clips, [unrelated.clone(), original.clone()]);
    for (index, expected) in [0.375, -0.5].into_iter().enumerate() {
        let name = &["First recording", "Second recording"][index];
        assert_eq!(&edited.playlists[index + 1].name, name);
        let clips = &edited.playlists[index + 1].clips;
        assert_eq!((clips[0].source(), clips[0].range()), (unrelated.source(), unrelated.range()));
        let alternate = &clips[1];
        assert_ne!(alternate.id, original.id);
        assert_eq!(alternate.range(), original.range());
        assert_eq!(alternate.source_offset(), original.source_offset());
        assert_eq!((alternate.fade_in, alternate.sync_point), (original.fade_in, original.sync_point));
        let source = alternate.source().unwrap();
        assert_eq!(app.engine.session().pool.get(source).unwrap().channel(0).unwrap()[132], -expected);
    }
    let saved = dir.join("Guide alternates.scraft");
    app.run("session.save_as", json!({"path":saved})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path":saved})).unwrap();
    for (index, level) in [0.125, 0.375, -0.5].into_iter().enumerate() {
        reopened.execute("track.playlist_select", &json!({"track":track,"index":index})).unwrap();
        let rendered = soundcraft_mix::render_clips(reopened.session(), track, Range::new(300, 428));
        assert_eq!(rendered[0][31], level);
        assert_eq!(rendered[0][32], -level);
    }
    std::fs::remove_dir_all(dir).unwrap();
}
