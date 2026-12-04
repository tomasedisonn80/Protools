//! Track presets capture the hosted plugin's current state before writing the model.

#[path = "../../../clap-host/tests/common/mod.rs"]
mod common;

use egui_kittest::{Harness, kittest::Queryable};
use serde_json::{Value, json};
use soundcraft_engine::Engine;
use soundcraft_model::{ChannelFormat, Insert, Route, TrackKind, b64};
use soundcraft_playback::Player;
use soundcraft_ui_egui::{MainWindow, Services, SoundApp};

#[test]
fn track_preset_captures_live_plugin_state_before_serializing() {
    common::fixture_dir();
    let mut engine = Engine::default();
    let track = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Vox"));
    engine.session_mut().track_mut(track).unwrap().mixer.inserts[0] = Some(Insert::new("clap:org.soundcraft.test.gain"));
    let player = Player::new(engine.session_arc());
    let states = player.capture_states();
    assert_eq!(states.len(), 1, "the synthetic CLAP plugin must load even without an audio device");
    assert_eq!((states[0].0, states[0].1), (track, 0));
    let live = states[0].2.clone();

    // The model still holds the earlier capture while the live plugin has its current settings.
    let stale: Vec<u8> = [0.25_f64, 0.0].into_iter().flat_map(f64::to_le_bytes).collect();
    assert_ne!(live, stale);
    engine.session_mut().track_mut(track).unwrap().mixer.inserts[0].as_mut().unwrap().set_state_bytes(&stale);
    let mut app = SoundApp::new(engine, Some(player), Services::default());
    assert_eq!(app.engine.session().track(track).unwrap().mixer.inserts[0].as_ref().unwrap().state_bytes(), Some(stale));

    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("track-preset-state-{}.json", std::process::id()));
    app.run("track.save_preset", json!({"track": track.0, "path": path.to_string_lossy()})).unwrap();
    let preset: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    std::fs::remove_file(path).unwrap();
    assert_eq!(preset["mixer"]["inserts"][0]["state"], b64::encode(&live), "the preset must contain the current hosted state");
}

