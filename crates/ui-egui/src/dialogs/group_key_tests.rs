use super::*;
use egui_kittest::{Harness, kittest::Queryable};

#[test]
fn banked_group_keys_survive_save_and_address_same_letter_independently() {
    let mut app = SoundApp::new(Engine::default(), None, crate::Services::default());
    app.run("track.new", json!({"rows": [{"name": "First bank"}, {"name": "Later bank"}]})).unwrap();
    let group = |app: &mut SoundApp, name: &str, track: &str| app.run("track.group", json!({"name": name, "tracks": [track]})).unwrap();
    let first = group(&mut app, "Legacy single letter", "First bank");
    for index in 1..26 {
        group(&mut app, &format!("Bulk {index}"), "First bank");
    }
    let second = group(&mut app, "Later Bank Group", "Later bank");
    let first = GroupId(first["group"].as_u64().unwrap());
    let second_id = GroupId(second["group"].as_u64().unwrap());
    assert_eq!(second["key"], "2a");
    assert_eq!(app.engine.session().group(first).unwrap().letter, 'a');
    assert!(app.engine.session().group(first).unwrap().attributes.iter().all(|item| !item.contains("bank:")));
    assert!(app.dialogs.open_modify_group(&app.engine, second_id));

    let mut h = Harness::builder()
        .with_context_setup(|ctx| {
            crate::framework::install_headless(ctx);
            crate::fonts::install(ctx, false);
        })
        .with_size(vec2(900.0, 720.0))
        .build_ui_state(|ui, app| show(app, ui.ctx()), app);
    h.run_steps(3);
    let replace_key = |h: &mut Harness<'_, SoundApp>, value: &str| {
        h.get_by_role_and_label(egui::Role::TextInput, "Group Key").focus();
        h.run_steps(2);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.event(egui::Event::Text(value.to_owned()));
        h.run_steps(2);
    };
    replace_key(&mut h, "a");
    assert!(h.query_by_label("Use an unused letter or a bank number followed by a letter").is_some());
    replace_key(&mut h, "4a");
    h.get_by_role_and_label(egui::Role::Button, "OK").click();
    h.run_steps(2);
    let app = h.state_mut();
    assert_eq!(soundcraft_engine::group_keys::GroupKey::of(app.engine.session().group(second_id).unwrap()).to_string(), "4a");

    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-group-banks").unwrap();
    let path = dir.join("Group keys.scraft");
    app.run("session.save_as", json!({"path": path})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path": path})).unwrap();
    assert_eq!(reopened.session().groups.len(), 27);
    assert_eq!(reopened.session().group(first).unwrap().letter, 'a');
    reopened.execute("track.group_toggle", &json!({"group": "4a"})).unwrap();
    assert!(reopened.session().group(first).unwrap().active);
    assert!(!reopened.session().group(second_id).unwrap().active);
    reopened.execute("track.group_toggle", &json!({"group": "a"})).unwrap();
    assert!(!reopened.session().group(first).unwrap().active);
    assert!(!reopened.session().group(second_id).unwrap().active);
    assert_eq!(reopened.execute("track.group_duplicate", &json!({"group": "4a"})).unwrap()["key"], "2a");
    std::fs::remove_dir_all(dir).unwrap();
}
