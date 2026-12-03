//! #651: the Tracks and Groups lists publish their rows to AccessKit, by name, so screen readers
//! can read them and tests can reach them by label instead of by geometry.

use egui::accesskit::{Role, Toggled};
use egui::vec2;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use serde_json::json;
use soundcraft_ui_egui::{Services, SoundApp};

fn harness() -> Harness<'static, SoundApp> {
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    let first = app.engine.session().tracks.first().map(|t| t.id.0).unwrap_or_default();
    app.run("track.group", json!({"name": "Rhythm", "tracks": [first]})).unwrap();
    app.engine.session_mut().edit.selected_tracks.clear();
    harness_for(app)
}

fn harness_for(app: SoundApp) -> Harness<'static, SoundApp> {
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
    h
}

#[test]
fn tracks_list_rows_are_named_and_report_their_selection() {
    let mut h = harness();
    let tracks: Vec<(u64, String)> = h.state().engine.session().tracks.iter().map(|t| (t.id.0, t.name.clone())).collect();
    assert!(tracks.len() >= 2);
    for (_, name) in &tracks {
        assert_eq!(h.get_by_role_and_label(Role::Button, name).accesskit_node().toggled(), Some(Toggled::False), "{name}");
    }
    let (id, name) = &tracks[1];
    h.get_by_role_and_label(Role::Button, name).click();
    h.run_steps(2);
    assert_eq!(h.state().engine.session().edit.selected_tracks.iter().map(|t| t.0).collect::<Vec<_>>(), vec![*id]);
    assert_eq!(h.get_by_role_and_label(Role::Button, name).accesskit_node().toggled(), Some(Toggled::True));
}

#[test]
fn groups_list_rows_are_named_and_report_whether_the_group_is_active() {
    let mut h = harness();
    h.get_by_label("<ALL>");
    assert_eq!(h.get_by_role_and_label(Role::CheckBox, "Rhythm").accesskit_node().toggled(), Some(Toggled::True));
    h.get_by_role_and_label(Role::CheckBox, "Rhythm").click();
    h.run_steps(2);
    assert!(h.state().engine.session().groups.iter().all(|g| !g.active));
    assert_eq!(h.get_by_role_and_label(Role::CheckBox, "Rhythm").accesskit_node().toggled(), Some(Toggled::False));
}

#[test]
fn group_letters_toggle_only_with_groups_keyboard_focus() {
    let mut h = harness();
    let before = h.state().engine.session().groups[0].clone();
    assert_eq!(before.letter, 'a');
    assert!(before.active);

    h.get_by_role_and_label(Role::Button, "Group Keyboard Focus").click();
    h.run_steps(2);
    h.key_press(egui::Key::A);
    h.run_steps(2);
    assert!(!h.state().engine.session().groups[0].active);

    h.get_by_role_and_label(Role::TextInput, "Find Clips").click();
    h.run_steps(2);
    h.key_press(egui::Key::A);
    h.event(egui::Event::Text("a".into()));
    h.run_steps(2);
    assert_eq!(h.get_by_role_and_label(Role::TextInput, "Find Clips").accesskit_node().value().as_deref(), Some("a"));
    assert!(!h.state().engine.session().groups[0].active);
    assert_eq!(h.state().engine.session().groups[0].members, before.members);
}

#[test]
fn groups_panel_distinguishes_partial_full_and_extra_track_selection() {
    let mut engine = soundcraft_engine::Engine::default();
    engine.execute("track.new", &json!({"rows": [{"name": "Kick"}, {"name": "Snare"}, {"name": "Room"}]})).unwrap();
    engine.execute("track.group", &json!({"name": "Rhythm", "tracks": ["Kick", "Snare"]})).unwrap();
    let mut h = harness_for(SoundApp::new(engine, None, Services::default()));

    for enabled in [Toggled::True, Toggled::False] {
        for (tracks, text, description) in [
            (vec!["Kick"], "Partial", "Some group tracks selected"),
            (vec!["Kick", "Snare"], "All", "Only the group tracks are selected"),
            (vec!["Kick", "Snare", "Room"], "All + Others", "The group tracks and other tracks are selected"),
        ] {
            h.state_mut().run("edit.select", json!({"tracks": tracks, "exact": true})).unwrap();
            h.run_steps(2);
            let node = h.get_by_role_and_label(Role::CheckBox, "Rhythm");
            assert_eq!(node.accesskit_node().toggled(), Some(enabled));
            assert_eq!(node.accesskit_node().description().as_deref(), Some(description));
            let rect = node.rect();
            assert!(h.output().shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(label)
                if label.galley.text() == text && rect.contains(label.pos))));
        }
        h.state_mut().run("track.group_toggle", json!({"group": "Rhythm"})).unwrap();
    }
}

