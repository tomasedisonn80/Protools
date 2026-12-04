use egui::accesskit::Role;
use egui::{Event, Modifiers, PointerButton, Pos2, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_ui_egui::{Services, SoundApp, menus};

fn press(h: &mut Harness<'_, SoundApp>, pos: Pos2, pressed: bool) {
    h.event(Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
    h.run_steps(2);
}

/// #399: in Track > Group..., dragging down the Tracks list adds every track it passes, and OK
/// groups them all.
#[test]
fn dragging_down_the_group_dialogs_track_list_adds_each_track() {
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    let tracks: Vec<(u64, String)> = app.engine.session().tracks.iter().map(|t| (t.id.0, t.name.clone())).collect();
    assert!(tracks.len() >= 4);
    app.run("edit.select", json!({"tracks": [tracks[0].0], "exact": true})).unwrap();
    menus::invoke_menu(&mut app, "track.group", "Track > Group...");
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
    h.run_steps(3);
    let at: Vec<Pos2> = tracks[1..4].iter().map(|(_, n)| h.get_by_role_and_label(Role::CheckBox, n).rect().center()).collect();
    h.event(Event::PointerMoved(at[0]));
    h.run_steps(1);
    press(&mut h, at[0], true);
    for p in &at[1..] {
        h.event(Event::PointerMoved(*p));
        h.run_steps(2);
    }
    press(&mut h, at[2], false);
    h.get_by_role_and_label(Role::Button, "OK").click();
    h.run_steps(2);
    let session = h.state().engine.session();
    let members: Vec<u64> = session.groups.last().map(|g| g.members.iter().map(|m| m.0).collect()).unwrap_or_default();
    assert_eq!(members, tracks[..4].iter().map(|t| t.0).collect::<Vec<_>>());
}

/// The Groups list's Modify Group… reopens the creation dialog on an existing group: it comes up
/// pre-filled, and OK edits that group in place instead of adding a second one.
#[test]
fn modify_group_dialog_edits_the_existing_group() {
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    let tracks: Vec<(u64, String)> = app.engine.session().tracks.iter().map(|t| (t.id.0, t.name.clone())).collect();
    assert!(tracks.len() >= 2);
    let g = app.run("track.group", json!({"tracks": [tracks[0].0], "name": "Drums"})).unwrap()["group"].as_u64().unwrap();

    assert!(app.dialogs.open_modify_group(&app.engine, soundcraft_model::GroupId(g)));
    assert_eq!(app.dialogs.open_name(), Some("modify_group"));
    // Pre-filled from the group, not from the track selection.
    let Some(soundcraft_ui_egui::dialogs::Dialog::Group { id, name, edit, mix, members, .. }) = &app.dialogs.open else {
        panic!("Modify Group… did not open the group dialog");
    };
    assert_eq!((id.map(|i| i.0), name.as_str(), *edit, *mix), (Some(g), "Drums", true, true));
    assert_eq!(members.iter().filter(|m| m.2).map(|m| m.0).collect::<Vec<_>>(), vec![tracks[0].0]);

    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
    h.run_steps(3);
    // Add a second track and submit.
    h.get_by_role_and_label(Role::CheckBox, &tracks[1].1).click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "OK").click();
    h.run_steps(2);

    let session = h.state().engine.session();
    assert_eq!(session.groups.len(), 1, "Modify edits the group in place rather than creating another");
    let gr = &session.groups[0];
    assert_eq!(gr.id.0, g);
    assert_eq!(gr.name, "Drums");
    assert_eq!(gr.members.iter().map(|m| m.0).collect::<Vec<_>>(), vec![tracks[0].0, tracks[1].0]);
}

#[test]
fn saved_mix_link_preset_restarts_and_applies_to_different_members() {
    let mut engine = soundcraft_engine::Engine::default();
    let s = engine.session_mut();
    let track =
        |s: &mut soundcraft_model::Session, name| s.add_track(soundcraft_model::TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some(name));
    let old = track(s, "Original member");
    let left = track(s, "New left");
    let right = track(s, "New right");
    let group = engine
        .execute("track.group", &json!({"tracks": [old], "mix_controls": ["volume", "pan"], "send_levels": [1], "insert_params": [0]}))
        .unwrap();
    let original_id = soundcraft_model::GroupId(group["group"].as_u64().unwrap());
    let original = engine.session().group(original_id).unwrap().clone();
    let mut app = SoundApp::new(engine, None, Services::default());
    app.dialogs.open_modify_group(&app.engine, original_id);
    let harness = |app| {
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        )
    };
    let mut old_app = harness(app);
    old_app.run_steps(4);
    old_app.get_by_role_and_label(Role::TextInput, "Link Preset Name").click();
    old_app.run_steps(2);
    old_app.event(Event::Text("Send and insert links".into()));
    old_app.run_steps(2);
    old_app.get_by_role_and_label(Role::Button, "Save Link Preset").click();
    old_app.run_steps(2);
    assert_eq!(old_app.state().engine.session().group(original_id), Some(&original));

    let saved = serde_json::to_vec(&old_app.state().ui).unwrap();
    let mut restarted_engine = soundcraft_engine::Engine::default();
    *restarted_engine.session_mut() = old_app.state().engine.session().clone();
    let mut restarted = SoundApp::new(restarted_engine, None, Services::default());
    restarted.ui = serde_json::from_slice(&saved).unwrap();
    restarted.run("edit.select", json!({"tracks": [left, right], "exact": true})).unwrap();
    menus::invoke_menu(&mut restarted, "track.group", "Track > Group...");
    let mut h = harness(restarted);
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "Recall Link Preset").click();
    h.run_steps(2);
    h.get_by_label("Send and insert links").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "OK").click();
    h.run_steps(3);

    let session = h.state().engine.session();
    assert_eq!(session.groups.len(), 2);
    assert_eq!(session.group(original_id), Some(&original));
    assert_eq!(session.groups[1].members, [left, right]);
    assert_eq!(session.groups[1].attributes, original.attributes);
}

#[test]
fn group_dialog_can_create_a_volume_only_mix_group() {
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    app.run("track.new", json!({"rows": [{"name": "First"}, {"name": "Second"}]})).unwrap();
    app.run("edit.select", json!({"tracks": ["First", "Second"], "exact": true})).unwrap();
    menus::invoke_menu(&mut app, "track.group", "Track > Group...");
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    for label in ["Mute", "Solo", "Record Enable"] {
        h.get_by_role_and_label(Role::CheckBox, label).click();
        h.run_steps(2);
    }
    h.get_by_role_and_label(Role::Button, "OK").click();
    h.run_steps(3);
    let app = h.state_mut();
    assert_eq!(app.engine.session().groups[0].attributes, ["volume"]);
    app.run("mix.volume", json!({"track": "First", "delta_db": -3.0})).unwrap();
    app.run("mix.mute", json!({"track": "First", "value": true})).unwrap();
    let session = app.engine.session();
    let first = &session.track_by_name("First").unwrap().mixer;
    let second = &session.track_by_name("Second").unwrap().mixer;
    assert_eq!((first.volume_db, second.volume_db), (-3.0, -3.0));
    assert!(first.mute);
    assert!(!second.mute);
}
