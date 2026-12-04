use egui::{Event, accesskit::Role, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::{ChannelFormat, TrackKind};
use soundcraft_ui_egui::{Services, SoundApp, UiState, menus::invoke_menu, preferences::PreferencesPage};

fn harness(app: SoundApp) -> Harness<'static, SoundApp> {
    Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 1000.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    )
}

fn launcher_preferences(h: &mut Harness<'_, SoundApp>, startup: bool, after_close: bool) {
    let app = h.state_mut();
    let initial = (app.ui.launcher_at_startup, app.ui.launcher_after_close);
    app.ui.preferences_page = PreferencesPage::Display;
    app.ui.show_preferences = true;
    h.run_steps(4);
    h.get_by_role_and_label(Role::TextInput, "Search").focus();
    h.run_steps(2);
    h.event(Event::Text("Dashboard".into()));
    h.run_steps(3);
    for (label, prior, next) in
        [("Show Dashboard Window at Startup", initial.0, startup), ("Show Dashboard After Closing a Session", initial.1, after_close)]
    {
        if prior != next {
            h.get_by_role_and_label(Role::CheckBox, label).click();
            h.run_steps(2);
        }
    }
    assert_eq!((h.state().ui.launcher_at_startup, h.state().ui.launcher_after_close), initial);
    h.get_by_role_and_label(Role::Button, "OK").click();
    h.run_steps(3);
    assert_eq!((h.state().ui.launcher_at_startup, h.state().ui.launcher_after_close), (startup, after_close));
    assert!(h.state_mut().take_recent_changed());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn restarting_and_closing_apply_independent_launcher_preferences_and_open_real_sessions() {
    let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Session-Launcher").unwrap();
    let saved = folder.join("Existing edit.scraft");
    let preferences = folder.join("Desktop settings.json");
    let mut writer = Engine::default();
    let track = writer.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Existing dialogue"));
    writer.execute("session.save_as", &json!({"path":saved})).unwrap();
    let document_before = std::fs::read(&saved).unwrap();

    let mut preferences_window = harness(SoundApp::new(Engine::default(), None, Services::default()));
    launcher_preferences(&mut preferences_window, true, false);
    std::fs::write(&preferences, serde_json::to_vec(&preferences_window.state().ui).unwrap()).unwrap();
    drop(preferences_window);

    let restore_settings = || serde_json::from_slice::<UiState>(&std::fs::read(&preferences).unwrap()).unwrap();
    let mut startup = SoundApp::new(Engine::default(), None, Services::default());
    startup.ui = restore_settings();
    startup.show_session_launcher_on_startup(true);
    assert_eq!(startup.dialogs.open_name(), None);
    startup.show_session_launcher_on_startup(false);
    startup.run("session.open", json!({"path":saved})).unwrap();
    assert_eq!(startup.dialogs.open_name(), None);
    startup.run("session.close", json!({})).unwrap();
    assert_eq!(startup.dialogs.open_name(), None);
    startup.show_session_launcher_on_startup(false);
    let mut first = harness(startup);
    assert_eq!(first.state().dialogs.open_name(), Some("session_launcher"));
    first.get_by_role_and_label(Role::Button, "New Session…").click();
    first.run_steps(4);
    assert_eq!(first.state().dialogs.open_name(), Some("new_session"));
    first.get_by_role_and_label(Role::TextInput, "Name").focus();
    first.run_steps(2);
    first.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    first.event(Event::Text("Created through launcher".into()));
    first.run_steps(2);
    first.get_by_role_and_label(Role::Button, "Create").click();
    first.run_steps(3);
    assert_eq!(first.state().engine.session().name, "Created through launcher");
    invoke_menu(first.state_mut(), "session.close", "File > Close Session");
    first.run_steps(3);
    assert_eq!(first.state().dialogs.open_name(), None);

    launcher_preferences(&mut first, false, true);
    std::fs::write(&preferences, serde_json::to_vec(&first.state().ui).unwrap()).unwrap();
    drop(first);
    let source = saved.clone();
    let services = Services {
        pick_open: Some(Box::new(move |purpose, _| {
            assert_eq!(purpose, "session.open");
            Some(source.clone())
        })),
        ..Default::default()
    };
    let mut after_close = SoundApp::new(Engine::default(), None, services);
    after_close.ui = restore_settings();
    after_close.show_session_launcher_on_startup(false);
    assert_eq!(after_close.dialogs.open_name(), None);
    after_close.run("session.open", json!({"path":saved})).unwrap();
    after_close.run("track.rename", json!({"track":track,"name":"Unsaved local edit"})).unwrap();
    let mut second = harness(after_close);
    invoke_menu(second.state_mut(), "session.close", "File > Close Session");
    second.run_steps(4);
    assert_eq!(second.state().dialogs.open_name(), Some("save_changes"));
    second.get_by_role_and_label(Role::Button, "Cancel").click();
    second.run_steps(3);
    assert_eq!(second.state().dialogs.open_name(), None);
    assert_eq!(second.state().engine.path.as_deref(), saved.to_str());
    invoke_menu(second.state_mut(), "session.close", "File > Close Session");
    second.run_steps(3);
    second.get_by_role_and_label(Role::Button, "Don't Save").click();
    second.run_steps(3);
    assert_eq!(second.state().dialogs.open_name(), Some("session_launcher"));
    second.get_by_role_and_label(Role::Button, "Open Session…").click();
    second.run_steps(3);
    for button in ["Browse…", "OK"] {
        second.get_by_role_and_label(Role::Button, button).click();
        second.run_steps(3);
    }
    assert_eq!(second.state().engine.path.as_deref(), saved.to_str());
    assert_eq!(second.state().engine.session().track(track).unwrap().name, "Existing dialogue");
    assert_eq!(std::fs::read(saved).unwrap(), document_before);
    std::fs::remove_dir_all(folder).unwrap();
}