#[test]
fn filtering_groups_shows_combined_groups_in_each_type_without_editing_memberships() {
    let mut engine = soundcraft_engine::Engine::default();
    engine.execute("track.new", &json!({"name": "Lead"})).unwrap();
    for (name, edit, mix) in [("Edit only", true, false), ("Mix only", false, true), ("Edit and Mix", true, true)] {
        engine.execute("track.group", &json!({"name": name, "track": "Lead", "edit": edit, "mix": mix})).unwrap();
    }
    let mut h = harness_for(SoundApp::new(engine, None, Services::default()));
    let before = h.state().engine.session_arc();
    for (label, edit, mix) in [("Edit Groups", true, false), ("Mix Groups", false, true), ("All Groups", true, true)] {
        h.get_by_role_and_label(Role::Button, "Filter Groups").click();
        h.run_steps(2);
        h.get_by_label(label).click();
        h.run_steps(2);
        assert_eq!(h.query_by_role_and_label(Role::CheckBox, "Edit only").is_some(), edit);
        assert_eq!(h.query_by_role_and_label(Role::CheckBox, "Mix only").is_some(), mix);
        h.get_by_role_and_label(Role::CheckBox, "Edit and Mix");
        h.get_by_role_and_label(Role::Button, "<ALL>");
        assert!(std::sync::Arc::ptr_eq(&before, &h.state().engine.session_arc()));
    }
}

#[test]
fn duplicate_group_menu_makes_a_distinct_inactive_group() {
    let mut h = harness();
    h.get_by_role_and_label(Role::CheckBox, "Rhythm").click();
    h.run_steps(2);
    let original = h.state().engine.session().groups[0].clone();
    open_group_context_menu(&mut h, "Rhythm");
    h.get_by_label("Duplicate Group").click();
    h.run_steps(2);
    let copy = h.get_by_role_and_label(Role::CheckBox, "Rhythm Copy");
    assert_eq!(copy.accesskit_node().toggled(), Some(Toggled::False));
    let groups = &h.state().engine.session().groups;
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0], original);
    assert_ne!(groups[1].id, original.id);
    assert_eq!(groups[1].members, original.members);
    assert_eq!(groups[1].attributes, original.attributes);
}

fn open_group_context_menu(h: &mut Harness<'_, SoundApp>, name: &str) {
    let position = h.get_by_role_and_label(Role::CheckBox, name).rect().center();
    h.event(egui::Event::PointerMoved(position));
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: position, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE });
        h.run_steps(1);
    }
}

#[test]
fn show_only_group_tracks_reveals_members_from_the_groups_menu() {
    let mut engine = soundcraft_engine::Engine::default();
    engine.execute("track.new", &json!({"rows": [{"name": "Lead"}, {"name": "Drums"}, {"name": "Room"}]})).unwrap();
    engine.execute("track.hide", &json!({"track": "Lead", "hidden": true})).unwrap();
    engine.execute("track.group", &json!({"name": "Live", "tracks": ["Lead", "Drums"]})).unwrap();
    let mut h = harness_for(SoundApp::new(engine, None, Services::default()));
    open_group_context_menu(&mut h, "Live");
    h.get_by_label("Show Only Group Tracks").click();
    h.run_steps(2);
    let s = h.state().engine.session();
    assert!(!s.track_by_name("Lead").unwrap().hidden);
    assert!(!s.track_by_name("Drums").unwrap().hidden);
    assert!(s.track_by_name("Room").unwrap().hidden);
}

#[test]
fn closing_a_folder_in_the_track_list_preserves_nested_disclosure_and_hidden_tracks() {
    let mut engine = soundcraft_engine::Engine::default();
    engine
        .execute(
            "track.new",
            &json!({"rows": [
                {"kind": "folder", "name": "Band"}, {"kind": "folder", "name": "Vocals"},
                {"name": "Lead"}, {"name": "Hidden take"}, {"name": "Outside"}
            ]}),
        )
        .unwrap();
    engine.execute("track.move_to_folder", &json!({"tracks": ["Vocals", "Hidden take"], "folder": "Band"})).unwrap();
    engine.execute("track.move_to_folder", &json!({"track": "Lead", "folder": "Vocals"})).unwrap();
    engine.execute("track.hide", &json!({"track": "Hidden take", "hidden": true})).unwrap();
    let mut h = harness_for(SoundApp::new(engine, None, Services::default()));

    let nested = h.get_by_role_and_label(Role::DisclosureTriangle, "Collapse members of Vocals");
    assert_eq!(nested.accesskit_node().data().is_expanded(), Some(true));
    nested.click();
    h.run_steps(2);
    assert!(h.query_by_role_and_label(Role::Button, "Lead").is_none());
    assert!(h.query_by_role_and_label(Role::Button, "Hidden take").is_some());

    h.get_by_role_and_label(Role::DisclosureTriangle, "Collapse members of Band").click();
    h.run_steps(2);
    for hidden in ["Vocals", "Lead", "Hidden take"] {
        assert!(h.query_by_role_and_label(Role::Button, hidden).is_none());
    }
    assert!(h.query_by_role_and_label(Role::Button, "Outside").is_some());
    let outer = h.get_by_role_and_label(Role::DisclosureTriangle, "Expand members of Band");
    assert_eq!(outer.accesskit_node().data().is_expanded(), Some(false));
    outer.click();
    h.run_steps(2);

    assert!(h.query_by_role_and_label(Role::Button, "Hidden take").is_some());
    assert!(h.state().engine.session().track_by_name("Hidden take").unwrap().hidden);
    assert!(h.query_by_role_and_label(Role::Button, "Lead").is_none());
    h.get_by_role_and_label(Role::DisclosureTriangle, "Expand members of Vocals").click();
    h.run_steps(2);
    assert!(h.query_by_role_and_label(Role::Button, "Lead").is_some());
}

