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
