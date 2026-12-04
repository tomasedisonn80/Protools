use craft_audio::AudioBuffer;
use egui::{Event, accesskit::Role, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::{Engine, edit::place_clip, io::add_source};
use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};
use soundcraft_ui_egui::{Services, SoundApp, menus::invoke_menu};

fn save_version(harness: &mut Harness<'_, SoundApp>, name: &str) {
    invoke_menu(harness.state_mut(), "shared_project.revisions", "File > Shared Project Versions...");
    harness.run_steps(4);
    harness.get_by_role_and_label(Role::TextInput, "Version Name").focus();
    harness.run_steps(2);
    harness.event(Event::Text(name.into()));
    harness.run_steps(2);
    harness.get_by_label("Save Named Version").click();
    harness.run_steps(3);
    assert_eq!(harness.state().ui.status, format!("Saved version {name}"));
    harness.get_by_label("Close").click();
    harness.run_steps(3);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn named_shared_versions_preserve_both_snapshots_and_restore_as_a_new_working_copy() {
    let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Shared-Versions").unwrap();
    let remote = folder.join("Authorized share");
    let cache = folder.join("Local cache");
    std::fs::create_dir(&remote).unwrap();
    std::fs::create_dir(&cache).unwrap();
    let donor_path = remote.join("Take edit.scraft");
    let mut donor = Engine::default();
    let session = donor.session_mut();
    session.name = "Shared edit".into();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Before trim"));
    let waveform: Vec<f32> = (0..1536).map(|frame| (frame % 17 - 8) as f32 / 32.0).collect();
    let audio = AudioBuffer { sample_rate: 48_000, channels: vec![waveform.clone()] };
    let source = add_source(session, "Original voice", audio, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Shared voice", source, 100, 300, 480);
    place_clip(session, track, clip);
    donor.execute("session.save_as", &json!({"path":donor_path})).unwrap();
    let original = std::fs::read(&donor_path).unwrap();

    let mut app = SoundApp::new(Engine::default(), None, Services::default());
    app.run("shared_project.open", json!({"source":donor_path,"cache_root":cache})).unwrap();
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    save_version(&mut h, "Before edit");
    let app = h.state_mut();
    let original_work = std::path::PathBuf::from(app.engine.path.as_deref().unwrap());
    app.run("track.rename", json!({"track":track,"name":"After trim"})).unwrap();
    app.run("session.save", json!({})).unwrap();
    save_version(&mut h, "After edit");

    let history = h.state_mut().run("shared_project.revisions", json!({})).unwrap();
    let revisions = history["revisions"].as_array().unwrap();
    assert_eq!(revisions.len(), 2);
    let first = revisions.iter().find(|entry| entry["name"] == "Before edit").unwrap()["id"].clone();
    let last = revisions.iter().find(|entry| entry["name"] == "After edit").unwrap()["id"].clone();
    assert_ne!(first, last);
    invoke_menu(h.state_mut(), "shared_project.revisions", "File > Shared Project Versions...");
    h.run_steps(4);
    h.get_by_label("Restore Before edit").click();
    h.run_steps(3);

    let app = h.state_mut();
    assert_eq!(app.ui.status, "Restored version Before edit");
    let restored = app.run("shared_project.status", json!({})).unwrap();
    assert_eq!(restored["mode"], "revision");
    assert_eq!(restored["revision_id"], first);
    assert_ne!(app.engine.path.as_deref(), original_work.to_str());
    let session = app.engine.session();
    assert_eq!(session.name, "Take edit");
    assert_eq!(session.track(track).unwrap().name, "Before trim");
    assert_eq!(session.pool.get(source).unwrap().buffer.channels[0], waveform);
    assert!(std::fs::read_to_string(original_work).unwrap().contains("After trim"));
    assert_eq!(app.run("shared_project.revisions", json!({})).unwrap()["revisions"], history["revisions"]);
    assert_eq!(std::fs::read(donor_path).unwrap(), original);
    std::fs::remove_dir_all(folder).unwrap();
}
