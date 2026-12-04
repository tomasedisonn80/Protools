use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::{Value, json};
use soundcraft_engine::Engine;
use soundcraft_model::{ChannelFormat, Clip, ClipContent, ClipId, FileFormat, TrackKind};
use soundcraft_time::GridValue;
use soundcraft_ui_egui::{Services, SoundApp};

#[test]
fn portable_clip_group_restores_picture_and_audio_as_one_editable_group() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Picture-Group").unwrap();
    let original = root.join("Original Picture.mp4");
    let movie = soundcraft_video::synth::test_pattern_mp4(1).unwrap();
    std::fs::write(&original, &movie).unwrap();
    let delivery = root.join("Delivery");
    std::fs::create_dir(&delivery).unwrap();
    let group_path = delivery.join("Portable.scgrp");
    let mut engine = Engine::default();
    let picture = engine.execute("file.import_video", &json!({"path": original, "at": 12000, "import_audio": false})).unwrap();
    let picture = ClipId(picture["video"]["clip"].as_u64().unwrap());
    let session = engine.session_mut();
    let clip = session.find_clip_mut(picture).unwrap();
    let ClipContent::Video { offset, .. } = &mut clip.content else { panic!("video clip expected") };
    *offset = 4_000;
    clip.length = 12_000;
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Guide"));
    let mut signal = vec![0.125; 18000];
    signal[960] = 0.75;
    let sound = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![signal.clone()] };
    let source = soundcraft_engine::io::add_source(session, "Guide", sound, None, FileFormat::Wav);
    let guide = session.new_clip_id();
    soundcraft_engine::edit::place_clip(session, track, Clip::audio(guide, "Guide", source, 960, 14_000, 8_000));
    engine.execute("edit.select", &json!({"clips": [picture, guide]})).unwrap();

    let export = group_path.clone();
    let services = Services { pick_save: Some(Box::new(move |_, _| Some(export.clone()))), ..Default::default() };
    let mut app = SoundApp::new(engine, None, services);
    soundcraft_ui_egui::menus::invoke_menu(&mut app, "file.export_clip_groups", "Clip List > Export Clip Groups...");
    let make_harness = |app| {
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 980.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        )
    };
    let path_dialog = |h: &mut Harness<'_, SoundApp>| {
        h.run();
        h.get_by_label("Browse…").click();
        h.run();
        h.get_by_label("OK").click();
        h.run();
    };
    let mut h = make_harness(app);
    path_dialog(&mut h);
    let manifest: Value = serde_json::from_slice(&std::fs::read(&group_path).unwrap_or_else(|err| panic!("{err}: {}", h.state().ui.status))).unwrap();
    let pictures = manifest["pictures"].as_object().unwrap();
    assert_eq!(pictures.len(), 1);
    let picture_path = std::path::PathBuf::from(pictures.values().next().unwrap().as_str().unwrap());
    assert!(picture_path.is_relative());
    assert_eq!(std::fs::read(delivery.join(&picture_path)).unwrap(), movie);
    assert_eq!(std::fs::read(original).unwrap(), movie);

    let relocated = root.join("Relocated");
    std::fs::rename(delivery, &relocated).unwrap();
    let import = relocated.join("Portable.scgrp");
    let services = Services { pick_open: Some(Box::new(move |_, _| Some(import.clone()))), ..Default::default() };
    let mut app = SoundApp::new(Engine::default(), None, services);
    soundcraft_ui_egui::menus::invoke_menu(&mut app, "file.import_clip_groups", "File > Import > Clip Groups...");
    let mut h = make_harness(app);
    h.run();
    h.get_by_label("Import into Clip List only").click();
    h.run();
    path_dialog(&mut h);
    let app = h.state_mut();
    assert!(app.engine.session().tracks.is_empty());
    let (group, _) = soundcraft_engine::clip_group_file::reusable_groups(app.engine.session()).next().unwrap_or_else(|| panic!("{}", app.ui.status));

    let session = root.join("Recovered.scraft");
    app.run("session.save_as", json!({"path": session})).unwrap();
    app.run("session.open", json!({"path": session})).unwrap();
    let result = app.run("clip.place_reusable_group", json!({"group": group, "at": 16_000})).unwrap();
    let sample_positions = |engine: &Engine| {
        let session = engine.session();
        let mut group_ids = Vec::new();
        let positions: Vec<_> = result["clips"]
            .as_array()
            .unwrap()
            .iter()
            .map(|id| {
                let (_, clip) = session.find_clip(ClipId(id.as_u64().unwrap())).unwrap();
                group_ids.push(clip.group.unwrap());
                (clip.start, clip.source_offset(), clip.length)
            })
            .collect();
        assert_eq!(group_ids.len(), 2);
        assert_eq!(group_ids[0], group_ids[1]);
        positions
    };
    assert_eq!(sample_positions(&app.engine), [(16_000, 4_000, 12_000), (18_000, 960, 8_000)]);
    let session = app.engine.session();
    let video = &session.videos[0];
    assert_eq!(std::path::Path::new(&video.path), relocated.join(&picture_path));
    let raw = std::fs::read(&video.path).unwrap();
    let mut decoded = soundcraft_video::Movie::open(raw).unwrap();
    assert!(decoded.frame(2).is_ok());
    assert_eq!(session.pool.get(session.sources[0].id).unwrap().channel(0).unwrap(), signal);

    app.engine.session_mut().edit.nudge = GridValue::Samples(2000);
    assert_eq!(app.run("edit.nudge", json!({"direction": 1})).unwrap()["moved"], 2);
    assert_eq!(sample_positions(&app.engine), [(18_000, 4_000, 12_000), (20_000, 960, 8_000)]);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(sample_positions(&app.engine), [(16_000, 4_000, 12_000), (18_000, 960, 8_000)]);
    std::fs::remove_dir_all(root).unwrap();
}
