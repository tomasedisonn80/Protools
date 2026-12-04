//! Right-clicking a track's name opens the track menu, in the Edit and in the Mix window.

use egui::{Event, Modifiers, PointerButton, Pos2, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_ui_egui::{MainWindow, Services, SoundApp};

fn right_click(h: &mut Harness<SoundApp>, at: Pos2) {
    h.hover_at(at);
    for pressed in [true, false] {
        h.event(Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE });
    }
    h.run_steps(3);
}

fn harness(engine: Engine) -> Harness<'static, SoundApp> {
    let app = SoundApp::new(engine, None, Services::default());
    let mut h = Harness::builder()
        .with_context_setup(soundcraft_ui_egui::framework::install_headless)
        .with_size(vec2(1400.0, 900.0))
        .with_step_dt(1.0 / 60.0)
        .build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    h
}

/// Right-clicking a track name opens the track menu in both the Edit window and the Mix strip.
#[test]
fn right_click_on_a_track_name_opens_the_track_menu() {
    let mut engine = Engine::default();
    engine.execute("track.new", &json!({"name": "Voice"})).unwrap();
    let mut h = harness(engine);
    let row = h.state().edit_layout.rows[0].1;
    right_click(&mut h, pos2(row[0] + 60.0, row[1] + 10.0));
    assert!(h.query_by_label("Make Inactive").is_some(), "the Edit window's name plate");

    h.key_press(egui::Key::Escape);
    h.state_mut().ui.window = MainWindow::Mix;
    h.run_steps(4);
    assert!(h.query_by_label("Make Inactive").is_none());
    let strip = h.get_by_label_contains("Record enable").rect();
    right_click(&mut h, pos2(strip.center().x, 900.0 - 17.0));
    assert!(h.query_by_label("Make Inactive").is_some(), "the Mix strip's name plate");
}

#[test]
fn duplicate_menu_uses_the_independent_playlist_choices() {
    let mut engine = Engine::default();
    engine.execute("track.new", &json!({"name": "Voice"})).unwrap();
    engine.execute("track.playlist_new", &json!({"track": "Voice", "name": "Take Two"})).unwrap();
    let mut h = harness(engine);
    soundcraft_ui_egui::menus::invoke_menu(h.state_mut(), "track.duplicate", "Track > Duplicate...");
    h.run_steps(4);
    assert_eq!(h.state().dialogs.open_name(), Some("duplicate_tracks"));
    assert_eq!(h.state().engine.session().tracks.len(), 1);
    h.get_by_label("Alternate playlists").click();
    h.step();
    h.get_by_label("Duplicate").click();
    h.run_steps(4);
    let s = h.state().engine.session();
    let source = s.track_by_name("Voice").unwrap();
    let clone = s.track(s.edit.selected_tracks[0]).unwrap();
    assert_ne!(source.id, clone.id);
    assert_eq!(source.playlists.len(), 2);
    assert_eq!(clone.playlists.len(), 1);
    assert_eq!(clone.playlist().unwrap().name, source.playlist().unwrap().name);
}

#[test]
fn track_context_menu_selects_only_siblings_of_the_clicked_track() {
    let mut engine = Engine::default();
    engine
        .execute("track.new", &json!({"rows": [{"name": "Voice"}, {"name": "Double"}, {"name": "Other"}, {"kind": "folder", "name": "Takes"}]}))
        .unwrap();
    engine.execute("track.move_to_folder", &json!({"tracks": ["Voice", "Double"], "folder": "Takes"})).unwrap();
    let ids = [engine.session().track_by_name("Voice").unwrap().id, engine.session().track_by_name("Double").unwrap().id];
    engine.execute("edit.select", &json!({"track": "Other"})).unwrap();
    let mut h = harness(engine);
    let (_, row) = h.state().edit_layout.rows.iter().find(|(id, _)| *id == ids[0].0).copied().unwrap();
    right_click(&mut h, pos2(row[0] + 60.0, row[1] + 10.0));
    h.get_by_label("Select Sibling Tracks").click();
    h.run_steps(3);
    assert_eq!(h.state().engine.session().edit.selected_tracks, ids);
}

