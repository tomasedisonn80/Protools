use egui::{accesskit::Role, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::{ChannelFormat, Route, TrackKind};
use soundcraft_ui_egui::{Services, SoundApp, menus::invoke_menu};

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn io_profile_round_trip_preserves_existing_routes_and_rejects_conflicting_path_layouts() {
    let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Io-Profile-Transfer").unwrap();
    let profile = folder.join("Booth.json");
    let mut donor = Engine::default();
    donor.execute("setup.io", &json!({"action":"create_bus","name":"Booth return","format":"mono"})).unwrap();
    donor.execute("setup.io", &json!({"action":"create_output","name":"Booth monitors","format":"stereo","first_channel":4})).unwrap();
    donor.execute("setup.io", &json!({"action":"set_output_color","name":"Booth monitors","color":[12,34,56]})).unwrap();
    let output = profile.clone();
    let services = Services {
        pick_save: Some(Box::new(move |purpose, _| {
            assert_eq!(purpose, "setup.io_profile_export");
            Some(output.clone())
        })),
        ..Default::default()
    };
    let mut app = SoundApp::new(donor, None, services);
    invoke_menu(&mut app, "setup.io_profile_export", "Setup > Export I/O Profile...");
    let mut author =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    author.run_steps(4);
    for label in ["Browse…", "OK"] {
        author.get_by_role_and_label(Role::Button, label).click();
        author.run_steps(3);
    }
    assert_eq!(author.state().ui.status, "I/O profile exported.");
    let bytes = std::fs::read(&profile).unwrap();
    let document: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(document["format"], "soundcraft-io-profile");
    assert_eq!(document["version"], 1);

    let mut recipient = Engine::default();
    let session = recipient.session_mut();
    session.comments = "Keep the field notes".into();
    let existing = session.add_bus("Existing return", ChannelFormat::Stereo);
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Existing production"));
    session.track_mut(track).unwrap().mixer.output = Route::Bus(existing);
    let picked = profile.clone();
    let services = Services {
        pick_open: Some(Box::new(move |purpose, extensions| {
            assert_eq!(purpose, "setup.io_profile_import");
            assert_eq!(extensions, ["json"]);
            Some(picked.clone())
        })),
        ..Default::default()
    };
    let mut app = SoundApp::new(recipient, None, services);
    invoke_menu(&mut app, "setup.io_profile_import", "Setup > Import I/O Profile...");
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    for label in ["Browse…", "OK"] {
        h.get_by_role_and_label(Role::Button, label).click();
        h.run_steps(3);
    }
    let app = h.state_mut();
    assert_eq!(app.ui.status, "I/O profile imported.");
    let session = app.engine.session();
    assert_eq!(session.comments, "Keep the field notes");
    assert_eq!(session.track(track).unwrap().mixer.output, Route::Bus(existing));
    assert_eq!(session.bus_by_name("Booth return").unwrap().format, ChannelFormat::Mono);
    let path = session.outputs.iter().find(|path| path.name == "Booth monitors").unwrap();
    assert_eq!((path.first_channel, path.format.channels()), (4, 2));
    assert_eq!(soundcraft_model::route_color::Path::Output("Booth monitors").color(&session.edit), Some([12, 34, 56]));
    let incompatible = folder.join("conflicting.json");
    let mut changed = document;
    changed["outputs"][1]["first_channel"] = json!(12);
    std::fs::write(&incompatible, serde_json::to_vec(&changed).unwrap()).unwrap();
    let before = app.engine.session_arc();
    assert!(app.run("setup.io_profile_import", json!({"path":incompatible})).is_err());
    assert!(std::sync::Arc::ptr_eq(&before, &app.engine.session_arc()));
    assert_eq!(std::fs::read(profile).unwrap(), bytes);
    std::fs::remove_dir_all(folder).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn new_session_chooser_applies_two_different_profiles_before_any_tracks_exist() {
    use egui::{Event, Key, Modifiers};
    use std::{cell::RefCell, collections::VecDeque};
    let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Create-Io-Profile").unwrap();
    let projects = folder.join("Projects");
    std::fs::create_dir(&projects).unwrap();
    let booth_file = folder.join("Booth paths.json");
    let theater_file = folder.join("Theater paths.json");
    for (path, main, format, first, cue) in [
        (&booth_file, "Booth speakers", ChannelFormat::Stereo, 2, "Booth talkback"),
        (&theater_file, "Theater speakers", ChannelFormat::Surround51, 8, "Theater return"),
    ] {
        let mut writer = Engine::default();
        let s = writer.session_mut();
        let main_path = &mut s.outputs[0];
        main_path.name = main.into();
        main_path.format = format;
        main_path.first_channel = first;
        s.add_bus(cue, ChannelFormat::Mono);
        writer.execute("setup.io_profile_export", &json!({"path":path})).unwrap();
    }
    let sequence = RefCell::new(VecDeque::from([booth_file.clone(), theater_file.clone()]));
    let location = projects.clone();
    let services = Services {
        pick_open: Some(Box::new(move |purpose, types| {
            assert_eq!(purpose, "setup.io_profile_import");
            assert_eq!(types, ["json"]);
            sequence.borrow_mut().pop_front()
        })),
        pick_folder: Some(Box::new(move |_| Some(location.clone()))),
        ..Default::default()
    };
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            SoundApp::new(Engine::default(), None, services),
        );
    for (name, main, width, first, cue) in
        [("Dialogue", "Booth speakers", 2, 2, "Booth talkback"), ("Screening", "Theater speakers", 6, 8, "Theater return")]
    {
        invoke_menu(h.state_mut(), "session.new", "File > New...");
        h.run_steps(4);
        h.get_by_role_and_label(Role::TextInput, "Name").focus();
        h.run_steps(2);
        h.key_press_modifiers(Modifiers::COMMAND, Key::A);
        h.event(Event::Text(name.into()));
        h.run_steps(2);
        for label in ["Choose I/O Profile…", "Browse…", "Create"] {
            h.get_by_role_and_label(Role::Button, label).click();
            h.run_steps(3);
        }
        let app = h.state_mut();
        let path = projects.join(name).join(format!("{name}.scraft"));
        assert_eq!(app.engine.path.as_deref(), path.to_str(), "{}", app.ui.status);
        let check = |engine: &Engine| {
            let session = engine.session();
            assert!(session.tracks.is_empty());
            assert_eq!(session.outputs.len(), 1);
            assert_eq!(session.outputs[0].name, main);
            assert_eq!(session.outputs[0].first_channel, first);
            assert_eq!(session.main_format().channels(), width);
            assert_eq!(session.bus_by_name(cue).unwrap().format, ChannelFormat::Mono);
        };
        check(&app.engine);
        let mut reread = Engine::default();
        reread.execute("session.open", &json!({"path":path})).unwrap();
        check(&reread);
    }
    let app = h.state_mut();
    let before = app.engine.session_arc();
    let path = app.engine.path.clone();
    let broken = folder.join("Unreadable profile.json");
    std::fs::write(&broken, br#"{"format":"soundcraft-io-profile","version":37}"#).unwrap();
    assert!(app.run("session.new", json!({"name":"Failed creation","location":projects,"io_profile":broken})).is_err());
    assert_eq!(app.engine.path, path);
    assert!(std::sync::Arc::ptr_eq(&before, &app.engine.session_arc()));
    assert!(!projects.join("Failed creation").exists());
    std::fs::remove_dir_all(folder).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn saved_session_output_map_restores_compatible_channels_and_reports_unavailable_ports() {
    use soundcraft_playback::Player;
    let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Saved-Output-Map").unwrap();
    let project = folder.join("Scene routing.scraft");
    let mut engine = Engine::default();
    engine.execute("setup.io", &json!({"action":"rename_output","name":"Out 1-2","new_name":"Main wall"})).unwrap();
    engine.execute("setup.io", &json!({"action":"create_output","name":"Isolation booth","format":"mono","first_channel":6})).unwrap();
    engine.execute("setup.io", &json!({"action":"create_output","name":"Removed output","format":"mono","first_channel":0})).unwrap();
    let s = engine.session_mut();
    let main = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Narration"));
    let booth = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Booth mic"));
    s.track_mut(main).unwrap().mixer.output = Route::Hardware("Main wall".into());
    s.track_mut(booth).unwrap().mixer.output = Route::Hardware("Isolation booth".into());

    let mut author =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            SoundApp::new(engine, None, Services::default()),
        );
    author.state_mut().ui.show_io_setup = true;
    author.run_steps(4);
    author.get_by_role_and_label(Role::Button, "Capture Session Output Map").click();
    author.run_steps(3);
    assert_eq!(author.state().ui.status, "Captured 3 output path(s)");
    let writer = author.state_mut();
    writer.run("setup.io", json!({"action":"assign_output","name":"Main wall","first_channel":1})).unwrap();
    writer.run("setup.io", json!({"action":"assign_output","name":"Isolation booth","first_channel":1})).unwrap();
    writer.run("setup.io", json!({"action":"delete_output","name":"Removed output"})).unwrap();
    writer.run("session.save_as", json!({"path":project})).unwrap();
    drop(author);

    let mut engine = Engine::default();
    engine.execute("session.open", &json!({"path":project})).unwrap();
    let (player, _) = Player::callback_fixture(engine.session_arc());
    let mut app = SoundApp::new(engine, Some(player), Services::default());
    app.ui.audio.output = Some("Configured fixture speakers".into());
    app.ui.show_io_setup = true;
    let preferences = app.ui.audio.clone();
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    h.get_by_label("Saved hardware channels are unavailable");
    h.get_by_label("Output path is missing");
    let comparison = h.state_mut().run("setup.compare_session_output_map", json!({})).unwrap();
    assert_eq!(comparison["output_channels"], 2);
    assert_eq!(comparison["assignments"][0]["current_first_channel"], 1);
    h.get_by_role_and_label(Role::Button, "Restore Session Output Map").click();
    h.run_steps(4);

    let app = h.state_mut();
    assert_eq!(app.ui.status, "Restored 1 output path(s) · 2 unavailable");
    assert_eq!(app.ui.audio, preferences);
    let session = app.engine.session();
    assert_eq!(session.outputs.iter().map(|output| output.first_channel).collect::<Vec<_>>(), [0, 1]);
    assert_eq!(session.track(main).unwrap().mixer.output, Route::Hardware("Main wall".into()));
    assert_eq!(session.track(booth).unwrap().mixer.output, Route::Hardware("Isolation booth".into()));
    app.run("session.save", json!({})).unwrap();
    let mut persisted = Engine::default();
    persisted.execute("session.open", &json!({"path":project})).unwrap();
    assert_eq!(persisted.session().outputs[0].first_channel, 0);
    let stored = soundcraft_engine::session_output_map(persisted.session(), 2).unwrap();
    assert_eq!(stored[1].saved_first_channel, 6);
    assert!(stored[1].issue.is_some());
    std::fs::remove_dir_all(folder).unwrap();
}
