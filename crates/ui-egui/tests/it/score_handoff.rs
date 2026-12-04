use egui::{accesskit::Role, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::{Engine, edit::place_clip};
use soundcraft_midi::{Note, Sequence};
use soundcraft_model::{Clip, TrackId};
use soundcraft_ui_egui::{Services, SoundApp, menus::invoke_menu};
use std::cell::RefCell;
use std::rc::Rc;

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn notation_handoff_cancels_cleanly_and_launches_once_with_only_the_checked_parts() {
    let directory = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Notation-Handoff").unwrap();
    let application = directory.join("Fixture Notation App");
    let output = directory.join("Transfer score.musicxml");
    std::fs::write(&application, b"original local fixture used by the injected host").unwrap();
    let launches = Rc::new(RefCell::new(Vec::new()));
    let chosen = application.clone();
    let picked = output.clone();
    let received = Rc::clone(&launches);
    let services = Services {
        pick_notation_companion: Some(Box::new(move || Some(chosen.clone()))),
        pick_save: Some(Box::new(move |purpose, _| {
            assert_eq!(purpose, "file.prepare_score_handoff");
            Some(picked.clone())
        })),
        launch_notation_companion: Some(Box::new(move |program, file| {
            let bytes = std::fs::read(file).map_err(|error| error.to_string())?;
            received.borrow_mut().push((program.to_owned(), file.to_owned(), bytes));
            Ok(())
        })),
        ..Default::default()
    };
    let mut app = SoundApp::new(Engine::default(), None, services);
    for (name, pitch) in [("Brass Opening", 60), ("Clarinet Answer", 67)] {
        let id = app.run("track.new", json!({"name":name,"kind":"midi"})).unwrap()["tracks"][0].as_u64().unwrap();
        let session = app.engine.session_mut();
        let sequence = Sequence {
            notes: vec![Note { pitch, length: 960, velocity: 100, release_velocity: 64, channel: 0, start: 0, muted: false }],
            ..Sequence::default()
        };
        let clip = Clip::midi(session.new_clip_id(), name, 0, 48_000, sequence);
        place_clip(session, TrackId(id), clip);
    }
    app.run("edit.select", json!({"tracks":[]})).unwrap();
    let initial = serde_json::to_vec(app.engine.session()).unwrap();
    invoke_menu(&mut app, "ui.open_score_handoff", "File > Export > Open Score in Notation App...");
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    for button in ["Choose Notation App…", "Browse…", "Cancel"] {
        h.get_by_label(button).click();
        h.run_steps(3);
    }
    assert!(launches.borrow().is_empty());
    assert!(!output.exists());
    assert_eq!(serde_json::to_vec(h.state().engine.session()).unwrap(), initial);

    invoke_menu(h.state_mut(), "ui.open_score_handoff", "File > Export > Open Score in Notation App...");
    h.run_steps(4);
    for button in ["Choose Notation App…", "Browse…"] {
        h.get_by_label(button).click();
        h.run_steps(3);
    }
    h.get_by_role_and_label(Role::CheckBox, "Clarinet Answer").click();
    h.run_steps(3);
    h.get_by_label("Open in Notation App").click();
    h.run_steps(3);

    let records = launches.borrow();
    let [(program, file, bytes)] = &records[..] else { panic!("expected one invocation, got {}", records.len()) };
    assert_eq!((program, file), (&application, &output));
    assert_eq!(*bytes, std::fs::read(&output).unwrap());
    let xml = std::str::from_utf8(bytes).unwrap();
    assert!(xml.contains("<score-partwise") && xml.contains("<part-name>Brass Opening</part-name>"));
    assert!(!xml.contains("<part-name>Clarinet Answer</part-name>"));
    assert_eq!(serde_json::to_vec(h.state().engine.session()).unwrap(), initial);
    std::fs::remove_dir_all(directory).unwrap();
}
