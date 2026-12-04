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

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn shared_project_versions_keep_distinct_notes_and_edit_only_the_selected_version() {
    use soundcraft_engine::file_access::{AutomationRoots, confine};
    use std::path::{Path, PathBuf};

    let folder =
        soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Revision-Notes").unwrap().canonicalize().unwrap();
    let remote = folder.join("Shared");
    let cache = folder.join("Cache");
    std::fs::create_dir(&remote).unwrap();
    std::fs::create_dir(&cache).unwrap();
    let donor_path = remote.join("Dialogue.scraft");
    let signal: Vec<_> = (0..840).map(|frame| (frame % 27 - 13) as f32 / 64.0).collect();
    let mut donor = Engine::default();
    let session = donor.session_mut();
    session.name = "Dialogue".into();
    session.comments = "Project-level delivery instructions".into();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Original edit"));
    let audio = AudioBuffer { sample_rate: 48_000, channels: vec![signal.clone()] };
    let source = add_source(session, "Dialogue audio", audio, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Guide", source, 0, 0, 840);
    place_clip(session, track, clip);
    donor.execute("session.save_as", &json!({"path":donor_path})).unwrap();
    let donor_bytes = std::fs::read(&donor_path).unwrap();

    let scope = AutomationRoots::new(&[&remote, &cache], &[&remote, &cache]).unwrap().unwrap();
    confine(Some(&scope), || {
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
        let open_history = |h: &mut Harness<'_, SoundApp>| {
            invoke_menu(h.state_mut(), "shared_project.revisions", "File > Shared Project Versions...");
            h.run_steps(4);
        };
        let mut ids = Vec::new();
        for (index, (name, note)) in [("Rough cut", "Guide breaths kept"), ("Review cut", "Room tone checked")].into_iter().enumerate() {
            if index > 0 {
                h.state_mut().run("track.rename", json!({"track":track, "name":"Review edit"})).unwrap();
                h.state_mut().run("session.save", json!({})).unwrap();
            }
            open_history(&mut h);
            for (role, label, value) in [(Role::TextInput, "Version Name", name), (Role::MultilineTextInput, "Version Note", note)] {
                h.get_by_role_and_label(role, label).focus();
                h.run_steps(2);
                h.event(Event::Text(value.into()));
                h.run_steps(2);
            }
            h.get_by_label("Save Named Version").click_accesskit();
            h.run_steps(3);
            assert_eq!(h.state().ui.status, format!("Saved version {name}"));
            h.get_by_label(note);
            let listed = h.state_mut().run("shared_project.revisions", json!({})).unwrap();
            let revision = listed["revisions"].as_array().unwrap().iter().find(|row| row["name"] == name).unwrap();
            assert_eq!(revision["note"], note);
            ids.push(revision["id"].as_str().unwrap().to_owned());
            h.get_by_label("Close").click_accesskit();
            h.run_steps(2);
        }

        for (index, (name, note, track_name)) in
            [("Rough cut", "Guide breaths kept", "Original edit"), ("Review cut", "Room tone checked", "Review edit")].into_iter().enumerate()
        {
            open_history(&mut h);
            h.get_by_label(&format!("Restore {name}")).click_accesskit();
            h.run_steps(3);
            let app = h.state_mut();
            assert_eq!(app.ui.status, format!("Restored version {name}"));
            assert_eq!(app.run("shared_project.status", json!({})).unwrap()["revision_id"], ids[index]);
            let history = app.run("shared_project.revisions", json!({})).unwrap();
            let active = history["revisions"].as_array().unwrap().iter().find(|entry| entry["id"] == history["revision_id"]).unwrap();
            assert_eq!(active["note"], note);
            assert_eq!(app.engine.session().track(track).unwrap().name, track_name);
            assert_eq!(app.engine.session().comments, "Project-level delivery instructions");
            assert_eq!(app.engine.session().pool.get(source).unwrap().buffer.channels[0], signal);
            open_history(&mut h);
            h.get_by_label("Active Version");
            h.get_by_label(note);
            h.get_by_label("Close").click_accesskit();
            h.run_steps(2);
        }

        let revision_root =
            std::fs::read_dir(remote.join(".soundcraft-revisions")).unwrap().map(|entry| entry.unwrap().path()).find(|entry| entry.is_dir()).unwrap();
        let files = |id: &str| -> Vec<PathBuf> {
            let version = revision_root.join(id);
            let document = std::fs::read_dir(&version)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .find(|path| path.extension().is_some_and(|extension| extension == "scraft"))
                .unwrap();
            let audio = std::fs::read_dir(version.join("Audio Files"))
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .find(|path| path.extension().is_some_and(|extension| extension == "wav"))
                .unwrap();
            vec![document, audio]
        };
        let snapshots: Vec<_> = ids
            .iter()
            .flat_map(|id| files(id))
            .map(|path| {
                let bytes = std::fs::read(&path).unwrap();
                (path, bytes)
            })
            .collect();
        let before = h.state().engine.session_arc();
        let current = h.state().engine.path.clone();
        open_history(&mut h);
        h.get_by_label("Edit note for Rough cut").click_accesskit();
        h.run_steps(2);
        h.get_by_role_and_label(Role::MultilineTextInput, "Edit Version Note").focus();
        h.run_steps(2);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.run_steps(1);
        h.event(Event::Text("Review the opening breath".into()));
        h.run_steps(2);
        h.get_by_label("Save Version Note").click_accesskit();
        h.run_steps(3);
        assert_eq!(h.state().ui.status, "Version note saved.");
        h.get_by_label("Review the opening breath");
        h.get_by_label("Room tone checked");
        assert!(h.query_by_label("Guide breaths kept").is_none());
        assert!(std::sync::Arc::ptr_eq(&before, &h.state().engine.session_arc()));
        assert_eq!(h.state().engine.path, current);
        let history = h.state_mut().run("shared_project.revisions", json!({})).unwrap();
        assert_eq!(history["revision_id"], ids[1]);
        for (id, note) in ids.iter().zip(["Review the opening breath", "Room tone checked"]) {
            let revisions = history["revisions"].as_array().unwrap();
            assert_eq!(revisions.iter().find(|item| item["id"] == *id).unwrap()["note"], note);
        }
        let update = json!({"revision": ids[0], "note": "Blocked"});
        let readonly = AutomationRoots::new(&[&remote, &cache], &[&cache]).unwrap().unwrap();
        assert!(confine(Some(&readonly), || h.state_mut().run("shared_project.set_revision_note", update)).is_err());
        assert_eq!(h.state_mut().run("shared_project.revisions", json!({})).unwrap(), history);
        for (path, bytes) in snapshots {
            assert_eq!(std::fs::read(path).unwrap(), bytes);
        }
        assert_eq!(std::fs::read(Path::new(&donor_path)).unwrap(), donor_bytes);
    });
    std::fs::remove_dir_all(folder).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn shared_version_import_copies_only_checked_tracks_without_restoring_the_donor() {
    let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Version-Import").unwrap();
    let remote = folder.join("Authorized share");
    let cache = folder.join("Local cache");
    std::fs::create_dir(&remote).unwrap();
    std::fs::create_dir(&cache).unwrap();
    let donor_path = remote.join("Source project.scraft");
    let mut donor = Engine::default();
    let session = donor.session_mut();
    let editor = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Dialogue guide"));
    let unwanted = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Alternate guide"));
    let original: Vec<f32> = (0..1024).map(|frame| (frame % 13 - 6) as f32 / 32.0).collect();
    let source = add_source(session, "Guide voice", AudioBuffer { sample_rate: 48_000, channels: vec![original.clone()] }, None, FileFormat::Wav);
    let alternate =
        add_source(session, "Guide alternate", AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 1024]] }, None, FileFormat::Wav);
    let guide = Clip::audio(session.new_clip_id(), "Saved take", source, 100, 200, 512);
    let guide_id = guide.id;
    place_clip(session, editor, guide);
    let guide = Clip::audio(session.new_clip_id(), "Other take", alternate, 0, 0, 512);
    let alternate_id = guide.id;
    place_clip(session, unwanted, guide);
    donor.execute("clip.group", &json!({"clips":[guide_id,alternate_id]})).unwrap();
    donor.execute("session.save_as", &json!({"path":donor_path})).unwrap();
    let shared_bytes = std::fs::read(&donor_path).unwrap();

    let mut app = SoundApp::new(Engine::default(), None, Services::default());
    app.run("shared_project.open", json!({"source":donor_path,"cache_root":cache})).unwrap();
    let version = app.run("shared_project.save_revision", json!({"name":"Initial delivery"})).unwrap()["revision_id"].clone();
    app.run("track.rename", json!({"track":editor,"name":"Current dialogue"})).unwrap();
    app.run("track.rename", json!({"track":unwanted,"name":"Current guide"})).unwrap();
    let current = app.run("shared_project.save_revision", json!({"name":"Approved delivery"})).unwrap()["revision_id"].clone();
    app.run("shared_project.restore_revision", json!({"revision":current})).unwrap();
    let path = app.engine.path.clone();
    let before = app.engine.session_arc();
    assert!(app.run("shared_project.import_revision_tracks", json!({"revision":version,"tracks":[u64::MAX]})).is_err());
    assert_eq!(app.engine.session().tracks.len(), before.tracks.len());
    assert_eq!(app.engine.path, path);

    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    invoke_menu(h.state_mut(), "shared_project.revisions", "File > Shared Project Versions...");
    h.run_steps(4);
    h.get_by_label("Import Tracks from Initial delivery").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::CheckBox, "Dialogue guide").click();
    h.run_steps(2);
    h.get_by_label("Import Selected Tracks").click();
    h.run_steps(3);

    let app = h.state_mut();
    assert_eq!(app.ui.status, "Imported 1 version track(s)");
    assert_eq!(app.engine.path, path);
    assert_eq!(app.run("shared_project.status", json!({})).unwrap()["revision_id"], current);
    let session = app.engine.session();
    assert_eq!(session.tracks.len(), before.tracks.len() + 1);
    assert!(session.track_by_name("Alternate guide").is_none());
    assert_eq!(session.track(editor).unwrap().name, "Current dialogue");
    assert_eq!(session.track(unwanted).unwrap().name, "Current guide");
    let imported_track = session.track_by_name("Dialogue guide").unwrap();
    let imported_clip = &imported_track.playlist().unwrap().clips[0];
    let imported = imported_clip.source().unwrap();
    assert_ne!(imported_clip.id, guide_id);
    let current_group = session.find_clip(guide_id).unwrap().1.group;
    assert!(current_group.is_some() && imported_clip.group.is_some());
    assert_ne!(imported_clip.group, current_group);
    assert_ne!(imported, source);
    assert_eq!((imported_clip.source_offset(), imported_clip.start, imported_clip.length), (100, 200, 512));
    assert_eq!(session.pool.get(imported).unwrap().buffer.channels[0], original);
    assert!(session.source(imported).unwrap().path.is_empty());
    app.run("edit.undo", json!({})).unwrap();
    assert!(app.engine.session().track_by_name("Dialogue guide").is_none());
    app.run("edit.redo", json!({})).unwrap();
    app.run("session.save", json!({})).unwrap();

    assert_eq!(std::fs::read(&donor_path).unwrap(), shared_bytes);
    std::fs::rename(remote, folder.join("Disconnected")).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path":path})).unwrap();
    assert_eq!(reopened.session().pool.get(imported).unwrap().buffer.channels[0], original);
    std::fs::remove_dir_all(folder).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn renaming_a_closed_version_preserves_its_identity_and_another_open_version() {
    let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Version-Rename").unwrap();
    let share = folder.join("Authorized share");
    let cache = folder.join("Project cache");
    for directory in [&share, &cache] {
        std::fs::create_dir(directory).unwrap();
    }
    let local = share.join("Dialogue.scraft");
    let mut donor = Engine::default();
    let session = donor.session_mut();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("First dialogue edit"));
    let samples: Vec<f32> = (0..1200).map(|frame| (frame % 23 - 11) as f32 / 32.0).collect();
    let source = add_source(session, "Original line", AudioBuffer { sample_rate: 48_000, channels: vec![samples.clone()] }, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Dialogue edit", source, 100, 80, 600);
    place_clip(session, track, clip);
    donor.execute("session.save_as", &json!({"path":local})).unwrap();

    let mut app = SoundApp::new(Engine::default(), None, Services::default());
    app.run("shared_project.open", json!({"cache_root":cache,"source":local})).unwrap();
    let first = app.run("shared_project.save_revision", json!({"name":"Assembly","note":"Initial microphone position"})).unwrap()["revision"].clone();
    app.run("track.rename", json!({"track":track,"name":"Approval edit"})).unwrap();
    let second = app.run("shared_project.save_revision", json!({"name":"Approved"})).unwrap()["revision"].clone();
    app.run("shared_project.restore_revision", json!({"revision":second["id"]})).unwrap();
    let working_path = app.engine.path.clone();
    let project_name = app.engine.session().name.clone();
    let before = app.engine.session_arc();
    let history = std::fs::read_dir(share.join(".soundcraft-revisions")).unwrap().next().unwrap().unwrap().path();
    let original_folder = history.join(first["id"].as_str().unwrap());
    let original_file = original_folder.join("Dialogue.scraft");
    let original_audio = original_folder.join(&app.engine.session().source(source).unwrap().path);
    let document_bytes = std::fs::read(&original_file).unwrap();
    let audio_bytes = std::fs::read(&original_audio).unwrap();
    assert!(app.run("shared_project.rename_revision", json!({"revision":first["id"],"name":"approved"})).is_err());

    invoke_menu(&mut app, "shared_project.revisions", "File > Shared Project Versions...");
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "Rename Assembly").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::TextInput, "Version Name").focus();
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.event(Event::Text("Review Assembly".into()));
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "Save Version Name").click();
    h.run_steps(4);
    assert_eq!(h.state().ui.status, "Renamed version to Review Assembly");

    let app = h.state_mut();
    assert_eq!(app.engine.path, working_path);
    assert_eq!(app.engine.session().name, project_name);
    assert!(std::sync::Arc::ptr_eq(&before, &app.engine.session_arc()));
    let history = app.run("shared_project.revisions", json!({})).unwrap();
    assert_eq!(history["revision_id"], second["id"]);
    let versions = history["revisions"].as_array().unwrap();
    assert!(versions.contains(&second));
    let mut expected = first.clone();
    expected["name"] = json!("Review Assembly");
    assert!(versions.contains(&expected));
    assert_eq!(std::fs::read(&original_file).unwrap(), document_bytes);
    assert_eq!(std::fs::read(&original_audio).unwrap(), audio_bytes);
    h.get_by_role_and_label(Role::Button, "Restore Review Assembly").click();
    h.run_steps(3);
    let app = h.state_mut();
    assert_eq!(app.engine.session().track(track).unwrap().name, "First dialogue edit");
    assert_eq!(app.engine.session().pool.get(source).unwrap().buffer.channels[0], samples);
    assert_eq!(app.run("shared_project.status", json!({})).unwrap()["revision_id"], first["id"]);
    std::fs::remove_dir_all(folder).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn automatic_retention_is_per_version_and_keeps_restorable_milestones_offline() {
    use soundcraft_engine::shared_project::{Checkpoint, list_checkpoints};
    use std::time::{Duration, Instant};

    let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Version-Checkpoints").unwrap();
    let share = folder.join("Authorized share");
    let cache = folder.join("Project cache");
    for directory in [&share, &cache] {
        std::fs::create_dir(directory).unwrap();
    }
    let local = share.join("Checkpoint project.scraft");
    let mut donor = Engine::default();
    let session = donor.session_mut();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Starting edit"));
    let samples: Vec<f32> = (0..1400).map(|frame| (frame % 29 - 14) as f32 / 64.0).collect();
    let source = add_source(session, "Checkpoint tone", AudioBuffer { sample_rate: 48_000, channels: vec![samples.clone()] }, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Main material", source, 120, 190, 960);
    place_clip(session, track, clip);
    donor.execute("session.save_as", &json!({"path":local})).unwrap();
    let original = std::fs::read(&local).unwrap();

    let mut app = SoundApp::new(Engine::default(), None, Services::default());
    app.autosave_dir = Some(folder.join("Autosaves"));
    let opened = app.run("shared_project.open", json!({"cache_root":cache,"source":local})).unwrap();
    let project = opened["entry"]["id"].as_str().unwrap();
    let a = app.run("shared_project.save_revision", json!({"name":"Assembly"})).unwrap()["revision_id"].as_str().unwrap().to_owned();
    app.run("track.rename", json!({"track":track,"name":"Mix edit"})).unwrap();
    let b = app.run("shared_project.save_revision", json!({"name":"Mix"})).unwrap()["revision_id"].as_str().unwrap().to_owned();
    app.run("shared_project.restore_revision", json!({"revision":a})).unwrap();
    app.run("ui.session_checkpoints", json!({"enabled":true,"minutes":1,"keep_backups":3})).unwrap();
    app.advance_test_clock(Duration::ZERO);

    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    let show = |h: &mut Harness<'_, SoundApp>| {
        invoke_menu(h.state_mut(), "shared_project.checkpoints", "File > Shared Project Checkpoints...");
        h.run_steps(4);
    };
    let milestone = |h: &mut Harness<'_, SoundApp>, name: &str| {
        show(h);
        h.get_by_role_and_label(Role::TextInput, "Milestone Name").focus();
        h.run_steps(2);
        h.event(Event::Text(name.into()));
        h.run_steps(2);
        h.get_by_role_and_label(Role::Button, "Save Version Milestone").click();
        h.run_steps(2);
        assert_eq!(h.state().ui.status, format!("Saved milestone {name}"));
        h.get_by_role_and_label(Role::Button, "Close").click();
        h.run_steps(2);
    };
    let automatic = |h: &mut Harness<'_, SoundApp>, version: &str, label: &str, count: usize| {
        h.state_mut().run("track.rename", json!({"track":track,"name":label})).unwrap();
        h.state_mut().advance_test_clock(Duration::from_secs(60));
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut next_interval = Instant::now() + Duration::from_millis(200);
        while Instant::now() < deadline {
            h.run_steps(1);
            if list_checkpoints(&cache, project).unwrap().iter().filter(|item| item.name.is_none() && item.revision_id == version).count() == count {
                return;
            }
            if Instant::now() >= next_interval {
                h.state_mut().advance_test_clock(Duration::from_secs(60));
                next_interval += Duration::from_millis(200);
            }
            std::thread::yield_now();
        }
        panic!("scheduled checkpoint for {label} did not publish");
    };
    milestone(&mut h, "Assembly approved");
    automatic(&mut h, &a, "Assembly one", 1);
    automatic(&mut h, &a, "Assembly two", 2);
    automatic(&mut h, &a, "Assembly three", 3);
    h.state_mut().run("shared_project.restore_revision", json!({"revision":b})).unwrap();
    h.run_steps(4);
    milestone(&mut h, "Mix approved");
    automatic(&mut h, &b, "Mix one", 1);
    automatic(&mut h, &b, "Mix two", 2);
    automatic(&mut h, &b, "Mix three", 3);
    h.state_mut().run("session.save", json!({})).unwrap();

    let before = list_checkpoints(&cache, project).unwrap();
    h.state_mut().run("ui.session_checkpoints", json!({"keep_backups":1})).unwrap();
    show(&mut h);
    h.get_by_role_and_label(Role::Button, "Apply Automatic Retention").click();
    h.run_steps(3);
    assert_eq!(h.state().ui.status, "Expired 2 automatic checkpoint(s)");
    let after = list_checkpoints(&cache, project).unwrap();
    let group = |items: Vec<Checkpoint>, id: &str| items.into_iter().filter(|item| item.revision_id == id).collect::<Vec<_>>();
    assert_eq!(group(before.clone(), &a), group(after.clone(), &a));
    let recent = group(after, &b);
    assert_eq!(recent.len(), 2);
    assert_eq!(recent.iter().filter(|item| item.name.is_none()).count(), 1);
    assert!(recent.iter().any(|item| item.name.as_deref() == Some("Mix approved")));
    let b_auto = recent.iter().find(|item| item.name.is_none()).unwrap();
    let b_stamp = chrono::DateTime::from_timestamp_micros(b_auto.created_at.try_into().unwrap()).unwrap().format("%Y-%m-%d %H:%M:%S%.3f UTC");
    let a_latest = group(before, &a).into_iter().find(|item| item.name.is_none()).unwrap().id;
    h.state_mut().run("shared_project.apply_checkpoint_retention", json!({"revision":a,"keep":1})).unwrap();
    assert_eq!(group(list_checkpoints(&cache, project).unwrap(), &a).len(), 2);

    assert_eq!(std::fs::read(&local).unwrap(), original);
    h.get_by_role_and_label(Role::Button, "Close").click();
    h.run_steps(2);
    std::fs::rename(share, folder.join("Offline share")).unwrap();
    show(&mut h);
    h.get_by_role_and_label(Role::CheckBox, "Show All Versions").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "Restore Milestone Assembly approved").click();
    h.run_steps(3);
    let app = h.state_mut();
    assert_eq!(app.ui.status, "Restored milestone Assembly approved");
    assert_eq!(app.engine.session().track(track).unwrap().name, "Starting edit");
    assert_eq!(app.engine.session().pool.get(source).unwrap().buffer.channels[0], samples);
    assert_eq!(app.run("shared_project.status", json!({})).unwrap()["revision_id"], a);
    app.run("shared_project.restore_checkpoint", json!({"checkpoint":a_latest})).unwrap();
    assert_eq!(app.engine.session().track(track).unwrap().name, "Assembly three");
    show(&mut h);
    h.get_by_role_and_label(Role::CheckBox, "Show All Versions").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, &format!("Restore Automatic Checkpoint {b_stamp}")).click();
    h.run_steps(3);
    assert_eq!(h.state().ui.status, "Restored automatic checkpoint.");
    assert_eq!(h.state().engine.session().track(track).unwrap().name, "Mix three");
    assert_eq!(h.state().engine.session().pool.get(source).unwrap().buffer.channels[0], samples);
    drop(h);
    std::fs::remove_dir_all(folder).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn removing_the_middle_checkpoint_keeps_both_neighbors_restorable_offline() {
    use soundcraft_engine::shared_project::list_checkpoints;

    let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Remove-Checkpoint").unwrap();
    let share = folder.join("Authorized share");
    let cache = folder.join("Project cache");
    std::fs::create_dir(&share).unwrap();
    std::fs::create_dir(&cache).unwrap();
    let remote = share.join("Edit.scraft");
    let mut donor = Engine::default();
    let session = donor.session_mut();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Named version edit"));
    let waveform: Vec<f32> = (0..1624).map(|frame| (frame % 29 - 14) as f32 / 64.0).collect();
    let source =
        add_source(session, "Generated dialog", AudioBuffer { sample_rate: 48_000, channels: vec![waveform.clone()] }, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Selected passage", source, 111, 222, 890);
    place_clip(session, track, clip);
    donor.execute("session.save_as", &json!({"path":remote})).unwrap();
    let remote_bytes = std::fs::read(&remote).unwrap();

    let mut app = SoundApp::new(Engine::default(), None, Services::default());
    let opened = app.run("shared_project.open", json!({"cache_root":cache,"source":remote})).unwrap();
    let id = opened["entry"]["id"].as_str().unwrap();
    let named = app.run("shared_project.save_revision", json!({"name":"Dialog edit"})).unwrap()["revision_id"].clone();
    app.run("shared_project.restore_revision", json!({"revision":named})).unwrap();
    let mut checkpoints = Vec::new();
    for name in ["Early trim", "Middle trim", "Final trim"] {
        app.run("track.rename", json!({"track":track,"name":name})).unwrap();
        checkpoints.push(app.run("shared_project.save_checkpoint", json!({"name":name})).unwrap()["checkpoint"]["id"].clone());
    }
    let [first, middle, last] = <[serde_json::Value; 3]>::try_from(checkpoints).unwrap();
    let invalid = |project: &str, confirm: bool| json!({"cache_root":cache,"id":project,"revision":named,"checkpoint":middle,"confirm":confirm});
    assert!(app.run("shared_project.remove_checkpoint", invalid(id, false)).is_err());

    app.run("track.rename", json!({"track":track,"name":"Current delivery"})).unwrap();
    let current = app.run("shared_project.save_revision", json!({"name":"Current delivery"})).unwrap()["revision_id"].clone();
    app.run("shared_project.restore_revision", json!({"revision":current})).unwrap();
    let old_work = app.engine.path.clone();
    let old_session = app.engine.session_arc();
    assert!(!app.engine.is_dirty());
    let offline = folder.join("Disconnected share");
    std::fs::rename(&share, &offline).unwrap();

    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1440.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    let show_history = |h: &mut Harness<'_, SoundApp>| {
        invoke_menu(h.state_mut(), "shared_project.checkpoints", "File > Shared Project Checkpoints...");
        h.run_steps(4);
        h.get_by_role_and_label(Role::CheckBox, "Show All Versions").click();
        h.run_steps(2);
    };
    show_history(&mut h);
    h.get_by_role_and_label(Role::Button, "Remove Milestone Middle trim").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "Cancel").focus();
    h.run_steps(3);
    h.key_press(egui::Key::Space);
    h.run_steps(3);
    assert_eq!(list_checkpoints(&cache, id).unwrap().len(), 3);
    h.get_by_role_and_label(Role::Button, "Remove Milestone Middle trim").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "Remove Checkpoint").focus();
    h.run_steps(3);
    h.key_press(egui::Key::Space);
    h.run_steps(3);
    assert_eq!(h.state().ui.status, "Checkpoint removed.");
    assert_eq!(h.state().engine.path, old_work);
    assert!(std::sync::Arc::ptr_eq(&old_session, &h.state().engine.session_arc()));
    assert!(!h.state().engine.is_dirty());
    let surviving = list_checkpoints(&cache, id).unwrap();
    assert_eq!(surviving.iter().map(|item| json!(item.id)).collect::<Vec<_>>(), [last, first]);
    assert!(h.state_mut().run("shared_project.restore_checkpoint", json!({"checkpoint":middle})).is_err());
    assert_eq!(h.state_mut().run("shared_project.status", json!({})).unwrap()["revision_id"], current);
    h.get_by_role_and_label(Role::Button, "Restore Milestone Early trim").click();
    h.run_steps(3);
    assert_eq!(h.state().engine.session().track(track).unwrap().name, "Early trim");
    assert_eq!(h.state().engine.session().pool.get(source).unwrap().buffer.channels[0], waveform);
    show_history(&mut h);
    h.get_by_role_and_label(Role::Button, "Restore Milestone Final trim").click();
    h.run_steps(3);
    assert_eq!(h.state().engine.session().track(track).unwrap().name, "Final trim");
    assert_eq!(h.state().engine.session().pool.get(source).unwrap().buffer.channels[0], waveform);
    assert_eq!(h.state_mut().run("shared_project.status", json!({})).unwrap()["revision_id"], named);

    std::fs::rename(offline, &share).unwrap();
    h.state_mut().run("shared_project.restore_revision", json!({"revision":named})).unwrap();
    assert_eq!(h.state().engine.session().track(track).unwrap().name, "Named version edit");
    h.state_mut().run("shared_project.restore_revision", json!({"revision":current})).unwrap();
    assert_eq!(h.state().engine.session().track(track).unwrap().name, "Current delivery");
    assert_eq!(std::fs::read(remote).unwrap(), remote_bytes);
    drop(h);
    std::fs::remove_dir_all(folder).unwrap();
}