#[test]
fn numbered_track_rename_previews_the_session_order_and_applies_once() {
    let mut engine = Engine::default();
    engine.execute("track.new", &json!({"rows": [{"name": "Voice"}, {"name": "Room"}, {"name": "Double"}]})).unwrap();
    let ids = ["Voice", "Double"].map(|name| engine.session().track_by_name(name).unwrap().id);
    engine.execute("edit.select", &json!({"tracks": [ids[1], ids[0]], "exact": true})).unwrap();
    let mut h = harness(engine);
    let pos = h.get_by_role_and_label(egui::accesskit::Role::Button, "Voice").rect().center();
    right_click(&mut h, pos);
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Batch Rename…").click();
    h.run_steps(4);
    assert_eq!(h.state().dialogs.open_name(), Some("batch_rename_tracks"));
    let undo = h.state().engine.undo_history().len();

    h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Base Name").click();
    h.run_steps(2);
    h.event(Event::Text("Dialogue".into()));
    h.run_steps(3);
    let first = h.get_by_label("Dialogue 01").rect().top();
    let second = h.get_by_label("Dialogue 02").rect().top();
    assert!(first < second);
    assert!(h.state().engine.session().track_by_name("Dialogue 01").is_none());
    assert_eq!(h.state().engine.undo_history().len(), undo);

    h.get_by_role_and_label(egui::accesskit::Role::Button, "Rename").click();
    h.run_steps(4);
    let app = h.state_mut();
    assert_eq!(app.engine.session().track(ids[0]).unwrap().name, "Dialogue 01");
    assert_eq!(app.engine.session().track(ids[1]).unwrap().name, "Dialogue 02");
    assert!(app.engine.session().track_by_name("Room").is_some());
    assert_eq!(app.engine.undo_history().len(), undo + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.engine.session().track(ids[0]).unwrap().name, "Voice");
    assert_eq!(app.engine.session().track(ids[1]).unwrap().name, "Double");
}

#[test]
fn a_video_track_lock_blocks_picture_edits_but_keeps_parallel_audio_editable_after_reopen() {
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, SourceId, TrackKind, VideoSource};
    let mut engine = Engine::default();
    let session = engine.session_mut();
    let video = session.add_track(TrackKind::Video, ChannelFormat::Mono, Some("Picture"));
    let audio = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Dialogue"));
    let video_source = SourceId(session.alloc());
    session.videos.push(VideoSource {
        id: video_source,
        name: "Fixture picture".into(),
        path: "/not-present/picture-lock-fixture.mov".into(),
        width: 64,
        height: 48,
        frame_rate: 24.0,
        duration: 2.0,
        codec: "h264".into(),
        offline: None,
    });
    let first_picture = session.new_clip_id();
    let second_picture = session.new_clip_id();
    let playlist = session.track_mut(video).unwrap().playlist_mut().unwrap();
    playlist.clips.push(Clip::video(first_picture, "Scene A", video_source, 0, 1_200, 4_800));
    playlist.clips.push(Clip::video(second_picture, "Scene B", video_source, 12_000, 10_000, 4_800));
    let audio_source = soundcraft_engine::io::add_source(
        session,
        "Dialogue source",
        craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 4_800]] },
        None,
        FileFormat::Wav,
    );
    let dialogue = session.new_clip_id();
    session.track_mut(audio).unwrap().playlist_mut().unwrap().clips.push(Clip::audio(dialogue, "Line", audio_source, 0, 1_200, 4_800));
    let old_pictures = session.track(video).unwrap().clips().to_vec();

    let menu = |h: &mut Harness<'_, SoundApp>| {
        let row = h.state().edit_layout.rows.iter().find(|(id, _)| *id == video.0).unwrap().1;
        right_click(h, pos2(row[0] + 60.0, row[1] + 10.0));
        h.get_by_role_and_label(egui::accesskit::Role::CheckBox, "Lock Picture Edits").click();
        h.run_steps(3);
    };
    let mut original = harness(engine);
    menu(&mut original);
    assert!(soundcraft_engine::cmd::video_edit_locked(original.state().engine.session(), video));
    let history = original.state().engine.undo_history();
    let blocked = original.state_mut().run("video.offset", json!({"track": video.0, "at": 3_200})).unwrap_err();
    assert!(blocked.contains("Picture edits are locked on Picture"), "{blocked}");
    assert!(original.state_mut().run("edit.move_clips", json!({"clips":[first_picture.0], "by": 1_000})).is_err());
    assert_eq!(original.state().engine.undo_history(), history);
    original.state_mut().run("edit.move_clips", json!({"clips":[dialogue.0], "by": 2_000})).unwrap();
    assert_eq!(original.state().engine.session().find_clip(dialogue).unwrap().1.start, 3_200);
    assert_eq!(original.state().engine.session().track(video).unwrap().clips(), old_pictures);

    let (bytes, _) = soundcraft_engine::io::session_bundle(original.state().engine.session()).unwrap();
    let mut recovered = Engine::default();
    soundcraft_engine::io::open_session_bytes(&mut recovered, "Locked Picture.scraftz", &bytes).unwrap();
    assert!(soundcraft_engine::cmd::video_edit_locked(recovered.session(), video));
    assert!(recovered.execute("video.offset", &json!({"track":video.0,"at":3_200})).is_err());
    let mut h = harness(recovered);
    menu(&mut h);
    assert!(!soundcraft_engine::cmd::video_edit_locked(h.state().engine.session(), video));
    h.state_mut().run("video.offset", json!({"track":video.0,"at":3_200})).unwrap();
    assert_eq!(h.state().engine.session().track(video).unwrap().clips().iter().map(|clip| clip.start).collect::<Vec<_>>(), [3_200, 12_000]);
    assert_eq!(h.state().engine.session().find_clip(dialogue).unwrap().1.start, 3_200);
}