#[test]
fn folder_preset_dialog_can_save_the_folder_alone_and_recall_it() {
    let mut engine = Engine::default();
    engine.execute("track.new", &json!({"kind": "folder", "name": "Vocals"})).unwrap();
    engine.execute("track.new", &json!({"name": "Lead"})).unwrap();
    engine.execute("track.move_to_folder", &json!({"track": "Lead", "folder": "Vocals"})).unwrap();
    engine.execute("edit.select", &json!({"track": "Vocals"})).unwrap();

    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("folder-preset-dialog-{}.json", std::process::id()));
    let save = path.clone();
    let open = path.clone();
    let services = Services {
        pick_save: Some(Box::new(move |_, _| Some(save.clone()))),
        pick_open: Some(Box::new(move |_, _| Some(open.clone()))),
        ..Services::default()
    };
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1400.0, 900.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            SoundApp::new(engine, None, services),
        );
    soundcraft_ui_egui::menus::invoke_menu(h.state_mut(), "track.save_preset", "Track > Save Track Preset...");
    h.run_steps(4);
    h.get_by_label("Include Member Tracks").click();
    h.run_steps(2);
    h.get_by_label("Inserts").click();
    h.run_steps(2);
    h.get_by_label("Automation").click();
    h.run_steps(2);
    h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Tags").focus();
    h.run_steps(2);
    h.event(egui::Event::Text(" dialogue, Film, DIALOGUE ".into()));
    h.run_steps(2);
    h.get_by_label("Browse…").click();
    h.run_steps(2);
    h.get_by_label("OK").click();
    h.run_steps(3);
    let preset: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(preset["tracks"].as_array().unwrap().len(), 1);
    assert_eq!(preset["recall"]["inserts"], false);
    assert_eq!(preset["recall"]["automation"], true);
    assert_eq!(preset["recall"]["comments"], true);
    assert_eq!(preset["tags"], json!(["dialogue", "Film"]));

    h.state_mut().run("session.new", json!({"name": "Receiver"})).unwrap();
    soundcraft_ui_egui::menus::invoke_menu(h.state_mut(), "track.load_preset", "Track > Load Track Preset...");
    h.run_steps(4);
    h.get_by_label("Browse…").click();
    h.run_steps(2);
    h.get_by_label("OK").click();
    h.run_steps(3);
    let s = h.state().engine.session();
    assert_eq!(s.tracks.len(), 1);
    assert!(s.track_by_name("Vocals").unwrap().is_folder());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn import_track_presets_uses_the_file_picker_order() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("preset-batch-dialog-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let paths = [dir.join("first.json"), dir.join("second.json")];
    let mut source = Engine::default();
    for (name, path) in ["First Track", "Second Track"].into_iter().zip(&paths) {
        source.execute("track.new", &json!({"name": name})).unwrap();
        source.execute("track.save_preset", &json!({"track": name, "path": path})).unwrap();
    }
    let service = Services {
        pick_open_many: Some(Box::new(move |purpose| {
            assert_eq!(purpose, "track.import_presets");
            vec![paths[1].clone(), paths[0].clone()]
        })),
        ..Services::default()
    };
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1400.0, 900.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            SoundApp::new(Engine::default(), None, service),
        );
    soundcraft_ui_egui::menus::invoke_menu(h.state_mut(), "track.import_presets", "Track > Import Track Presets...");
    h.run_steps(4);
    h.get_by_label("Browse…").click();
    h.run_steps(2);
    h.get_by_label("Import").click();
    h.run_steps(3);
    let s = h.state().engine.session();
    assert_eq!(s.tracks.iter().map(|track| track.name.as_str()).collect::<Vec<_>>(), ["Second Track", "First Track"]);
    assert_eq!(h.state().engine.undo_history().len(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn output_selector_inserts_an_aux_from_a_preset() {
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("preset-receiver-dialog-{}.json", std::process::id()));
    let mut preset = Engine::default();
    preset.execute("track.new", &json!({"name": "Aux Template", "kind": "aux", "format": "Stereo"})).unwrap();
    preset.session_mut().tracks[0].mixer.inserts[0] = Some(Insert::new("eq_7band"));
    preset.execute("track.save_preset", &json!({"path": path})).unwrap();

    let mut engine = Engine::default();
    engine.execute("track.new", &json!({"name": "Voice"})).unwrap();
    let picked = path.clone();
    let services = Services {
        pick_open: Some(Box::new(move |purpose, _| {
            assert_eq!(purpose, "track.preset_receiver");
            Some(picked.clone())
        })),
        ..Services::default()
    };
    let mut app = SoundApp::new(engine, None, services);
    app.ui.window = MainWindow::Mix;
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1400.0, 900.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    h.get_by_label("Output for Voice").click();
    h.run_steps(3);
    h.get_by_label("Create Aux from Preset…").click();
    h.run_steps(4);
    h.get_by_label("Browse…").click();
    h.run_steps(2);
    h.get_by_label("OK").click();
    h.run_steps(4);
    let s = h.state().engine.session();
    let voice = s.track_by_name("Voice").unwrap();
    let aux = s.track_by_name("Aux Template").unwrap();
    assert_eq!(voice.mixer.output, aux.mixer.input);
    assert_eq!(aux.mixer.output, Route::Main);
    assert_eq!(aux.mixer.inserts[0].as_ref().unwrap().plugin, "eq_7band");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn inserts_selector_recalls_only_the_saved_chain_on_its_own_track() {
    let mut engine = Engine::default();
    let s = engine.session_mut();
    let source = s.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Donor"));
    let target = s.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Receiver"));
    let donor = s.track_mut(source).unwrap();
    donor.mixer.volume_db = -19.0;
    let mut saved = Insert::new("compressor");
    saved.params.insert("threshold".into(), -20.0);
    donor.mixer.inserts[1] = Some(saved);
    let inserts = donor.mixer.inserts.clone();

    let receiver = s.track_mut(target).unwrap();
    receiver.mixer.volume_db = -7.0;
    let mut old = Insert::new("eq_7band");
    old.params.insert("gain".into(), 3.0);
    receiver.mixer.inserts[0] = Some(old);
    let mut send = soundcraft_model::SendSlot::new(Route::Main);
    send.level_db = -12.0;
    receiver.mixer.sends[0] = Some(send);
    receiver.instrument = Some(Insert::new("subtractive_synth"));
    let before = receiver.clone();

    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "recall-inserts-selector").unwrap();
    let path = dir.join("chain.json");
    engine.execute("track.save_preset", &json!({"path": path, "track": source})).unwrap();
    engine.execute("edit.select", &json!({"track": source})).unwrap();
    let path_to_pick = path.clone();
    let services = Services {
        pick_open: Some(Box::new(move |purpose, _| {
            assert_eq!(purpose, "track.recall_preset_inserts");
            Some(path_to_pick.clone())
        })),
        ..Services::default()
    };
    let mut app = SoundApp::new(engine, None, services);
    app.ui.window = MainWindow::Mix;
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1400.0, 900.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    h.get_by_label("Insert A for Receiver").click_secondary();
    h.run_steps(3);
    h.get_by_label("Recall Inserts from Track Preset…").click();
    h.run_steps(4);
    assert_eq!(h.state().dialogs.open_name(), Some("recall_preset_inserts"));
    let undo = h.state().engine.undo_history().len();
    h.get_by_label("Browse…").click();
    h.run_steps(3);
    h.get_by_label("OK").click();
    h.run_steps(4);
    let app = h.state_mut();
    let mut expected = before.clone();
    expected.mixer.inserts = inserts;
    assert_eq!(app.engine.session().track(target), Some(&expected));
    assert_eq!(app.engine.session().edit.selected_tracks, [source]);
    assert_eq!(app.engine.undo_history().len(), undo + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.engine.session().track(target), Some(&before));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn send_selector_recalls_only_the_saved_sends_on_its_own_track() {
    let mut engine = Engine::default();
    let s = engine.session_mut();
    let source = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Donor"));
    let target = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Receiver"));
    let bus = s.add_bus("Cue", ChannelFormat::Mono);
    let mut saved = soundcraft_model::SendSlot::new(Route::Bus(bus));
    saved.level_db = -17.0;
    saved.pre_fader = true;
    s.track_mut(source).unwrap().mixer.sends[0] = Some(saved.clone());
    let receiver = s.track_mut(target).unwrap();
    receiver.mixer.volume_db = -6.0;
    receiver.mixer.inserts[0] = Some(Insert::new("eq_7band"));
    receiver.lane_mut(&soundcraft_model::AutoParam::Volume).set_point(100, -12.0);
    let before = receiver.clone();

    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "recall-sends-selector").unwrap();
    let path = dir.join("sends.json");
    engine.execute("track.save_preset", &json!({"path": path, "track": source})).unwrap();
    engine.execute("edit.select", &json!({"track": source})).unwrap();
    let services = Services {
        pick_open: Some(Box::new(move |purpose, _| {
            assert_eq!(purpose, "track.recall_preset_sends");
            Some(path.clone())
        })),
        ..Services::default()
    };
    let mut app = SoundApp::new(engine, None, services);
    app.ui.window = MainWindow::Mix;
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1400.0, 900.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    h.get_by_label("Send A for Receiver").click();
    h.run_steps(3);
    h.get_by_label("Recall Sends from Track Preset…").click();
    h.run_steps(4);
    assert_eq!(h.state().dialogs.open_name(), Some("recall_preset_sends"));
    let undo = h.state().engine.undo_history().len();
    h.get_by_label("Browse…").click();
    h.run_steps(3);
    h.get_by_label("OK").click();
    h.run_steps(4);

    let app = h.state_mut();
    let mut expected = before.clone();
    expected.mixer.sends[0] = Some(saved);
    assert_eq!(app.engine.session().track(target), Some(&expected));
    assert_eq!(app.engine.session().edit.selected_tracks, [source]);
    assert_eq!(app.engine.undo_history().len(), undo + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.engine.session().track(target), Some(&before));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn new_tracks_creates_the_saved_kind_and_width_from_a_preset_in_one_edit() {
    use egui::accesskit::Role;

    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "new-track-from-preset").unwrap();
    let path = dir.join("Synth.json");
    let mut source = Engine::default();
    let s = source.session_mut();
    let id = s.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Preset Synth"));
    let track = s.track_mut(id).unwrap();
    track.mixer.volume_db = -11.0;
    let mut insert = Insert::new("compressor");
    insert.params.insert("threshold".into(), -23.0);
    track.mixer.inserts[2] = Some(insert);
    let mut instrument = Insert::new("subtractive_synth");
    instrument.params.insert("attack".into(), 0.25);
    track.instrument = Some(instrument);
    track.comments = "Excluded by the preset's recall mask".into();
    let saved = track.clone();
    source
        .execute(
            "track.save_preset",
            &json!({
                "path": path, "track": id, "recall": {"mixer": true, "inserts": true, "instrument": true}
            }),
        )
        .unwrap();

    let chosen = path.clone();
    let services = Services {
        pick_open: Some(Box::new(move |purpose, extensions| {
            assert_eq!(purpose, "track.import_presets");
            assert_eq!(extensions, ["json"]);
            Some(chosen.clone())
        })),
        ..Services::default()
    };
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1400.0, 900.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            SoundApp::new(Engine::default(), None, services),
        );
    soundcraft_ui_egui::menus::invoke_menu(h.state_mut(), "track.new", "Track > New...");
    h.run_steps(4);
    h.get_by_role_and_label(Role::RadioButton, "Track Preset").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Browse…").click();
    h.run_steps(3);
    assert!(h.state().engine.session().tracks.is_empty());
    assert!(h.state().engine.undo_history().is_empty());
    h.get_by_role_and_label(Role::Button, "Create").click();
    h.run_steps(4);

    let app = h.state_mut();
    assert_eq!(app.dialogs.open_name(), None);
    let session = app.engine.session();
    assert_eq!(session.tracks.len(), 1);
    let track = &session.tracks[0];
    assert_eq!(track.name, saved.name);
    assert_eq!(track.kind, TrackKind::Instrument);
    assert_eq!(track.format, ChannelFormat::Stereo);
    assert_eq!(track.mixer.volume_db, saved.mixer.volume_db);
    assert_eq!(track.mixer.inserts, saved.mixer.inserts);
    assert_eq!(track.instrument, saved.instrument);
    assert!(track.comments.is_empty());
    assert_eq!(session.edit.selected_tracks, [track.id]);
    assert_eq!(app.engine.undo_history().len(), 1);
    assert!(app.engine.undo());
    assert!(app.engine.session().tracks.is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}
