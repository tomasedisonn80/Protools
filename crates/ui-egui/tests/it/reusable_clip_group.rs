use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};
use soundcraft_time::Range;
use soundcraft_ui_egui::{Services, SoundApp};

#[test]
fn clip_group_import_can_reopen_and_place_independent_instances_from_the_clip_list() {
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Reusable-Group").unwrap();
    let group_path = dir.join("Sound cues.scgrp");
    let donor_path = dir.join("Donor.scraft");
    let mut donor = Engine::default();
    let session = donor.session_mut();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Donor"));
    let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 1500]] };
    let source = soundcraft_engine::io::add_source(session, "Original tone", audio, None, FileFormat::Wav);
    let mut clips = Vec::new();
    for (name, offset, at, length, fade) in [("First", 75, 100, 160, 17), ("Second", 420, 420, 180, 23)] {
        let id = session.new_clip_id();
        let mut clip = Clip::audio(id, name, source, offset, at, length);
        clip.fade_in.len = fade;
        clip.fade_out.len = fade + 2;
        soundcraft_engine::edit::place_clip(session, track, clip);
        clips.push(id);
    }
    donor.execute("session.save_as", &json!({"path": donor_path})).unwrap();
    donor.execute("file.export_clip_groups", &json!({"path":group_path,"clips":clips,"reference_media":true})).unwrap();
    let original = dir.join(&donor.session().source(source).unwrap().path);
    let original_bytes = std::fs::read(&original).unwrap();

    let picked = group_path.clone();
    let services = Services {
        pick_open: Some(Box::new(move |purpose, extensions| {
            assert_eq!(purpose, "file.import_clip_groups");
            assert_eq!(extensions, &["scgrp"]);
            Some(picked.clone())
        })),
        ..Default::default()
    };
    let mut app = SoundApp::new(Engine::default(), None, services);
    assert!(app.dialogs.open_for_command(&app.engine, "file.import_clip_groups"));
    let mut h = Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1480.0, 940.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        app,
    );
    h.run();
    h.get_by_label("Browse…").click();
    h.run_steps(2);
    h.get_by_label("Import into Clip List only").click();
    h.run_steps(2);
    h.get_by_label("OK").click();
    h.run();
    let s = h.state().engine.session();
    assert!(s.tracks.is_empty());
    assert_eq!(s.sources.len(), 1);
    let [(_, name)] = soundcraft_engine::clip_group_file::reusable_groups(s).collect::<Vec<_>>().try_into().unwrap();
    assert_eq!(name, "Sound cues");

    let project = dir.join("Destination/Collection.scraft");
    h.state_mut().run("session.save_as", json!({"path": project})).unwrap();
    h.state_mut().run("session.open", json!({"path": project})).unwrap();
    let place = |h: &mut Harness<'_, SoundApp>, at| {
        h.state_mut().engine.session_mut().edit.selection = Range::point(at);
        h.run();
        h.get_by_label("Clip group Sound cues").click_secondary();
        h.run_steps(3);
        h.get_by_label("Place on New Tracks").click();
        h.run();
    };
    place(&mut h, 1200);
    place(&mut h, 2800);
    let s = h.state().engine.session();
    assert_eq!(s.sources.len(), 1);
    let [first, second] = s.tracks.as_slice() else { panic!("{}", h.state().ui.status) };
    for (track, start) in [(first, 1200), (second, 2800)] {
        let [a, b] = track.clips() else { panic!("expected both group clips") };
        assert_eq!((a.start, a.length, a.source_offset(), a.fade_in.len, a.fade_out.len), (start, 160, 75, 17, 19));
        assert_eq!((b.start, b.length, b.source_offset(), b.fade_in.len, b.fade_out.len), (start + 320, 180, 420, 23, 25));
        assert_eq!(a.source(), b.source());
        assert!(a.group.is_some());
        assert_eq!(a.group, b.group);
    }
    assert_ne!(first.clips()[0].group, second.clips()[0].group);
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(h.state().engine.session().tracks.len(), 1);
    assert_eq!(soundcraft_engine::clip_group_file::reusable_groups(h.state().engine.session()).count(), 1);
    assert_eq!(std::fs::read(&original).unwrap(), original_bytes);
    std::fs::remove_dir_all(dir).unwrap();
}