#[test]
fn tracks_list_visibility_menu_uses_the_time_selection() {
    let mut engine = soundcraft_engine::demo::demo_engine();
    engine.execute("track.new", &json!({"name": "Empty"})).unwrap();
    engine.execute("track.hide", &json!({"track": "Hats", "hidden": true})).unwrap();
    engine.execute("edit.select", &json!({"start": 0, "end": 16})).unwrap();
    let mut h = harness_for(SoundApp::new(engine, None, Services::default()));

    h.get_by_role_and_label(Role::Button, "Track List Options").click();
    h.run_steps(2);
    h.get_by_label("Show Tracks with Clips in Selection").click();
    h.run_steps(2);
    let session = h.state().engine.session();
    assert!(!session.track_by_name("Hats").unwrap().hidden);
    assert!(session.track_by_name("Kick").unwrap().hidden);
    assert!(session.track_by_name("Empty").unwrap().hidden);
}

#[test]
fn folder_delete_menu_can_keep_members_delete_the_subtree_or_cancel() {
    for (button, removes_folder, removes_members) in [("Cancel", false, false), ("Keep Members", true, false), ("Delete Members", true, true)] {
        let mut engine = soundcraft_engine::Engine::default();
        engine
            .execute(
                "track.new",
                &json!({"rows": [
                    {"kind": "folder", "name": "Band"}, {"kind": "folder", "name": "Vocals"}, {"name": "Lead"}, {"name": "Outside"}
                ]}),
            )
            .unwrap();
        engine.execute("track.move_to_folder", &json!({"track": "Vocals", "folder": "Band"})).unwrap();
        engine.execute("track.move_to_folder", &json!({"track": "Lead", "folder": "Vocals"})).unwrap();
        engine.execute("edit.select", &json!({"tracks": ["Band"]})).unwrap();
        let mut app = SoundApp::new(engine, None, Services::default());
        soundcraft_ui_egui::menus::invoke_menu(&mut app, "track.delete", "Track > Delete");
        assert_eq!(app.dialogs.open_name(), Some("delete_folder_tracks"));
        let mut h = harness_for(app);

        h.get_by_label(button).click();
        h.run_steps(2);
        let s = h.state().engine.session();
        assert_eq!(s.track_by_name("Band").is_none(), removes_folder);
        assert_eq!(s.track_by_name("Vocals").is_none(), removes_members);
        assert_eq!(s.track_by_name("Lead").is_none(), removes_members);
        assert!(s.track_by_name("Outside").is_some());
        if removes_folder && !removes_members {
            let vocals = s.track_by_name("Vocals").unwrap();
            assert_eq!(vocals.folder, None);
            assert_eq!(s.track_by_name("Lead").unwrap().folder, Some(vocals.id));
        }
    }
}

#[test]
fn tracks_list_options_sort_by_name_and_type() {
    let mut engine = soundcraft_engine::Engine::default();
    engine
        .execute(
            "track.new",
            &json!({"rows": [
                {"name": "Zulu"}, {"kind": "aux", "name": "alpha"}, {"name": "Beta"}, {"kind": "midi", "name": "Delta"}
            ]}),
        )
        .unwrap();
    let mut h = harness_for(SoundApp::new(engine, None, Services::default()));

    for (label, expected) in
        [("Sort Tracks by Name", ["alpha", "Beta", "Delta", "Zulu"]), ("Sort Tracks by Type", ["Beta", "Zulu", "alpha", "Delta"])]
    {
        h.get_by_role_and_label(Role::Button, "Track List Options").click();
        h.run_steps(2);
        h.get_by_label(label).click();
        h.run_steps(2);
        let positions = expected.map(|name| h.get_by_role_and_label(Role::Button, name).rect().top());
        assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(h.state().engine.session().tracks.iter().map(|track| track.name.as_str()).collect::<Vec<_>>(), expected);
    }
}
