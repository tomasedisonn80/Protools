use egui::accesskit::Role;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use serde_json::json;
use soundcraft_ui_egui::{Services, SoundApp};
use std::path::Path;

fn workspace_harness(app: SoundApp) -> Harness<'static, SoundApp> {
    Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1400.0, 950.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        app,
    )
}

#[test]
fn workspace_opens_a_generated_aaf_in_session_data_and_cancel_keeps_the_project() {
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};
    use soundcraft_time::SampleRate;

    let library = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-AAF").unwrap();
    let path = library.join("Field Sequence.AAF");
    let mut sequence = Session::new("Field Sequence", SampleRate::HZ_48000);
    let track = sequence.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Field dialogue"));
    let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.125; 240]] };
    let source = soundcraft_engine::io::add_source(&mut sequence, "Field dialogue", audio, None, FileFormat::Wav);
    let clip = Clip::audio(sequence.new_clip_id(), "Line 1", source, 0, 0, 240);
    soundcraft_engine::edit::place_clip(&mut sequence, track, clip);
    let mut exporter = soundcraft_engine::Engine::new(sequence);
    exporter.execute("edit.select", &json!({"tracks": [track], "start": 0, "end": 240})).unwrap();
    exporter.execute("file.export_aaf", &json!({"path": path})).unwrap();

    let folder = library.clone();
    let services = Services { pick_folder: Some(Box::new(move |_| Some(folder.clone()))), ..Services::default() };
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, services);
    app.run("track.new", json!({"name": "Current edit"})).unwrap();
    let original = app.engine.session().to_json().unwrap();
    app.ui.workspace_dir = library.parent().unwrap().to_str().unwrap().into();
    app.run("window.workspace", json!({})).unwrap();
    let mut h = workspace_harness(app);
    h.run_steps(3);
    h.get_by_label("Choose Folder…").click_accesskit();
    h.run_steps(3);

    let row = "📄 Field Sequence.AAF";
    let pos = h.get_by_label(row).rect().center();
    // Advance input time explicitly so both clicks land within the same double-click gesture.
    let start = h.ctx.input(|input| input.time) + 1.0;
    for (frame, pressed) in [true, false, true, false].into_iter().enumerate() {
        h.input_mut().time = Some(start + frame as f64 / 60.0);
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
    }
    h.input_mut().time = None;
    h.run_steps(3);
    let field = h.get_by_role_and_label(Role::TextInput, "AAF file");
    assert_eq!(field.value().as_deref(), path.to_str());
    assert!(field.accesskit_node().is_focused());
    h.get_by_label("Analyze AAF").click();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while h.query_by_label("Field dialogue (Mono)").is_none() {
        h.step();
        assert!(std::time::Instant::now() < until, "generated AAF was not analyzed");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    h.get_by_role_and_label(Role::Button, "Cancel").click();
    h.run_steps(3);
    assert!(h.query_by_role_and_label(Role::TextInput, "AAF file").is_none());
    assert_eq!(h.state().engine.session().to_json().unwrap(), original);

    h.get_by_label(row).focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert_eq!(h.get_by_role_and_label(Role::TextInput, "AAF file").value().as_deref(), path.to_str());
    h.get_by_role_and_label(Role::Button, "Cancel").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert!(h.get_by_label(row).accesskit_node().is_focused());
    assert_eq!(h.state().engine.session().to_json().unwrap(), original);
    std::fs::remove_dir_all(library).unwrap();
}

#[test]
fn workspace_announces_the_full_count_and_pages_to_media_beyond_two_thousand_entries() {
    use egui::accesskit::{Live, Toggled};

    let library = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Large-Workspace").unwrap();
    let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.125; 24]] };
    let bytes = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap();
    // Cross the old 2,000-entry display boundary with a small, valid WAV per row.
    let count = 2_057;
    for index in (0..count).rev() {
        std::fs::write(library.join(format!("Take {index:04}.wav")), &bytes).unwrap();
    }
    std::fs::write(library.join(".hidden.wav"), &bytes).unwrap();
    std::fs::write(library.join("Notes.txt"), "original fixture notes").unwrap();

    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    app.ui.workspace_dir = library.to_str().unwrap().into();
    app.run("window.workspace", json!({})).unwrap();
    let mut h = workspace_harness(app);
    h.run_steps(3);
    let range = |h: &Harness<'_, SoundApp>| {
        let label =
            h.get_all_by_role(Role::Label).find(|node| node.value().is_some_and(|value| value.starts_with("Showing "))).expect("directory count");
        assert_eq!(label.accesskit_node().live(), Live::Polite);
        let range = label.value().unwrap();
        assert!(range.ends_with(&format!(" of {count} items")));
        range
    };

    let first = range(&h);
    h.get_by_label("🔊 Take 0000.wav");
    assert!(h.get_by_role_and_label(Role::Button, "Previous Page").accesskit_node().is_disabled());
    let late = "🔊 Take 2050.wav";
    assert!(h.query_by_label(late).is_none());
    let mut preceding = first;
    while h.query_by_label(late).is_none() {
        preceding = range(&h);
        let next = h.get_by_role_and_label(Role::Button, "Next Page");
        assert!(!next.accesskit_node().is_disabled(), "late file never appeared");
        next.focus();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert_ne!(range(&h), preceding, "keyboard activation advances the directory page");
    }
    h.get_by_label(late).click();
    h.run_steps(2);
    assert_eq!(h.get_by_label(late).accesskit_node().toggled(), Some(Toggled::True));
    assert!(h.get_by_role_and_label(Role::TextInput, "Search filenames").value().is_none_or(|value| value.is_empty()));
    h.get_by_role_and_label(Role::Button, "Previous Page").click();
    h.run_steps(3);
    assert_eq!(range(&h), preceding);
    assert!(h.query_by_label(late).is_none());
    std::fs::remove_dir_all(library).unwrap();
}

fn write_workspace_audio(path: &Path, samples: Vec<f32>) {
    let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![samples] };
    let bytes = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn browse_workspace(path: &Path) -> Harness<'static, SoundApp> {
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    app.ui.workspace_dir = path.to_str().unwrap().into();
    app.run("window.workspace", json!({})).unwrap();
    let mut h = workspace_harness(app);
    h.run_steps(3);
    h
}

#[track_caller]
fn wait_for_workspace(h: &mut Harness<'_, SoundApp>, ready: impl Fn(&Harness<'_, SoundApp>) -> bool) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !ready(h) {
        assert!(std::time::Instant::now() < until, "Workspace inspection did not finish");
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

#[test]
fn workspace_duplicates_two_selected_files_with_unique_names_and_leaves_originals_intact() {
    use soundcraft_engine::file_access::{AutomationRoots, confine};

    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Duplicate").unwrap();
    let chosen = root.join("Chosen");
    let unchosen = root.join("Outside");
    std::fs::create_dir(&chosen).unwrap();
    std::fs::create_dir(&unchosen).unwrap();
    let first = chosen.join("First.wav");
    let second = chosen.join("Second.wav");
    let preexisting = chosen.join("First copy.wav");
    let outside = unchosen.join("Outside.wav");
    for (path, level) in [(&first, 0.125), (&second, 0.25), (&preexisting, 0.5), (&outside, -0.25)] {
        write_workspace_audio(path, vec![level; 96]);
    }
    let originals = [std::fs::read(&first).unwrap(), std::fs::read(&second).unwrap(), std::fs::read(&preexisting).unwrap()];
    let first_copy = chosen.join("First copy 2.wav");
    let second_copy = chosen.join("Second copy.wav");
    let scope = AutomationRoots::new(&[&chosen], &[&chosen]).unwrap().unwrap();
    let error =
        confine(Some(&scope), || soundcraft_engine::Engine::default().execute("workspace.duplicate_files", &json!({"paths": [first, outside]})));
    assert!(error.is_err());
    assert!(!first_copy.exists(), "the authorized part of the refused batch must roll back");
    assert!(!unchosen.join("Outside copy.wav").exists());

    let mut h = browse_workspace(&chosen);
    let project = h.state().engine.session_arc();
    h.get_by_label("🔊 First.wav").click();
    h.run_steps(3);
    h.get_by_label("🔊 Second.wav").click_modifiers(egui::Modifiers::COMMAND);
    h.run_steps(3);
    assert_eq!(h.get_by_label("🔊 First.wav").accesskit_node().toggled(), Some(egui::accesskit::Toggled::True));
    assert_eq!(h.get_by_label("🔊 Second.wav").accesskit_node().toggled(), Some(egui::accesskit::Toggled::True));
    h.get_by_role_and_label(Role::Button, "Duplicate Files").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    wait_for_workspace(&mut h, |h| h.query_by_label("2 duplicated").is_some());
    assert_eq!(std::fs::read(first_copy).unwrap(), originals[0]);
    assert_eq!(std::fs::read(second_copy).unwrap(), originals[1]);
    assert_eq!([std::fs::read(first).unwrap(), std::fs::read(second).unwrap(), std::fs::read(preexisting).unwrap()], originals);

    h.state_mut().run("window.workspace", json!({"value": false})).unwrap();
    h.run_steps(3);
    h.state_mut().run("window.workspace", json!({"value": true})).unwrap();
    h.run_steps(3);
    h.get_by_label("🔊 First copy 2.wav");
    h.get_by_label("🔊 Second copy.wav");
    assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn workspace_creates_and_opens_a_named_folder_and_preserves_a_conflicting_folder() {
    use soundcraft_engine::file_access::{AutomationRoots, confine};

    let disposable = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Mkdir").unwrap();
    let library = disposable.join("Library");
    std::fs::create_dir(&library).unwrap();
    let existing = library.join("Delivery");
    std::fs::create_dir(&existing).unwrap();
    write_workspace_audio(&existing.join("Original.wav"), vec![0.125; 96]);
    let original = std::fs::read(existing.join("Original.wav")).unwrap();
    let created = library.join("New Recordings");

    let readonly = AutomationRoots::new(&[&library], &[]).unwrap().unwrap();
    confine(Some(&readonly), || {
        let mut engine = soundcraft_engine::Engine::default();
        assert!(engine.execute("workspace.create_folder", &json!({"parent": library, "name": "New Recordings"})).is_err());
    });
    assert!(!created.exists());

    let scope = AutomationRoots::new(&[&library], &[&library]).unwrap().unwrap();
    confine(Some(&scope), || {
        let mut engine = soundcraft_engine::Engine::default();
        assert!(engine.execute("workspace.create_folder", &json!({"parent": library, "name": "../Outside"})).is_err());
        let mut h = browse_workspace(&library);
        let project = h.state().engine.session_arc();
        let open = |h: &mut Harness<'_, SoundApp>| {
            h.get_by_role_and_label(Role::Button, "New Folder…").focus();
            h.run_steps(2);
            h.key_press(egui::Key::Enter);
            h.run_steps(3);
            assert!(h.get_by_role_and_label(Role::TextInput, "Folder name").accesskit_node().is_focused());
        };
        open(&mut h);
        h.event(egui::Event::Text("Delivery".into()));
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        let error = h.get_by_label("A file or folder already has that name.");
        assert_eq!(error.accesskit_node().live(), egui::accesskit::Live::Assertive);
        assert_eq!(h.state().ui.workspace_dir, library.to_str().unwrap());
        assert_eq!(std::fs::read(existing.join("Original.wav")).unwrap(), original);
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        assert!(h.query_by_role_and_label(Role::TextInput, "Folder name").is_none());
        assert!(h.get_by_role_and_label(Role::Button, "New Folder…").accesskit_node().is_focused());

        open(&mut h);
        h.event(egui::Event::Text("New Recordingsx".into()));
        h.run_steps(2);
        h.key_press(egui::Key::ArrowLeft);
        h.run_steps(2);
        h.key_press(egui::Key::Delete);
        h.run_steps(2);
        assert_eq!(h.get_by_role_and_label(Role::TextInput, "Folder name").value().as_deref(), Some("New Recordings"));
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert_eq!(h.state().ui.workspace_dir, created.to_str().unwrap());
        let location = h.get_by_label(created.to_str().unwrap());
        assert_eq!(location.accesskit_node().live(), egui::accesskit::Live::Polite);
        h.get_by_label("No supported files or folders.");
        assert!(created.is_dir());
        assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));
    });
    assert!(!disposable.join("Outside").exists());
    std::fs::remove_dir_all(disposable).unwrap();
}

#[test]
fn two_workspace_windows_navigate_independently_and_preserve_the_first_selection() {
    use egui::accesskit::Toggled;
    use soundcraft_engine::file_access::{AutomationRoots, confine};

    let disposable = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Windows").unwrap();
    let left = disposable.join("Edit Library");
    let right = disposable.join("Location Library");
    let nested = right.join("Room Tone");
    std::fs::create_dir(&left).unwrap();
    std::fs::create_dir_all(&nested).unwrap();
    write_workspace_audio(&left.join("Edit.wav"), vec![0.125; 96]);
    write_workspace_audio(&right.join("Location.wav"), vec![0.25; 96]);
    write_workspace_audio(&nested.join("Tone.wav"), vec![0.5; 96]);

    let selected_folder = nested.clone();
    let services = Services { pick_folder: Some(Box::new(move |_| Some(selected_folder.clone()))), ..Services::default() };
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, services);
    app.ui.workspace_dir = left.to_str().unwrap().into();
    app.run("window.workspace", json!({})).unwrap();
    let roots = AutomationRoots::new(&[&left, &right], &[]).unwrap().unwrap();
    confine(Some(&roots), || {
        let mut h = workspace_harness(app);
        h.run_steps(3);
        let project = h.state().engine.session_arc();
        h.get_by_label("🔊 Edit.wav").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "New Workspace Window").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(4);

        let first = h.get_by_role_and_label(Role::Window, "Workspace");
        let extra = h.get_by_role_and_label(Role::Window, "Workspace 2");
        assert_eq!(first.get_by_label("🔊 Edit.wav").accesskit_node().toggled(), Some(Toggled::True));
        assert_eq!(extra.get_by_label("🔊 Edit.wav").accesskit_node().toggled(), Some(Toggled::False));
        assert_eq!(h.query_all_by_label("🔊 Edit.wav").count(), 2);
        assert_eq!(h.query_all_by_label("🔊 Edit.wav").filter(|row| row.accesskit_node().toggled() == Some(Toggled::True)).count(), 1);

        let focused_picker = extra.get_by_role_and_label(Role::Button, "Choose Folder…");
        assert!(focused_picker.accesskit_node().is_focused());
        h.key_press(egui::Key::Enter);
        h.run_steps(4);
        assert_eq!(h.state().ui.workspace_dir, left.to_str().unwrap());
        h.get_by_label(nested.to_str().unwrap());
        assert_eq!(h.get_by_label("🔊 Edit.wav").accesskit_node().toggled(), Some(Toggled::True));
        h.get_by_label("🔊 Tone.wav");

        h.get_by_role_and_label(Role::Window, "Workspace 2").get_by_role_and_label(Role::Button, "Parent folder").click();
        h.run_steps(4);
        h.get_by_label(right.to_str().unwrap());
        h.get_by_label("🔊 Location.wav");
        assert!(h.query_by_label("🔊 Tone.wav").is_none());
        h.get_by_label("📁 Room Tone").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(4);
        h.get_by_label(nested.to_str().unwrap());
        h.get_by_label("🔊 Tone.wav");
        assert_eq!(h.get_by_label("🔊 Edit.wav").accesskit_node().toggled(), Some(Toggled::True));
        assert_eq!(h.state().ui.workspace_dir, left.to_str().unwrap());
        assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));

        h.state_mut().run("window.workspace_close", json!({})).unwrap();
        h.run_steps(4);
        assert!(h.query_by_role_and_label(Role::Window, "Workspace 2").is_none());
        assert!(h.query_by_label("🔊 Edit.wav").is_none());
    });
    std::fs::remove_dir_all(disposable).unwrap();
}

fn drag_workspace_file(h: &mut Harness<'_, SoundApp>, source: &str, target: &str, mods: egui::Modifiers) {
    let start = h.get_by_label(source).rect().center();
    let button = egui::PointerButton::Primary;
    h.event(egui::Event::ModifiersChanged(mods));
    h.event(egui::Event::PointerMoved(start));
    h.step();
    h.event(egui::Event::PointerButton { pos: start, button, pressed: true, modifiers: mods });
    h.step();
    h.event(egui::Event::PointerMoved(start + egui::vec2(14.0, 0.0)));
    h.step();
    let end = h.get_by_label(target).rect().center();
    h.event(egui::Event::PointerMoved(end));
    h.step();
    h.event(egui::Event::PointerButton { pos: end, button, pressed: false, modifiers: mods });
    h.step();
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
}

#[test]
fn workspace_drop_moves_on_one_volume_copies_with_modifier_and_prompts_for_conflicts() {
    use soundcraft_engine::file_access::{AutomationRoots, confine};

    let library = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Transfer").unwrap();
    let library = library.canonicalize().unwrap();
    let target = library.join("Delivery");
    let blocked = library.join("Outside");
    std::fs::create_dir(&target).unwrap();
    std::fs::create_dir(&blocked).unwrap();
    let moving = library.join("Move.wav");
    let copying = library.join("Copy.wav");
    let colliding = library.join("Conflict.wav");
    let conflicting_target = target.join("Conflict.wav");
    for (path, level) in [(&moving, 0.125), (&copying, 0.25), (&colliding, 0.375), (&conflicting_target, -0.5)] {
        write_workspace_audio(path, vec![level; 96]);
    }
    let [moved, copied, incoming, existing] = [&moving, &copying, &colliding, &conflicting_target].map(|path| std::fs::read(path).unwrap());

    let scope = AutomationRoots::new(&[&library], &[&target]).unwrap().unwrap();
    confine(Some(&scope), || {
        let mut engine = soundcraft_engine::Engine::default();
        assert!(engine.execute("workspace.transfer_file", &json!({"path": moving, "folder": blocked, "copy": true})).is_err());
        assert!(engine.execute("workspace.transfer_file", &json!({"path": moving, "folder": target})).is_err());
    });
    assert!(!blocked.join("Move.wav").exists());
    assert!(moving.exists());

    let scope = AutomationRoots::new(&[&library], &[&library]).unwrap().unwrap();
    confine(Some(&scope), || {
        let mut h = browse_workspace(&library);
        let project = h.state().engine.session_arc();
        let move_status = format!("Moved to {}", target.join("Move.wav").display());
        drag_workspace_file(&mut h, "🔊 Move.wav", "📁 Delivery", egui::Modifiers::NONE);
        wait_for_workspace(&mut h, |h| h.query_by_label(&move_status).is_some());
        assert!(!moving.exists());
        assert_eq!(std::fs::read(target.join("Move.wav")).unwrap(), moved);
        assert!(h.query_by_label("🔊 Move.wav").is_none());

        let copy_modifier = if h.ctx.os() == egui::os::OperatingSystem::Mac { egui::Modifiers::ALT } else { egui::Modifiers::CTRL };
        let copy_status = format!("Copied to {}", target.join("Copy.wav").display());
        drag_workspace_file(&mut h, "🔊 Copy.wav", "📁 Delivery", copy_modifier);
        wait_for_workspace(&mut h, |h| h.query_by_label(&copy_status).is_some());
        assert_eq!(std::fs::read(&copying).unwrap(), copied);
        assert_eq!(std::fs::read(target.join("Copy.wav")).unwrap(), copied);

        let conflict = format!("A file already exists at {}.", conflicting_target.display());
        drag_workspace_file(&mut h, "🔊 Conflict.wav", "📁 Delivery", egui::Modifiers::NONE);
        wait_for_workspace(&mut h, |h| h.query_by_label(&conflict).is_some());
        assert_eq!(std::fs::read(&colliding).unwrap(), incoming);
        assert_eq!(std::fs::read(&conflicting_target).unwrap(), existing);
        h.get_by_role_and_label(Role::Button, "Cancel").click();
        h.run_steps(3);
        assert!(h.query_by_label(&conflict).is_none());
        assert!(!target.join("Conflict copy.wav").exists());

        drag_workspace_file(&mut h, "🔊 Conflict.wav", "📁 Delivery", egui::Modifiers::NONE);
        wait_for_workspace(&mut h, |h| h.query_by_label(&conflict).is_some());
        h.get_by_role_and_label(Role::Button, "Keep Both").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        let preserved = target.join("Conflict copy.wav");
        let keep_status = format!("Moved to {}", preserved.display());
        wait_for_workspace(&mut h, |h| h.query_by_label(&keep_status).is_some());
        assert!(!colliding.exists());
        assert_eq!(std::fs::read(&conflicting_target).unwrap(), existing);
        assert_eq!(std::fs::read(preserved).unwrap(), incoming);
        assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));
    });
    std::fs::remove_dir_all(library).unwrap();
}

#[cfg(unix)]
#[test]
fn workspace_drop_through_folder_picker_copies_to_another_volume_without_source_write_access() {
    use soundcraft_engine::file_access::{AutomationRoots, confine};
    use std::os::unix::fs::MetadataExt;

    let Some(mount) = std::env::var_os("SOUNDCRAFT_WORKSPACE_CROSS_VOLUME_TEST_DIR") else {
        eprintln!("Set SOUNDCRAFT_WORKSPACE_CROSS_VOLUME_TEST_DIR to a writable directory on a different filesystem to exercise this drop.");
        return;
    };
    let home = std::env::temp_dir();
    let mount = std::path::PathBuf::from(mount).canonicalize().unwrap();
    assert_ne!(std::fs::metadata(&home).unwrap().dev(), std::fs::metadata(&mount).unwrap().dev());
    let source = soundcraft_engine::autosave::create_unique_folder(&home, "SoundCraft-Workspace-Transfer-Source").unwrap();
    let target = soundcraft_engine::autosave::create_unique_folder(&mount, "SoundCraft-Workspace-Transfer-Target").unwrap();
    let path = source.join("Cross Volume.wav");
    write_workspace_audio(&path, vec![0.125; 96]);
    let original = std::fs::read(&path).unwrap();
    let pick = target.clone();
    let services = Services { pick_folder: Some(Box::new(move |_| Some(pick.clone()))), ..Services::default() };
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, services);
    app.ui.workspace_dir = source.to_str().unwrap().into();
    app.run("window.workspace", json!({})).unwrap();
    let scope = AutomationRoots::new(&[&source, &target], &[&target]).unwrap().unwrap();
    confine(Some(&scope), || {
        let mut h = workspace_harness(app);
        h.run_steps(3);
        let saved = target.join("Cross Volume.wav");
        let status = format!("Copied to {}", saved.display());
        drag_workspace_file(&mut h, "🔊 Cross Volume.wav", "Transfer to Folder…", egui::Modifiers::NONE);
        wait_for_workspace(&mut h, |h| h.query_by_label(&status).is_some());
        assert_eq!(std::fs::read(saved).unwrap(), original);
        assert_eq!(std::fs::read(&path).unwrap(), original);
    });
    std::fs::remove_dir_all(source).unwrap();
    std::fs::remove_dir_all(target).unwrap();
}

#[test]
fn workspace_restores_a_saved_offline_catalog_clip_in_place_and_plays_it_when_the_library_returns() {
    use soundcraft_engine::{
        file_access::{AutomationRoots, confine},
        io::CatalogPlaceholder,
    };
    use soundcraft_playback::Player;

    let fixture = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Catalog-Placeholder").unwrap();
    let library_volume = std::env::var_os("SOUNDCRAFT_WORKSPACE_CROSS_VOLUME_TEST_DIR")
        .map(|root| soundcraft_engine::autosave::create_unique_folder(Path::new(&root), "SoundCraft-Workspace-Offline-Volume").unwrap());
    #[cfg(unix)]
    if let Some(volume) = &library_volume {
        use std::os::unix::fs::MetadataExt;
        assert_ne!(std::fs::metadata(volume).unwrap().dev(), std::fs::metadata(&fixture).unwrap().dev());
    }
    let volume = library_volume.as_deref().unwrap_or(&fixture);
    let library = volume.join("Mounted Library");
    let detached = volume.join("Disconnected Library");
    let documents = fixture.join("Catalogs");
    let project = fixture.join("Project");
    for path in [&library, &documents, &project] {
        std::fs::create_dir(path).unwrap();
    }
    let catalog = documents.join("Field Collection.json");
    let media = library.join("Room.wav");
    let session = project.join("Offline edit.scraft");
    let make_audio = |level| {
        let audio = craft_audio::AudioBuffer { sample_rate: 24_000, channels: vec![vec![level; 4_800]] };
        craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap()
    };
    let original = make_audio(0.375);
    let wrong = make_audio(-0.375);
    assert_eq!(original.len(), wrong.len());
    std::fs::write(&media, &original).unwrap();
    let scope = AutomationRoots::new(&[&library, &documents, &project], &[&documents, &project]).unwrap().unwrap();
    confine(Some(&scope), || {
        let mut engine = soundcraft_engine::Engine::default();
        engine.execute("workspace.catalog_create", &json!({"path": catalog, "name": "Field Collection"})).unwrap();
        engine.execute("workspace.catalog_edit", &json!({"path": catalog, "edit": {"operation": "add", "files": [media]}})).unwrap();
    });

    std::fs::rename(&library, &detached).unwrap();
    std::fs::create_dir(&library).unwrap();
    let at = 17_321;
    let (source, clip) = confine(Some(&scope), || {
        let picked = catalog.clone();
        let services = Services { pick_open: Some(Box::new(move |_, _| Some(picked.clone()))), ..Services::default() };
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, services);
        app.ui.workspace_dir = project.to_str().unwrap().into();
        app.run("edit.select", json!({"start": at, "end": at})).unwrap();
        app.run("window.workspace", json!({})).unwrap();
        let mut h = workspace_harness(app);
        h.run_steps(3);
        h.get_by_label("Catalog").click();
        h.run_steps(3);
        h.get_by_label("Open Catalog…").click();
        h.run_steps(3);
        h.get_by_label("Room.wav · Offline").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "Place Offline Audio at Edit Cursor").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        let edit = h.state().engine.session();
        let source = edit.sources.first().unwrap().id;
        let clip = edit.all_clips().next().unwrap().clone();
        assert_eq!(clip.start, at);
        assert_eq!(clip.length, 9_600);
        assert!(!edit.pool.contains(source));
        h.state_mut().run("session.save", json!({"path": session})).unwrap();
        (source, clip)
    });

    confine(Some(&scope), || {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        app.run("session.open", json!({"path": session})).unwrap();
        assert!(!app.engine.session().pool.contains(source));
        let refresh = app.run("workspace.refresh_catalog_audio", json!({})).unwrap();
        assert!(refresh["resolved"].is_null());
        assert!(app.engine.session().all_clips().eq(std::iter::once(&clip)));
        let (player, mut render) = Player::callback_fixture(app.engine.session_arc());
        let mut h = workspace_harness(app);
        h.run_steps(3);
        h.state_mut().player = Some(player);
        std::fs::write(&media, wrong).unwrap();
        let request = CatalogPlaceholder::pending(h.state().engine.session()).pop().unwrap();
        assert!(request.decode().is_err());
        h.run_steps(3);
        assert!(!h.state().engine.session().pool.contains(source));

        std::fs::remove_file(&media).unwrap();
        std::fs::remove_dir(&library).unwrap();
        std::fs::rename(&detached, &library).unwrap();
        wait_for_workspace(&mut h, |h| h.state().engine.session().pool.contains(source));
        let edit = h.state().engine.session();
        assert!(edit.all_clips().eq(std::iter::once(&clip)));
        assert_eq!(edit.sources.len(), 1);
        assert_eq!(edit.pool.get(source).unwrap().frames(), 9_600);
        assert!(!h.state().engine.is_dirty());
        h.state_mut().run("transport.play", json!({"from": at})).unwrap();
        h.run_steps(3);
        let mut pcm = [0.0; 512];
        render(&mut pcm);
        assert!(pcm[256] > 0.15, "the restored clip should be audible at its original timeline position");
        assert_eq!(std::fs::read(&media).unwrap(), original);
    });
    if let Some(volume) = library_volume {
        std::fs::remove_dir_all(volume).unwrap();
    }
    std::fs::remove_dir_all(fixture).unwrap();
}

#[test]
fn workspace_sorts_folder_audio_by_duration_then_rate_without_replacing_the_selected_file() {
    use egui::accesskit::Toggled;
    use soundcraft_engine::file_access::{AutomationRoots, confine};

    let library = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Metadata-Order").unwrap();
    for (file, hz, length) in
        [("A Fast.wav", 48_000, 6_000), ("B Brief.wav", 48_000, 3_000), ("C Long.wav", 96_000, 24_000), ("Z Slow.wav", 24_000, 3_000)]
    {
        let audio = craft_audio::AudioBuffer { sample_rate: hz, channels: vec![vec![0.25; length]] };
        let bytes = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap();
        std::fs::write(library.join(file), bytes).unwrap();
    }
    std::fs::write(library.join("Unreadable.wav"), b"truncated WAV").unwrap();
    let scope = AutomationRoots::new(&[&library], &[]).unwrap().unwrap();
    confine(Some(&scope), || {
        let mut h = browse_workspace(&library);
        let project = h.state().engine.session_arc();
        let chosen = "🔊 A Fast.wav";
        h.get_by_label(chosen).click();
        h.run_steps(3);
        h.get_by_label("Sort Files").click();
        h.run_steps(3);
        h.get_by_label("Name, Primary Sort").click();
        h.run_steps(3);
        h.get_by_label("Duration").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::CheckBox, "Primary Descending").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Space);
        h.run_steps(3);
        h.get_by_label("None, Secondary Sort").click();
        h.run_steps(3);
        h.get_by_label("Sample Rate").click();
        let ascending = ["🔊 C Long.wav", "🔊 Z Slow.wav", chosen, "🔊 B Brief.wav", "🔊 Unreadable.wav"];
        let is_ordered = |h: &Harness<'_, SoundApp>, labels: &[&str]| {
            let rows: Option<Vec<_>> = labels.iter().map(|label| h.query_by_label(label).map(|row| row.rect().top())).collect();
            rows.is_some_and(|rows| rows.windows(2).all(|pair| pair[0] < pair[1]))
        };
        wait_for_workspace(&mut h, |h| is_ordered(h, &ascending));
        assert_eq!(h.get_by_label(chosen).accesskit_node().toggled(), Some(Toggled::True));
        assert_eq!(h.get_by_label("🔊 Z Slow.wav").accesskit_node().toggled(), Some(Toggled::False));
        h.get_by_label("24000 Hz");

        h.get_by_role_and_label(Role::CheckBox, "Secondary Descending").click();
        let descending = ["🔊 C Long.wav", chosen, "🔊 Z Slow.wav", "🔊 B Brief.wav", "🔊 Unreadable.wav"];
        wait_for_workspace(&mut h, |h| is_ordered(h, &descending));
        assert_eq!(h.get_by_label(chosen).accesskit_node().toggled(), Some(Toggled::True));
        assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));
    });
    std::fs::remove_dir_all(library).unwrap();
}

#[test]
fn workspace_refreshes_the_embedded_comment_in_two_catalogs_and_keeps_each_annotation() {
    use soundcraft_engine::file_access::{AutomationRoots, confine};

    let fixture = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Catalog-Comments").unwrap();
    let library = fixture.join("Library");
    let catalogs = fixture.join("Catalogs");
    std::fs::create_dir(&library).unwrap();
    std::fs::create_dir(&catalogs).unwrap();
    let media = library.join("Rain.wav");
    let first = catalogs.join("Location.json");
    let second = catalogs.join("Edit.json");
    let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 256]] };
    let make_file = |description| {
        let metadata = craft_audio::BwfInfo::default().with_originator("Field team").with_description(description);
        craft_audio::encode(&audio, &craft_audio::EncodeOptions::default().with_bwf(metadata)).unwrap()
    };
    let before = make_file("Light rain by the window");
    std::fs::write(&media, &before).unwrap();
    let scope = AutomationRoots::new(&[&library, &catalogs], &[&catalogs]).unwrap().unwrap();
    let mut engine = soundcraft_engine::Engine::default();
    let open = |catalog: &Path, name, comment: &str| {
        let mut engine = soundcraft_engine::Engine::default();
        engine.execute("workspace.catalog_create", &json!({"path": catalog, "name": name})).unwrap();
        engine.execute("workspace.catalog_edit", &json!({"path": catalog, "edit": {"operation": "add", "files": [media]}})).unwrap();
        let picked = catalog.to_owned();
        let services = Services { pick_open: Some(Box::new(move |_, _| Some(picked.clone()))), ..Services::default() };
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, services);
        app.ui.workspace_dir = library.to_str().unwrap().into();
        app.run("window.workspace", json!({})).unwrap();
        let mut h = workspace_harness(app);
        h.run_steps(3);
        h.get_by_label("Catalog").click();
        h.run_steps(2);
        h.get_by_label("Open Catalog…").click();
        h.run_steps(3);
        h.get_by_label("Rain.wav").click();
        wait_for_workspace(&mut h, |h| h.query_by_label("Embedded file comment: Light rain by the window").is_some());
        h.get_by_role_and_label(Role::TextInput, "Catalog Comment").focus();
        h.run_steps(2);
        h.event(egui::Event::Text(comment.into()));
        h.run_steps(2);
        h.get_by_role_and_label(Role::Button, "Save Comment").click();
        h.run_steps(3);
        h.get_by_label("Catalog comment saved.");
        h
    };
    let (mut location, mut edit) =
        confine(Some(&scope), || (open(&first, "Location", "South window"), open(&second, "Edit", "Keep for the closing sequence")));
    assert_eq!(std::fs::read(&media).unwrap(), before);

    let after = make_file("Rain with a distant rumble");
    std::fs::write(&media, &after).unwrap();
    confine(Some(&scope), || {
        for (h, path, annotation) in [(&mut location, &first, "South window"), (&mut edit, &second, "Keep for the closing sequence")] {
            h.get_by_label("Embedded file comment: Light rain by the window");
            h.get_by_role_and_label(Role::Button, "Refresh File Comment").focus();
            h.run_steps(2);
            h.key_press(egui::Key::Enter);
            wait_for_workspace(h, |h| h.query_by_label("Embedded file comment: Rain with a distant rumble").is_some());
            let catalog = engine.execute("workspace.catalog_open", &json!({"path": path})).unwrap();
            assert_eq!(catalog["assets"][0]["comment"], annotation);
            assert_eq!(catalog["assets"][0]["path"], json!(media));
        }
    });
    assert_eq!(std::fs::read(&media).unwrap(), after);
    std::fs::remove_dir_all(fixture).unwrap();
}

#[test]
fn workspace_relinks_a_moved_catalog_asset_in_place_and_previews_its_new_path() {
    use soundcraft_engine::file_access::{AutomationRoots, confine};
    use soundcraft_playback::Player;

    let fixture = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Catalog-Relink").unwrap();
    let original_dir = fixture.join("Original");
    let relocated_dir = fixture.join("Relocated");
    let documents = fixture.join("Catalogs");
    for folder in [&original_dir, &relocated_dir, &documents] {
        std::fs::create_dir(folder).unwrap();
    }
    let original = original_dir.join("Dialogue.wav");
    let moved = relocated_dir.join("Moved Dialogue.wav");
    let wrong = relocated_dir.join("Different Dialogue.wav");
    let path = documents.join("Field Recordings.json");
    write_workspace_audio(&original, vec![0.375; 4_096]);
    write_workspace_audio(&wrong, vec![-0.5; 4_096]);
    let expected = std::fs::read(&original).unwrap();
    assert_eq!(expected.len(), std::fs::read(&wrong).unwrap().len());

    let scope = AutomationRoots::new(&[&original_dir, &relocated_dir, &documents], &[&documents]).unwrap().unwrap();
    confine(Some(&scope), || {
        let mut engine = soundcraft_engine::Engine::default();
        engine.execute("workspace.catalog_create", &json!({"path": path, "name": "Field Recordings"})).unwrap();
        let folders =
            engine.execute("workspace.catalog_edit", &json!({"path": path, "edit": {"operation": "add_folder", "name": "Dialogue"}})).unwrap();
        let folder = folders["folders"][0]["id"].as_u64().unwrap();
        let added = engine
            .execute("workspace.catalog_edit", &json!({"path": path, "edit": {"operation": "add", "files": [original], "folder": folder}}))
            .unwrap();
        let asset = added["assets"][0]["id"].as_u64().unwrap();
        let open = path.clone();
        let candidates = std::cell::RefCell::new(std::collections::VecDeque::from([moved.clone(), wrong.clone(), moved.clone()]));
        let services = Services {
            pick_open: Some(Box::new(move |purpose, _| match purpose {
                "workspace.catalog_open" => Some(open.clone()),
                "workspace.catalog_relink" => candidates.borrow_mut().pop_front(),
                _ => None,
            })),
            ..Services::default()
        };
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, services);
        app.ui.workspace_dir = original_dir.to_str().unwrap().into();
        app.run("window.workspace", json!({})).unwrap();
        let project = app.engine.session_arc();
        let (player, mut render) = Player::callback_fixture(project.clone());
        let mut h = workspace_harness(app);
        h.run_steps(2);
        h.state_mut().player = Some(player);
        h.get_by_label("Catalog").click();
        h.run_steps(2);
        h.get_by_label("Open Catalog…").click();
        h.run_steps(3);
        h.get_by_label("📁 Dialogue").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        h.get_by_label("Dialogue.wav").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::TextInput, "Catalog Comment").focus();
        h.run_steps(2);
        h.event(egui::Event::Text("Keep the quiet entrance.".into()));
        h.run_steps(2);
        h.get_by_label("Save Comment").click();
        h.run_steps(3);
        h.get_by_label("Catalog comment saved.");
        let before = std::fs::read(&path).unwrap();

        std::fs::rename(&original, &moved).unwrap();
        h.run_steps(4);
        h.get_by_label("Dialogue.wav · Offline").click();
        h.run_steps(3);
        let choose = |h: &mut Harness<'_, SoundApp>| {
            h.get_by_label("Relink Catalog Entry…").click();
            h.run_steps(3);
        };
        choose(&mut h);
        h.get_by_label("Cancel Relink").click();
        h.run_steps(3);
        assert_eq!(std::fs::read(&path).unwrap(), before);

        choose(&mut h);
        h.get_by_label("Confirm Relink").click();
        h.run_steps(3);
        wait_for_workspace(&mut h, |h| h.query_by_label_contains("does not match the catalog's saved audio identity").is_some());
        assert_eq!(std::fs::read(&path).unwrap(), before);

        choose(&mut h);
        h.get_by_label("Confirm Relink").click();
        h.run_steps(3);
        wait_for_workspace(&mut h, |h| h.query_by_label("Catalog entry relinked.").is_some());
        let reopened = engine.execute("workspace.catalog_open", &json!({"path": path})).unwrap();
        assert_eq!(reopened["assets"][0]["id"], asset);
        assert_eq!(reopened["assets"][0]["folder"], folder);
        assert_eq!(reopened["assets"][0]["path"], json!(moved));
        assert_eq!(reopened["assets"][0]["comment"], "Keep the quiet entrance.");
        assert_eq!(std::fs::read(&moved).unwrap(), expected);

        h.get_by_label("Moved Dialogue.wav").click();
        h.run_steps(3);
        h.get_by_label("Play Preview").click();
        wait_for_workspace(&mut h, |h| h.query_by_label("Previewing Moved Dialogue.wav").is_some());
        let mut samples = [0.0; 512];
        render(&mut samples);
        assert!(samples[256] > 0.2);
        assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));
    });
    std::fs::remove_dir_all(fixture).unwrap();
}

#[test]
fn workspace_reopens_nested_catalog_folders_and_moves_references_without_moving_media() {
    use soundcraft_engine::file_access::{AutomationRoots, confine};

    let fixture = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Catalog-Folders").unwrap();
    let sources = fixture.join("Original Media");
    let documents = fixture.join("Catalogs");
    std::fs::create_dir(&sources).unwrap();
    std::fs::create_dir(&documents).unwrap();
    let media = sources.join("Take.wav");
    let path = documents.join("Session Library.json");
    write_workspace_audio(&media, vec![0.125; 96]);
    let bytes = std::fs::read(&media).unwrap();

    let scope = AutomationRoots::new(&[&sources, &documents], &[&documents]).unwrap().unwrap();
    let open = |path: &Path| {
        let picked = path.to_owned();
        let services = Services { pick_open: Some(Box::new(move |_, _| Some(picked.clone()))), ..Services::default() };
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, services);
        app.ui.workspace_dir = sources.to_str().unwrap().into();
        app.run("window.workspace", json!({})).unwrap();
        let mut h = workspace_harness(app);
        h.run_steps(3);
        h.get_by_label("Catalog").click();
        h.run_steps(3);
        h.get_by_label("Open Catalog…").click();
        h.run_steps(4);
        h
    };
    let open_folder = |h: &mut Harness<'_, SoundApp>, name| {
        h.get_by_label(name).focus();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
    };
    confine(Some(&scope), || {
        let mut engine = soundcraft_engine::Engine::default();
        engine.execute("workspace.catalog_create", &json!({"path": path, "name": "Session Library"})).unwrap();
        let original = engine.execute("workspace.catalog_edit", &json!({"path": path, "edit": {"operation": "add", "files": [media]}})).unwrap();
        assert!(original.get("folders").is_none());
        let asset_id = original["assets"][0]["id"].as_u64().unwrap();

        let mut h = open(&path);
        let project = h.state().engine.session_arc();
        for name in ["Raw Takes", "Reviewed"] {
            h.get_by_role_and_label(Role::Button, "New Catalog Folder…").focus();
            h.run_steps(2);
            h.key_press(egui::Key::Enter);
            h.run_steps(3);
            assert!(h.get_by_role_and_label(Role::TextInput, "Catalog folder name").accesskit_node().is_focused());
            h.event(egui::Event::Text(name.into()));
            h.run_steps(2);
            h.key_press(egui::Key::Enter);
            h.run_steps(4);
            h.get_by_label(&format!("📁 {name}"));
        }
        let move_item = |h: &mut Harness<'_, SoundApp>, label, destination| {
            h.get_by_label(label).click();
            h.run_steps(2);
            h.get_by_label("Move Catalog Item").click();
            h.run_steps(3);
            h.get_by_role_and_label(Role::Button, destination).click();
            h.run_steps(4);
        };
        move_item(&mut h, "Take.wav", "Raw Takes");
        assert!(h.query_by_label("Take.wav").is_none());
        open_folder(&mut h, "📁 Raw Takes");
        move_item(&mut h, "Take.wav", "Reviewed");
        assert!(h.query_by_label("Take.wav").is_none());
        h.get_by_role_and_label(Role::Button, "Parent Catalog Folder").click();
        h.run_steps(3);
        move_item(&mut h, "📁 Reviewed", "Raw Takes");
        assert!(h.query_by_label("📁 Reviewed").is_none());
        assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));

        let exported = engine.execute("workspace.catalog_open", &json!({"path": path})).unwrap();
        let folders = exported["folders"].as_array().unwrap();
        let raw = folders.iter().find(|folder| folder["name"] == "Raw Takes").unwrap()["id"].as_u64().unwrap();
        let reviewed = folders.iter().find(|folder| folder["name"] == "Reviewed").unwrap();
        assert_eq!(reviewed["parent"], json!(raw));
        assert_eq!(exported["assets"][0]["id"], asset_id);
        assert_eq!(exported["assets"][0]["path"], json!(media));
        assert_eq!(exported["assets"][0]["folder"], reviewed["id"]);
        let snapshot = std::fs::read(&path).unwrap();
        assert!(
            engine
                .execute(
                    "workspace.catalog_edit",
                    &json!({"path": path, "edit": {"operation": "move_folder", "folder": raw, "parent": reviewed["id"]}})
                )
                .is_err()
        );
        assert_eq!(std::fs::read(&path).unwrap(), snapshot);

        let mut restarted = open(&path);
        open_folder(&mut restarted, "📁 Raw Takes");
        open_folder(&mut restarted, "📁 Reviewed");
        restarted.get_by_label("Take.wav");
    });
    assert_eq!(std::fs::read(media).unwrap(), bytes);
    assert_eq!(std::fs::read_dir(sources).unwrap().count(), 1);
    assert_eq!(std::fs::read_dir(documents).unwrap().count(), 1);
    std::fs::remove_dir_all(fixture).unwrap();
}

#[test]
fn workspace_catalog_round_trips_references_from_two_roots_and_removes_only_the_entry() {
    use soundcraft_engine::file_access::{AutomationRoots, confine};

    let fixture = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Catalog").unwrap();
    let left = fixture.join("Studio");
    let right = fixture.join("Field");
    let documents = fixture.join("Catalogs");
    let outside = fixture.join("Outside");
    for directory in [&left, &right, &documents, &outside] {
        std::fs::create_dir(directory).unwrap();
    }
    let studio = left.join("Studio.wav");
    let field = right.join("Field.wav");
    let denied = outside.join("Outside.wav");
    write_workspace_audio(&studio, vec![0.125; 96]);
    write_workspace_audio(&field, vec![0.25; 96]);
    write_workspace_audio(&denied, vec![0.5; 96]);
    let originals = [&studio, &field, &denied].map(|path| std::fs::read(path).unwrap());
    let path = documents.join("Production Library.json");

    let scope = AutomationRoots::new(&[&left, &right, &documents], &[&documents]).unwrap().unwrap();
    let catalog_menu = |h: &mut Harness<'_, SoundApp>, item: &str| {
        h.get_by_label("Catalog").click();
        h.run_steps(3);
        h.get_by_label(item).click();
        h.run_steps(3);
    };
    let destination = path.clone();
    let second = right.clone();
    let services = Services {
        pick_save: Some(Box::new(move |purpose, _| {
            assert_eq!(purpose, "workspace.catalog_create");
            Some(destination.clone())
        })),
        pick_folder: Some(Box::new(move |_| Some(second.clone()))),
        ..Services::default()
    };
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, services);
    app.ui.workspace_dir = left.to_str().unwrap().into();
    app.run("window.workspace", json!({})).unwrap();
    confine(Some(&scope), || {
        let mut h = workspace_harness(app);
        h.run_steps(3);
        catalog_menu(&mut h, "New Catalog…");
        h.get_by_label("Catalog created.");
        let before = std::fs::read(&path).unwrap();
        assert!(
            h.state_mut()
                .engine
                .execute("workspace.catalog_edit", &json!({"path": path, "edit": {"operation": "add", "files": [studio, denied]}}))
                .is_err()
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);

        h.get_by_label("🔊 Studio.wav").click();
        h.run_steps(3);
        catalog_menu(&mut h, "Add Selected Files to Catalog");
        wait_for_workspace(&mut h, |h| h.query_by_label("Selected files added to catalog.").is_some());
        h.get_by_label("Choose Folder…").click();
        h.run_steps(3);
        h.get_by_label("🔊 Field.wav").click();
        h.run_steps(3);
        catalog_menu(&mut h, "Add Selected Files to Catalog");
        wait_for_workspace(&mut h, |h| h.query_by_label("Selected files added to catalog.").is_some());

        let catalog: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(catalog["name"], "Production Library");
        assert_eq!(catalog["assets"].as_array().unwrap().len(), 2);
        let read = h.state_mut().engine.execute("workspace.catalog_open", &json!({"path": path})).unwrap();
        assert_eq!(read, catalog);
    });

    let picked = path.clone();
    let services = Services {
        pick_open: Some(Box::new(move |purpose, extensions| {
            assert_eq!(purpose, "workspace.catalog_open");
            assert_eq!(extensions, ["json"]);
            Some(picked.clone())
        })),
        ..Services::default()
    };
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, services);
    app.ui.workspace_dir = left.to_str().unwrap().into();
    app.run("window.workspace", json!({})).unwrap();
    confine(Some(&scope), || {
        let mut h = workspace_harness(app);
        h.run_steps(3);
        let project = h.state().engine.session_arc();
        catalog_menu(&mut h, "Open Catalog…");
        h.get_by_label("Production Library");
        h.get_by_label("Studio.wav");
        h.get_by_label("Field.wav").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "Remove Catalog Entry").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(4);
        h.get_by_label("Studio.wav");
        assert!(h.query_by_label("Field.wav").is_none());
        let catalog = h.state_mut().engine.execute("workspace.catalog_open", &json!({"path": path})).unwrap();
        assert_eq!(catalog["assets"].as_array().unwrap().len(), 1);
        assert_eq!(catalog["assets"][0]["path"], json!(studio));
        assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));
    });
    for (path, bytes) in [&studio, &field, &denied].into_iter().zip(originals) {
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
    std::fs::remove_dir_all(fixture).unwrap();
}

#[test]
fn workspace_ratings_persist_on_external_files_and_distinguish_them_before_import() {
    use soundcraft_engine::file_access::{AutomationRoots, confine};
    use soundcraft_ui_egui::UiState;

    let fixture = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Ratings").unwrap();
    let library = fixture.join("Library");
    std::fs::create_dir(&library).unwrap();
    let preferences = fixture.join("Preferences.json");
    let originals = [("Field Room.wav", 0.25), ("Studio Room.wav", -0.375)].map(|(name, level)| {
        let path = library.join(name);
        write_workspace_audio(&path, vec![level; 4_096]);
        let bytes = std::fs::read(&path).unwrap();
        (path, bytes)
    });
    let scope = AutomationRoots::new(&[&library], &[]).unwrap().unwrap();
    let rate = |h: &mut Harness<'_, SoundApp>, row: &str, choice: &str| {
        h.get_by_label(row).click_accesskit();
        h.run_steps(3);
        h.get_by_label("File Rating").click_accesskit();
        h.run_steps(3);
        h.get_by_role_and_label(Role::RadioButton, choice).focus();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
    };
    let profile = confine(Some(&scope), || {
        let mut h = browse_workspace(&library);
        let empty = h.state().engine.session_arc();
        rate(&mut h, "🔊 Field Room.wav", "2 stars");
        h.get_by_label("🔊 Field Room.wav · 2 stars");
        rate(&mut h, "🔊 Studio Room.wav", "5 stars");
        h.get_by_label("🔊 Studio Room.wav · 5 stars");
        assert!(std::sync::Arc::ptr_eq(&empty, &h.state().engine.session_arc()));
        serde_json::to_vec(&h.state().ui).unwrap()
    });
    std::fs::write(&preferences, profile).unwrap();
    confine(Some(&scope), || {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
        app.ui = serde_json::from_slice::<UiState>(&std::fs::read(&preferences).unwrap()).unwrap();
        app.run("window.workspace", json!({})).unwrap();
        let mut h = workspace_harness(app);
        h.run_steps(3);
        h.get_by_label("🔊 Field Room.wav · 2 stars");
        h.get_by_label("🔊 Studio Room.wav · 5 stars");
        h.get_by_role_and_label(Role::TextInput, "Search filenames").focus();
        h.run_steps(2);
        h.event(egui::Event::Text("Room".into()));
        wait_for_workspace(&mut h, |h| h.query_by_label("Studio Room.wav · 5 stars").is_some());
        h.get_by_label("Field Room.wav · 2 stars");
        rate(&mut h, "Field Room.wav · 2 stars", "Unrated");
        h.get_by_label("Field Room.wav");
        h.get_by_label("Studio Room.wav · 5 stars");
        assert!(h.state().engine.session().sources.is_empty());
        assert!(h.state().engine.session().all_clips().next().is_none());
    });
    for (path, bytes) in originals {
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
    std::fs::remove_dir_all(fixture).unwrap();
}

#[test]
fn workspace_favorites_filter_survives_restart_and_reacts_to_removing_a_file() {
    use egui::accesskit::Toggled;
    use soundcraft_engine::file_access::{AutomationRoots, confine};
    use soundcraft_ui_egui::UiState;

    let fixture = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Asset-Favorites").unwrap();
    let library = fixture.join("Library");
    std::fs::create_dir(&library).unwrap();
    let originals = ["Bells.wav", "Chimes.wav", "Strings.wav"].map(|name| {
        let path = library.join(name);
        write_workspace_audio(&path, vec![0.125; 96]);
        let bytes = std::fs::read(&path).unwrap();
        (path, bytes)
    });
    let scope = AutomationRoots::new(&[&library], &[]).unwrap().unwrap();
    let snapshot = confine(Some(&scope), || {
        let mut h = browse_workspace(&library);
        let project = h.state().engine.session_arc();
        for name in ["🔊 Bells.wav", "🔊 Chimes.wav"] {
            h.get_by_label(name).click();
            h.run_steps(3);
            let favorite = h.get_by_role_and_label(Role::Button, "Favorite File");
            assert_eq!(favorite.accesskit_node().toggled(), Some(Toggled::False));
            favorite.focus();
            h.run_steps(2);
            h.key_press(egui::Key::Enter);
            h.run_steps(3);
            assert_eq!(h.get_by_role_and_label(Role::Button, "Favorite File").accesskit_node().toggled(), Some(Toggled::True));
        }
        h.get_by_role_and_label(Role::CheckBox, "Favorites Only").click();
        h.run_steps(3);
        h.get_by_label("🔊 Bells.wav");
        h.get_by_label("🔊 Chimes.wav");
        assert!(h.query_by_label("🔊 Strings.wav").is_none());
        assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));
        serde_json::to_vec(&h.state().ui).unwrap()
    });
    let prefs = fixture.join("Workspace Preferences.json");
    std::fs::write(&prefs, snapshot).unwrap();
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    app.ui = serde_json::from_slice::<UiState>(&std::fs::read(&prefs).unwrap()).unwrap();
    app.run("window.workspace", json!({})).unwrap();
    confine(Some(&scope), || {
        let mut h = workspace_harness(app);
        h.run_steps(3);
        assert_eq!(h.get_by_role_and_label(Role::CheckBox, "Favorites Only").accesskit_node().toggled(), Some(Toggled::True));
        h.get_by_label("🔊 Bells.wav").click();
        h.run_steps(3);
        assert_eq!(h.get_by_role_and_label(Role::Button, "Favorite File").accesskit_node().toggled(), Some(Toggled::True));
        h.get_by_role_and_label(Role::Button, "Favorite File").click();
        h.run_steps(3);
        assert!(h.query_by_label("🔊 Bells.wav").is_none());
        assert!(h.query_by_label("🔊 Strings.wav").is_none());
        h.get_by_label("🔊 Chimes.wav");

        h.get_by_role_and_label(Role::TextInput, "Search filenames").focus();
        h.run_steps(2);
        h.event(egui::Event::Text(".wav".into()));
        wait_for_workspace(&mut h, |h| h.query_by_label("Chimes.wav").is_some());
        assert!(h.query_by_label("Bells.wav").is_none());
        assert!(h.query_by_label("Strings.wav").is_none());
    });
    for (path, expected) in originals {
        assert_eq!(std::fs::read(path).unwrap(), expected);
    }
    std::fs::remove_dir_all(fixture).unwrap();
}

#[test]
fn workspace_searches_two_persisted_libraries_while_one_is_disconnected_and_recovers_its_rows() {
    use soundcraft_engine::file_access::{AutomationRoots, confine};

    let fixture = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Offline-Library").unwrap();
    let local = fixture.join("Editing Library");
    let removable = fixture.join("Field Library");
    let detached = fixture.join("Disconnected");
    let cache = fixture.join("Profile Media Index");
    for folder in [&local, &removable, &cache] {
        std::fs::create_dir(folder).unwrap();
    }
    let local_file = local.join("Room Close.wav");
    let remote_file = removable.join("Room Far.wav");
    write_workspace_audio(&local_file, vec![0.125; 96]);
    write_workspace_audio(&remote_file, vec![0.25; 96]);
    let pick = removable.clone();
    let services =
        Services { pick_folder: Some(Box::new(move |_| Some(pick.clone()))), workspace_metadata_index: Some(cache.clone()), ..Services::default() };
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, services);
    app.ui.workspace_dir = local.to_str().unwrap().into();
    app.run("window.workspace", json!({})).unwrap();

    let scope = AutomationRoots::new(&[&local, &removable, &cache], &[&cache]).unwrap().unwrap();
    confine(Some(&scope), || {
        let mut h = workspace_harness(app);
        h.run_steps(3);
        let indexed = |h: &Harness<'_, SoundApp>| h.query_by_label("1 indexed · 1 read · 0 reused · 0 removed").is_some();
        h.get_by_role_and_label(Role::Button, "Update Media Index").click();
        wait_for_workspace(&mut h, indexed);
        h.get_by_role_and_label(Role::Button, "Choose Folder…").click();
        h.run_steps(3);
        h.get_by_label(removable.to_str().unwrap());
        h.get_by_role_and_label(Role::Button, "Update Media Index").click();
        wait_for_workspace(&mut h, indexed);
    });

    // A disconnected mount may leave its empty mount point present with a different identity.
    std::fs::rename(&removable, &detached).unwrap();
    std::fs::create_dir(&removable).unwrap();
    let scoped_local = AutomationRoots::new(&[&local, &cache], &[]).unwrap().unwrap();
    confine(Some(&scoped_local), || {
        let command = json!({"by": "catalog", "index_dir": cache, "query": "room"});
        let value = soundcraft_engine::Engine::default().execute("workspace.search", &command).unwrap();
        assert_eq!(value["paths"], json!([local_file]));
        assert!(value.get("offline").is_none());
    });

    let services = Services { workspace_metadata_index: Some(cache), ..Services::default() };
    let mut restarted = SoundApp::new(soundcraft_engine::Engine::default(), None, services);
    restarted.ui.workspace_dir = local.to_str().unwrap().into();
    restarted.run("window.workspace", json!({})).unwrap();
    confine(Some(&scope), || {
        let mut h = workspace_harness(restarted);
        h.run_steps(3);
        let project = h.state().engine.session_arc();
        h.get_by_label("Search Indexed Libraries").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::TextInput, "Search filenames").focus();
        h.run_steps(2);
        h.event(egui::Event::Text("Room".into()));
        let offline = format!("{} · Offline", remote_file.display());
        wait_for_workspace(&mut h, |h| h.query_by_label(&offline).is_some());
        h.get_by_role_and_label(Role::Button, local_file.to_str().unwrap());
        h.get_by_role_and_label(Role::Label, &offline);
        assert_eq!(h.get_by_label("1 online · 1 offline").accesskit_node().live(), egui::accesskit::Live::Polite);
        assert!(h.query_by_role_and_label(Role::Button, remote_file.to_str().unwrap()).is_none());

        std::fs::remove_dir(&removable).unwrap();
        std::fs::rename(&detached, &removable).unwrap();
        wait_for_workspace(&mut h, |h| h.query_by_role_and_label(Role::Button, remote_file.to_str().unwrap()).is_some());
        assert!(h.query_by_label(&offline).is_none());
        assert_eq!(h.get_by_label("2 online · 0 offline").accesskit_node().live(), egui::accesskit::Live::Polite);
        h.get_by_role_and_label(Role::Button, local_file.to_str().unwrap());
        assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));
    });
    std::fs::remove_dir_all(fixture).unwrap();
}

#[test]
fn workspace_applies_author_prefix_and_comment_exclusion_independently_of_filenames() {
    use soundcraft_engine::file_access::{AutomationRoots, confine};

    let library = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Metadata-Text").unwrap();
    let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 96]] };
    for (name, author, comment) in [
        ("Nocturne Draft.wav", "Ada North", "Approved external recording"),
        ("Ada Approved.wav", "Ada West", "Project draft"),
        ("Ada Draft External.wav", "Mira South", "Approved external recording"),
        ("Final.wav", "Ada", "Confirmed take"),
    ] {
        let bwf = craft_audio::BwfInfo::default().with_originator(author).with_description(comment);
        let bytes = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default().with_bwf(bwf)).unwrap();
        std::fs::write(library.join(name), bytes).unwrap();
    }
    write_workspace_audio(&library.join("Ada Untagged.wav"), vec![0.125; 96]);

    let roots = AutomationRoots::new(&[&library], &[]).unwrap().unwrap();
    confine(Some(&roots), || {
        let mut h = browse_workspace(&library);
        let project = h.state().engine.session_arc();
        h.get_by_label("Metadata Filters").click();
        h.run_steps(3);
        let choose = |h: &mut Harness<'_, SoundApp>, name, option| {
            h.get_by_role_and_label(Role::ComboBox, name).click();
            h.run_steps(3);
            h.get_by_label(option).click();
            h.run_steps(3);
        };
        choose(&mut h, "Contains, metadata operator 1", "Starts with");
        h.get_by_role_and_label(Role::TextInput, "Metadata value 1").focus();
        h.run_steps(2);
        h.event(egui::Event::Text(" aDa ".into()));
        wait_for_workspace(&mut h, |h| h.query_by_label("Ada Approved.wav").is_some());
        h.get_by_label("Nocturne Draft.wav");
        assert!(h.query_by_label("Ada Draft External.wav").is_none());

        h.get_by_role_and_label(Role::Button, "Add Metadata Rule").click();
        h.run_steps(3);
        choose(&mut h, "Author, metadata field 2", "File comment");
        choose(&mut h, "Contains, metadata operator 2", "Does not contain");
        h.get_by_role_and_label(Role::TextInput, "Metadata value 2").focus();
        h.run_steps(2);
        h.event(egui::Event::Text("DRAFT".into()));
        h.run_steps(3);
        wait_for_workspace(&mut h, |h| {
            h.query_by_label("Nocturne Draft.wav").is_some()
                && h.query_by_label("Final.wav").is_some()
                && h.query_by_label("Ada Approved.wav").is_none()
        });
        assert!(h.query_by_label("Ada Draft External.wav").is_none());
        h.get_by_label("Ada Untagged.wav · Metadata unavailable");
        assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));

        let mut engine = soundcraft_engine::Engine::default();
        let result = engine
            .execute(
                "workspace.search",
                &json!({
                    "root": library,
                    "metadata": [
                        {"field": "author", "op": "starts_with", "value": "ADA"},
                        {"field": "comment", "op": "does_not_contain", "value": "draft"},
                    ],
                }),
            )
            .unwrap();
        assert_eq!(result["paths"], json!([library.join("Final.wav"), library.join("Nocturne Draft.wav")]));
        assert_eq!(result["metadata_unavailable"], json!([library.join("Ada Untagged.wav")]));
    });
    std::fs::remove_dir_all(library).unwrap();
}

#[test]
fn workspace_combines_filename_terms_using_any_or_all_within_the_selected_folder() {
    use soundcraft_engine::file_access::{AutomationRoots, confine};

    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Terms").unwrap();
    let library = root.join("Chosen");
    std::fs::create_dir_all(library.join("Takes")).unwrap();
    for name in ["Kick.wav", "Hat.wav", "Takes/Hat and Kick.wav", "Strings.wav"] {
        write_workspace_audio(&library.join(name), vec![0.125; 96]);
    }
    write_workspace_audio(&root.join("Kick Hat outside.wav"), vec![0.25; 96]);
    let mut h = browse_workspace(&library);
    h.get_by_role_and_label(Role::TextInput, "Search filenames").focus();
    h.run_steps(2);
    h.event(egui::Event::Text("kIcK HAT".into()));
    wait_for_workspace(&mut h, |h| h.query_by_label("No matching media files.").is_some());

    let both = Path::new("Takes").join("Hat and Kick.wav");
    let both = both.to_str().unwrap();
    h.get_by_role_and_label(Role::RadioButton, "Any term").click_accesskit();
    wait_for_workspace(&mut h, |h| h.query_by_label(both).is_some());
    h.get_by_label("Kick.wav");
    h.get_by_label("Hat.wav");
    assert!(h.query_by_label("Strings.wav").is_none());
    assert!(h.query_by_label("Kick Hat outside.wav").is_none());

    h.get_by_role_and_label(Role::RadioButton, "All terms").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    wait_for_workspace(&mut h, |h| h.query_by_label(both).is_some() && h.query_by_label("Kick.wav").is_none());
    assert!(h.query_by_label("Hat.wav").is_none());
    assert_eq!(h.get_by_role_and_label(Role::TextInput, "Search filenames").value().as_deref(), Some("kIcK HAT"));

    let scope = AutomationRoots::new(&[&library], &[]).unwrap().unwrap();
    let result = confine(Some(&scope), || {
        h.state_mut().engine.execute("workspace.search", &json!({"root": library, "query": "kIcK HAT", "text_match": "all"}))
    })
    .unwrap();
    assert_eq!(result["paths"], json!([library.join(both)]));
    assert!(
        confine(Some(&scope), || h.state_mut().engine.execute("workspace.search", &json!({"root": root, "query": "kIcK HAT", "text_match": "any"})))
            .is_err()
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn workspace_index_reuses_unchanged_headers_after_restart_and_rebuilds_every_file() {
    use soundcraft_engine::file_access::{AutomationRoots, confine};

    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Metadata-Index").unwrap();
    let library = root.join("Library");
    let cache = root.join("Profile").join("Workspace Index");
    std::fs::create_dir_all(library.join("Nested")).unwrap();
    let steady = Path::new("Nested").join("Steady.wav");
    let changed = library.join("Changed.wav");
    let repaired = library.join("Repair.wav");
    let write_audio = |path: &Path, sample_rate| {
        let audio = craft_audio::AudioBuffer { sample_rate, channels: vec![vec![0.125; 96]] };
        let bytes = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap();
        std::fs::write(path, bytes).unwrap();
    };
    for file in [library.join(&steady), changed.clone(), library.join("Removed.wav"), root.join("Outside.wav")] {
        write_audio(&file, 48_000);
    }
    std::fs::write(&repaired, b"temporarily unreadable WAV data").unwrap();
    let launch = || {
        let services = Services { workspace_metadata_index: Some(cache.clone()), ..Services::default() };
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, services);
        app.ui.workspace_dir = library.to_str().unwrap().into();
        app.run("window.workspace", json!({})).unwrap();
        let mut h = workspace_harness(app);
        h.run_steps(3);
        h
    };
    let mut first = launch();
    first.get_by_role_and_label(Role::Button, "Update Media Index").click_accesskit();
    wait_for_workspace(&mut first, |h| h.query_by_label("3 indexed · 4 read · 0 reused · 0 removed").is_some());
    first.get_by_label("Some files or folders could not be read.");
    drop(first);

    write_audio(&changed, 44_100);
    let changed_at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_002);
    std::fs::OpenOptions::new().write(true).open(&changed).unwrap().set_modified(changed_at).unwrap();
    write_audio(&repaired, 48_000);
    std::fs::remove_file(library.join("Removed.wav")).unwrap();
    let mut h = launch();
    let update = "3 indexed · 2 read · 1 reused · 1 removed";
    h.get_by_role_and_label(Role::Button, "Update Media Index").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    wait_for_workspace(&mut h, |h| h.query_by_label(update).is_some());
    assert_eq!(h.get_by_label(update).accesskit_node().live(), egui::accesskit::Live::Polite);

    let entry =
        std::fs::read_dir(&cache).unwrap().map(|file| file.unwrap().path()).find(|path| path.extension().is_some_and(|ext| ext == "json")).unwrap();
    // Distinguishable cached metadata proves that the search reads the index and the rebuild
    // measures even an unchanged source again.
    let mut cached: serde_json::Value = serde_json::from_slice(&std::fs::read(&entry).unwrap()).unwrap();
    cached["files"][steady.to_str().unwrap()]["properties"]["sample_rate"] = json!(44_100);
    std::fs::write(&entry, serde_json::to_vec(&cached).unwrap()).unwrap();

    h.get_by_role_and_label(Role::TextInput, "Sample rate (Hz)").focus();
    h.run_steps(2);
    h.event(egui::Event::Text("44100".into()));
    wait_for_workspace(&mut h, |h| h.query_by_label(steady.to_str().unwrap()).is_some());
    h.get_by_label("Changed.wav");
    assert!(h.query_by_label("Outside.wav").is_none());

    let rebuilt = "3 indexed · 3 read · 0 reused · 0 removed";
    h.get_by_role_and_label(Role::Button, "Rebuild Media Index").click_accesskit();
    wait_for_workspace(&mut h, |h| h.query_by_label(rebuilt).is_some() && h.query_by_label("Changed.wav").is_some());
    assert!(h.query_by_label(steady.to_str().unwrap()).is_none());

    let bytes = std::fs::read(&entry).unwrap();
    let readonly = AutomationRoots::new(&[&library, &cache], &[]).unwrap().unwrap();
    assert!(
        confine(Some(&readonly), || h.state_mut().engine.execute("workspace.refresh_index", &json!({"root": library, "index_dir": cache}))).is_err()
    );
    let scoped = AutomationRoots::new(&[&library, &cache], &[&cache]).unwrap().unwrap();
    assert!(confine(Some(&scoped), || h.state_mut().engine.execute("workspace.refresh_index", &json!({"root": root, "index_dir": cache}))).is_err());
    assert_eq!(std::fs::read(entry).unwrap(), bytes);
    let scoped_refresh =
        confine(Some(&scoped), || h.state_mut().engine.execute("workspace.refresh_index", &json!({"root": library, "index_dir": cache}))).unwrap();
    assert_eq!(scoped_refresh["reused"], 3);
    assert_eq!(scoped_refresh["probed"], 0);
    assert!(h.state().engine.session().sources.is_empty());
    std::fs::remove_dir_all(root).unwrap();
}

fn waveform_activity(h: &Harness<'_, SoundApp>) -> Option<Vec<f32>> {
    let rect = h.query_by_role_and_label(Role::Slider, "Waveform preview")?.rect();
    let columns = h.output().shapes.iter().filter_map(|shape| match &shape.shape {
        egui::Shape::LineSegment { points, .. }
            if rect.contains_rect(shape.clip_rect) && points.iter().all(|point| rect.contains(*point)) && points[0].x > rect.left() =>
        {
            Some((points[0].y - points[1].y).abs())
        }
        _ => None,
    });
    Some(columns.collect())
}

#[test]
fn workspace_keyboard_routes_preview_and_project_playback_independently_from_text_input() {
    use soundcraft_engine::file_access::{AutomationRoots, confine};
    use soundcraft_playback::Player;

    let fixture = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Preview-Shortcuts").unwrap();
    let library = fixture.join("Library");
    std::fs::create_dir(&library).unwrap();
    let cue = library.join("Room Air.wav");
    let bed = fixture.join("Project Bed.wav");
    let stereo = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.375; 48_000], vec![-0.125; 48_000]] };
    let original = craft_audio::encode(&stereo, &craft_audio::EncodeOptions::default()).unwrap();
    std::fs::write(&cue, &original).unwrap();
    write_workspace_audio(&bed, vec![0.125; 96_000]);
    let scope = AutomationRoots::new(&[&fixture], &[]).unwrap().unwrap();
    confine(Some(&scope), || {
        let mut engine = soundcraft_engine::Engine::default();
        engine.execute("file.import_audio", &json!({"path": bed})).unwrap();
        let project = engine.session_arc();
        let (player, mut render) = Player::callback_fixture(project.clone());
        let mut app = SoundApp::new(engine, Some(player), Services::default());
        app.ui.workspace_dir = library.to_str().unwrap().into();
        app.run("window.workspace", json!({})).unwrap();
        let mut h = workspace_harness(app);
        h.run_steps(3);
        let mut output = || {
            let mut pcm = [0.0; 512];
            render(&mut pcm);
            [pcm[256], pcm[257]]
        };
        let focus = |h: &mut Harness<'_, SoundApp>| {
            h.get_by_label("🔊 Room Air.wav").focus();
            h.run_steps(2);
        };
        let wait_preview = |h: &mut Harness<'_, SoundApp>| {
            wait_for_workspace(h, |h| h.query_by_label("Previewing Room Air.wav").is_some());
        };
        let shift_space = |h: &mut Harness<'_, SoundApp>| h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::Space);
        let assert_signal = |actual: [f32; 2], expected: [f32; 2]| {
            assert!(actual.into_iter().zip(expected).all(|(a, b)| (a - b).abs() < 0.002), "expected {expected:?}, got {actual:?}");
        };
        h.get_by_label("🔊 Room Air.wav").click_accesskit();
        h.run_steps(3);
        focus(&mut h);
        h.key_press(egui::Key::Space);
        h.run_steps(3);
        let baseline = output();
        assert!(baseline[0] > 0.0 && baseline[1] > 0.0);
        assert!(!h.state().player.as_ref().unwrap().file_preview_active());

        shift_space(&mut h);
        wait_preview(&mut h);
        let combined = [baseline[0] + 0.375, baseline[1] - 0.125];
        assert_signal(output(), combined);
        shift_space(&mut h);
        h.run_steps(3);
        assert_signal(output(), baseline);
        assert!(h.state().engine.transport.playing);

        h.get_by_label("Preview Options").click_accesskit();
        h.run_steps(2);
        h.get_by_label("Space Key in Workspace").click_accesskit();
        h.run_steps(3);
        h.get_by_role_and_label(Role::RadioButton, "File Preview").click_accesskit();
        h.run_steps(2);
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        focus(&mut h);
        h.key_press(egui::Key::Space);
        wait_preview(&mut h);
        assert_signal(output(), combined);
        shift_space(&mut h);
        h.run_steps(3);
        assert_signal(output(), [0.375, -0.125]);
        assert!(!h.state().engine.transport.playing);
        h.key_press(egui::Key::Space);
        h.run_steps(3);
        assert_signal(output(), [0.0; 2]);

        h.get_by_role_and_label(Role::TextInput, "Search filenames").focus();
        h.run_steps(2);
        h.event(egui::Event::Text("Room".into()));
        h.run_steps(2);
        h.key_press(egui::Key::Space);
        h.event(egui::Event::Text(" ".into()));
        h.event(egui::Event::Text("Air".into()));
        wait_for_workspace(&mut h, |h| {
            h.get_by_role_and_label(Role::TextInput, "Search filenames").value().as_deref() == Some("Room Air")
                && h.query_by_label("Room Air.wav").is_some()
        });
        assert_signal(output(), [0.0; 2]);
        assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));
    });
    assert_eq!(std::fs::read(cue).unwrap(), original);
    std::fs::remove_dir_all(fixture).unwrap();
}

#[test]
fn workspace_auto_preview_follows_keyboard_and_pointer_results_and_leaves_the_project_playing() {
    use soundcraft_engine::file_access::{AutomationRoots, confine};
    use soundcraft_playback::Player;

    let fixture = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Auto-Preview").unwrap();
    let library = fixture.join("Library");
    let catalogs = fixture.join("Catalogs");
    std::fs::create_dir(&library).unwrap();
    std::fs::create_dir(&catalogs).unwrap();
    let bed = fixture.join("Project Bed.wav");
    let catalog = catalogs.join("Cues.json");
    let gone = library.join("Cue Gone.wav");
    let offline = library.join("Saved Offline.wav");
    let originals = [("Cue A.wav", 0.25), ("Cue B.wav", -0.25), ("Cue C.wav", 0.5)].map(|(name, signal)| {
        let path = library.join(name);
        write_workspace_audio(&path, vec![signal; 12_000]);
        let bytes = std::fs::read(&path).unwrap();
        (path, bytes)
    });
    write_workspace_audio(&bed, vec![0.125; 96_000]);
    write_workspace_audio(&gone, vec![-0.5; 12_000]);
    write_workspace_audio(&offline, vec![0.375; 12_000]);
    let scope = AutomationRoots::new(&[&fixture], &[&catalogs]).unwrap().unwrap();
    confine(Some(&scope), || {
        let mut engine = soundcraft_engine::Engine::default();
        engine.execute("file.import_audio", &json!({"path": bed})).unwrap();
        engine.execute("workspace.catalog_create", &json!({"path": catalog, "name": "Cues"})).unwrap();
        let files = [&originals[0].0, &originals[2].0, &offline];
        engine.execute("workspace.catalog_edit", &json!({"path": catalog, "edit": {"operation": "add", "files": files}})).unwrap();
        std::fs::remove_file(&offline).unwrap();

        let project = engine.session_arc();
        let (player, mut render) = Player::callback_fixture(project.clone());
        let picked = catalog.clone();
        let services = Services { pick_open: Some(Box::new(move |_, _| Some(picked.clone()))), ..Services::default() };
        let mut app = SoundApp::new(engine, Some(player), services);
        app.ui.workspace_dir = library.to_str().unwrap().into();
        app.run("window.workspace", json!({})).unwrap();
        let mut h = workspace_harness(app);
        h.run_steps(3);
        h.state_mut().run("transport.play", json!({"from": 0})).unwrap();
        h.run_steps(3);
        let mut output = || {
            let mut pcm = [0.0; 512];
            render(&mut pcm);
            [pcm[256], pcm[257]]
        };
        let baseline = output();
        assert!(baseline[0] > 0.0 && baseline[1] > 0.0);
        let toggle = |h: &mut Harness<'_, SoundApp>, expected| {
            h.get_by_label("Preview Options").click_accesskit();
            h.run_steps(3);
            h.get_by_role_and_label(Role::CheckBox, "Auto Preview").click_accesskit();
            h.run_steps(2);
            assert_eq!(h.get_by_role_and_label(Role::CheckBox, "Auto Preview").accesskit_node().toggled(), Some(expected));
            h.get_by_label("Preview Options").click_accesskit();
            h.run_steps(3);
        };
        toggle(&mut h, egui::accesskit::Toggled::True);
        h.get_by_role_and_label(Role::TextInput, "Search filenames").focus();
        h.run_steps(2);
        h.event(egui::Event::Text("Cue".into()));
        wait_for_workspace(&mut h, |h| h.query_by_label("Cue Gone.wav").is_some());

        let wait = |h: &mut Harness<'_, SoundApp>, name: &str| {
            wait_for_workspace(h, |h| h.query_by_label(&format!("Previewing {name}")).is_some());
        };
        let check = |signal: f32, rendered: [f32; 2]| {
            for channel in 0..2 {
                assert!(
                    (rendered[channel] - baseline[channel] - signal * std::f32::consts::FRAC_1_SQRT_2).abs() < 0.002,
                    "preview {signal} and project {baseline:?} should be audible together, got {rendered:?}"
                );
            }
        };
        h.get_by_label("Cue A.wav").click();
        wait(&mut h, "Cue A.wav");
        check(0.25, output());
        h.get_by_label("Cue A.wav").focus();
        h.run_steps(2);
        h.key_press(egui::Key::ArrowDown);
        wait(&mut h, "Cue B.wav");
        check(-0.25, output());
        h.key_press(egui::Key::ArrowDown);
        wait(&mut h, "Cue C.wav");
        check(0.5, output());

        std::fs::remove_file(&gone).unwrap();
        h.get_by_label("Cue Gone.wav").click_accesskit();
        h.run_steps(3);
        wait_for_workspace(&mut h, |h| h.get_by_role_and_label(Role::Button, "Stop Preview").accesskit_node().is_disabled());
        assert_eq!(output(), baseline);

        h.get_by_label("Catalog").click();
        h.run_steps(3);
        h.get_by_label("Open Catalog…").click();
        h.run_steps(3);
        h.get_by_label("Cue C.wav").click_accesskit();
        wait(&mut h, "Cue C.wav");
        check(0.5, output());
        h.get_by_label("Saved Offline.wav · Offline").click_accesskit();
        h.run_steps(3);
        h.get_by_label("This file is offline and cannot be previewed.");
        assert!(h.get_by_label("Play Preview").accesskit_node().is_disabled());
        assert_eq!(output(), baseline);

        h.get_by_label("Cue C.wav").click_accesskit();
        wait(&mut h, "Cue C.wav");
        toggle(&mut h, egui::accesskit::Toggled::False);
        h.get_by_label("Cue A.wav").click_accesskit();
        h.run_steps(3);
        assert!(h.get_by_role_and_label(Role::Button, "Stop Preview").accesskit_node().is_disabled());
        assert_eq!(output(), baseline);
        h.get_by_role_and_label(Role::Button, "Play Preview").click_accesskit();
        wait(&mut h, "Cue A.wav");
        check(0.25, output());
        assert!(h.state().engine.transport.playing);
        assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));
    });
    for (path, original) in originals {
        assert_eq!(std::fs::read(path).unwrap(), original);
    }
    std::fs::remove_dir_all(fixture).unwrap();
}

#[test]
fn workspace_loop_preview_repeats_exact_passes_then_normal_preview_ends_after_one() {
    use soundcraft_engine::file_access::{AutomationRoots, confine};
    use soundcraft_playback::Player;

    let fixture = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Preview-Loop").unwrap();
    let library = fixture.join("Library");
    std::fs::create_dir(&library).unwrap();
    let cue = library.join("One Second.wav");
    let bed = fixture.join("Project Bed.wav");
    let mut left = vec![0.375; 44_100];
    left[22_050..].fill(-0.25);
    let audio = craft_audio::AudioBuffer { sample_rate: 44_100, channels: vec![left, vec![0.125; 44_100]] };
    let original = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap();
    std::fs::write(&cue, &original).unwrap();
    write_workspace_audio(&bed, vec![0.125; 48_000 * 6]);
    let scope = AutomationRoots::new(&[&fixture], &[]).unwrap().unwrap();
    confine(Some(&scope), || {
        let mut engine = soundcraft_engine::Engine::default();
        engine.execute("file.import_audio", &json!({"path": bed})).unwrap();
        let project = engine.session_arc();
        let (player, mut render) = Player::callback_fixture(project.clone());
        let mut app = SoundApp::new(engine, Some(player), Services::default());
        app.ui.workspace_dir = library.to_str().unwrap().into();
        app.run("window.workspace", json!({})).unwrap();
        let mut h = workspace_harness(app);
        h.run_steps(3);
        h.state_mut().run("transport.play", json!({"from": 0})).unwrap();
        h.run_steps(3);
        let mut output = |frames: usize| {
            let mut pcm = vec![0.0; frames * 2];
            for block in pcm.chunks_mut(386) {
                render(block);
            }
            pcm
        };
        let warm = output(512);
        let baseline = [warm[512], warm[513]];
        assert!(baseline[0] > 0.0 && baseline[1] > 0.0);

        h.get_by_label("🔊 One Second.wav").click_accesskit();
        wait_for_workspace(&mut h, |h| h.query_by_role_and_label(Role::Slider, "Waveform preview").is_some());
        let toggle_loop = |h: &mut Harness<'_, SoundApp>, expected| {
            h.get_by_label("Preview Options").click_accesskit();
            h.run_steps(3);
            h.get_by_role_and_label(Role::CheckBox, "Loop Preview").click_accesskit();
            h.run_steps(2);
            assert_eq!(h.get_by_role_and_label(Role::CheckBox, "Loop Preview").accesskit_node().toggled(), Some(expected));
            h.key_press(egui::Key::Escape);
            h.run_steps(3);
            assert!(h.state().engine.transport.playing);
        };
        let play = |h: &mut Harness<'_, SoundApp>| {
            h.get_by_role_and_label(Role::Button, "Play Preview").click_accesskit();
            wait_for_workspace(h, |h| h.query_by_label("Previewing One Second.wav").is_some());
        };
        toggle_loop(&mut h, egui::accesskit::Toggled::True);
        play(&mut h);
        let pass = 48_000 * 2;
        let repeated = output(3 * 48_000 + 128);
        assert!(repeated[0..pass] == repeated[pass..pass * 2], "the second pass must repeat the first at the exact sample");
        assert!(repeated[0..pass] == repeated[pass * 2..pass * 3], "the third pass must repeat the first at the exact sample");
        assert!(repeated[0..256] == repeated[pass * 3..], "loop playback must continue after three passes");
        assert!(
            repeated[256] > baseline[0] + 0.3 && repeated[pass - 256] < baseline[0] - 0.2,
            "expected both cue sections mixed with the project bed {baseline:?}, got {} and {} with transport playing {}",
            repeated[256],
            repeated[pass - 256],
            h.state().engine.transport.playing
        );
        assert!(h.state().player.as_ref().unwrap().file_preview_active());

        h.get_by_role_and_label(Role::Button, "Stop Preview").click_accesskit();
        h.run_steps(3);
        assert!(output(128).chunks_exact(2).all(|frame| frame == baseline));
        toggle_loop(&mut h, egui::accesskit::Toggled::False);
        play(&mut h);
        let one_shot = output(48_000 + 128);
        assert!(one_shot[..pass] == repeated[..pass], "a normal preview must play the same first pass over the running project");
        assert!(one_shot[pass..].chunks_exact(2).all(|frame| frame == baseline));
        assert!(!h.state().player.as_ref().unwrap().file_preview_active());
        h.run_steps(3);
        assert!(h.state().engine.transport.playing);
        assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));
    });
    assert_eq!(std::fs::read(cue).unwrap(), original);
    std::fs::remove_dir_all(fixture).unwrap();
}

#[test]
fn workspace_preview_gain_and_channel_meters_leave_the_playing_project_mix_unchanged() {
    use soundcraft_engine::file_access::{AutomationRoots, confine};
    use soundcraft_playback::{MeterSnapshot, Player};

    let fixture = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Preview-Gain").unwrap();
    let library = fixture.join("Library");
    std::fs::create_dir(&library).unwrap();
    let audition = library.join("Stereo Cue.wav");
    let bed = fixture.join("Project Bed.wav");
    let encode = |left, right| {
        let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![left; 48_000], vec![right; 48_000]] };
        craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap()
    };
    let audition_bytes = encode(0.375, -0.125);
    let bed_bytes = encode(0.125, 0.0625);
    std::fs::write(&audition, &audition_bytes).unwrap();
    std::fs::write(&bed, &bed_bytes).unwrap();
    let roots = AutomationRoots::new(&[&fixture], &[]).unwrap().unwrap();
    confine(Some(&roots), || {
        let mut engine = soundcraft_engine::Engine::default();
        engine.execute("file.import_audio", &json!({"path": bed})).unwrap();
        let track = engine.session().tracks[0].id;
        engine.execute("mix.volume", &json!({"track": track, "db": -3.0})).unwrap();
        let project = engine.session_arc();
        let (player, mut render) = Player::callback_fixture(project.clone());
        let mut app = SoundApp::new(engine, Some(player), Services::default());
        app.ui.workspace_dir = library.to_str().unwrap().into();
        app.run("window.workspace", json!({})).unwrap();
        let mut h = workspace_harness(app);
        h.run_steps(3);
        h.state_mut().run("transport.play", json!({"from": 0})).unwrap();
        h.run_steps(3);
        let mut measure = |h: &Harness<'_, SoundApp>| {
            let mut pcm = [0.0; 512];
            render(&mut pcm);
            let mut meters = MeterSnapshot::default();
            assert!(h.state().player.as_ref().unwrap().take_meters(&mut meters));
            ([pcm[256], pcm[257]], meters.main.peak)
        };
        let (bed, project_peaks) = measure(&h);
        assert!(bed[0] > bed[1] && bed[1] > 0.0);
        h.get_by_label("🔊 Stereo Cue.wav").click_accesskit();
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "Play Preview").click_accesskit();
        wait_for_workspace(&mut h, |h| h.query_by_label("Previewing Stereo Cue.wav").is_some());
        let (unity, peaks_at_unity) = measure(&h);
        assert!((unity[0] - bed[0] - 0.375).abs() < 0.002);
        assert!((unity[1] - bed[1] + 0.125).abs() < 0.002);
        assert_eq!(peaks_at_unity, project_peaks);

        h.get_by_label("Preview Options").click();
        h.run_steps(3);
        let level = |h: &Harness<'_, SoundApp>, label: &str| {
            let value = h.get_by_role_and_label(Role::Meter, label).value().unwrap();
            value.split_whitespace().next().unwrap().parse::<f32>().unwrap()
        };
        let loud = [level(&h, "Preview Left"), level(&h, "Preview Right")];
        assert!(loud[0] > loud[1]);
        h.get_by_role_and_label(Role::Slider, "Preview Gain").focus();
        h.run_steps(2);
        for _ in 0..6 {
            h.key_press(egui::Key::ArrowLeft);
            h.step();
        }
        let db = h.get_by_role_and_label(Role::Slider, "Preview Gain").accesskit_node().numeric_value().unwrap() as f32;
        assert!(db < -3.0);
        let gain = soundcraft_dsp::db_to_gain(db);
        measure(&h);
        h.run_steps(2);
        let (attenuated, peaks_at_lower_gain) = measure(&h);
        for channel in 0..2 {
            assert!((attenuated[channel] - bed[channel] - (unity[channel] - bed[channel]) * gain).abs() < 0.002);
        }
        h.run_steps(2);
        let quiet = [level(&h, "Preview Left"), level(&h, "Preview Right")];
        assert!((quiet[0] - loud[0] - db).abs() < 0.2 && (quiet[1] - loud[1] - db).abs() < 0.2);
        assert_eq!(peaks_at_lower_gain, project_peaks);

        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "Stop Preview").click_accesskit();
        h.run_steps(3);
        assert_eq!(measure(&h), (bed, project_peaks));
        assert_eq!(h.state().engine.session().track(track).unwrap().mixer.volume_db, -3.0);
        assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));
        assert!(h.state().engine.transport.playing);
    });
    assert_eq!(std::fs::read(audition).unwrap(), audition_bytes);
    assert_eq!(std::fs::read(bed).unwrap(), bed_bytes);
    std::fs::remove_dir_all(fixture).unwrap();
}

#[test]
fn workspace_previews_split_stereo_in_channel_order_and_can_audition_just_the_selection() {
    use soundcraft_engine::file_access::{AutomationRoots, confine};
    use soundcraft_playback::Player;

    let library = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Split-Preview").unwrap();
    let fixture = [("Ambience.L.wav", 48_000, 0.375), ("Ambience.R.wav", 48_000, -0.25), ("Room.L.wav", 44_100, 0.5), ("Room.R.wav", 48_000, -0.125)]
        .map(|(name, sample_rate, level)| {
            let audio = craft_audio::AudioBuffer { sample_rate, channels: vec![vec![level; 9_600]] };
            let bytes = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap();
            let path = library.join(name);
            std::fs::write(&path, &bytes).unwrap();
            (path, bytes)
        });
    let scope = AutomationRoots::new(&[&library], &[]).unwrap().unwrap();
    confine(Some(&scope), || {
        let mut h = browse_workspace(&library);
        let doc = h.state().engine.session_arc();
        let (player, mut render) = Player::callback_fixture(doc.clone());
        h.state_mut().player = Some(player);
        let select = |h: &mut Harness<'_, SoundApp>, name: &str| {
            h.get_by_label(&format!("🔊 {name}")).click_accesskit();
            h.run_steps(3);
        };
        let mut audition = |h: &mut Harness<'_, SoundApp>, name: &str| {
            h.get_by_role_and_label(Role::Button, "Play Preview").click_accesskit();
            h.run_steps(3);
            wait_for_workspace(h, |h| h.query_by_label(&format!("Previewing {name}")).is_some());
            let mut samples = [0.0; 512];
            render(&mut samples);
            [samples[256], samples[257]]
        };
        select(&mut h, "Ambience.R.wav");
        let [left, right] = audition(&mut h, "Ambience.R.wav");
        assert!((left - 0.375).abs() < 0.001 && (right + 0.25).abs() < 0.001);

        h.get_by_label("Preview Options").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::CheckBox, "Preview Selected Channel Only").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Space);
        h.run_steps(2);
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        let [left, right] = audition(&mut h, "Ambience.R.wav");
        assert!(left < -0.15 && (left - right).abs() < 0.001);

        select(&mut h, "Room.R.wav");
        let [left, right] = audition(&mut h, "Room.R.wav");
        assert!(left < -0.08 && (left - right).abs() < 0.001, "a different sample rate should leave the selection in mono");
        select(&mut h, "Ambience.L.wav");
        let [left, right] = audition(&mut h, "Ambience.L.wav");
        assert!((left - 0.375).abs() < 0.001 && (right + 0.25).abs() < 0.001);
        assert!(std::sync::Arc::ptr_eq(&doc, &h.state().engine.session_arc()));
        assert_eq!(h.state().engine.transport.position, 0);
    });
    for (path, expected) in fixture {
        assert_eq!(std::fs::read(path).unwrap(), expected);
    }
    std::fs::remove_dir_all(library).unwrap();
}

#[test]
fn workspace_auditions_after_the_first_waveform_transient_without_moving_project_transport() {
    use soundcraft_playback::Player;

    let library = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Cued-Audio").unwrap();
    let path = library.join("Two Transients.wav");
    let mut samples = vec![0.0; 9_600];
    samples[900..1_060].fill(-0.65);
    samples[5_500..5_760].fill(0.55);
    write_workspace_audio(&path, samples);
    let original_audio = std::fs::read(&path).unwrap();

    let mut h = browse_workspace(&library);
    let app = h.state_mut();
    app.run("track.new", json!({"name": "Project track"})).unwrap();
    app.run("edit.select", json!({"start": 9_600, "end": 14_400})).unwrap();
    let before = app.engine.session().to_json().unwrap();
    let position = app.position();
    let transport = app.engine.transport.position;
    let undo = app.engine.undo_history().len();
    let (player, mut render) = Player::callback_fixture(app.engine.session_arc());
    app.player = Some(player);

    let waveform = "Waveform preview";
    let status = "Previewing Two Transients.wav";
    h.get_by_label("🔊 Two Transients.wav").click_accesskit();
    wait_for_workspace(&mut h, |h| h.query_by_role_and_label(Role::Slider, waveform).is_some());
    h.run_steps(3);
    let waveform_rect = h.get_by_role_and_label(Role::Slider, waveform).rect();
    let at = egui::pos2(waveform_rect.left() + 0.45 * waveform_rect.width(), waveform_rect.center().y);
    h.event(egui::Event::PointerMoved(at));
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
    }
    wait_for_workspace(&mut h, |h| h.query_by_label(status).is_some());
    let selected = h.get_by_role_and_label(Role::Slider, waveform).accesskit_node().numeric_value().unwrap();
    assert!((0.08..0.10).contains(&selected));
    let mut output = [0.0; 4_096];
    render(&mut output);
    assert!(output.iter().any(|sample| *sample > 0.20), "the later transient must be audible");
    assert!(output.iter().all(|sample| *sample >= -0.01), "the earlier negative transient must be skipped");

    h.get_by_role_and_label(Role::Button, "Stop Preview").click_accesskit();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Slider, waveform).focus();
    h.run_steps(2);
    h.key_press(egui::Key::ArrowRight);
    h.run_steps(2);
    let moved = h.get_by_role_and_label(Role::Slider, waveform).accesskit_node().numeric_value().unwrap();
    assert!(moved > selected);
    h.key_press(egui::Key::Enter);
    wait_for_workspace(&mut h, |h| h.query_by_label(status).is_some());
    render(&mut output);
    assert!(output.iter().any(|sample| *sample > 0.20));
    assert!(output.iter().all(|sample| *sample >= -0.01));

    let app = h.state();
    assert_eq!(app.engine.session().to_json().unwrap(), before);
    assert_eq!(app.engine.undo_history().len(), undo);
    assert_eq!(app.position(), position);
    assert_eq!(app.engine.transport.position, transport);
    assert!(!app.is_playing());
    assert_eq!(std::fs::read(&path).unwrap(), original_audio);
    std::fs::remove_dir_all(library).unwrap();
}

#[test]
fn workspace_draws_different_waveforms_and_reloads_a_replaced_file() {
    let library = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Waveforms").unwrap();
    let tone: Vec<f32> = (0..4_800).map(|frame| (frame as f32 * 0.25).sin() * 0.5).collect();
    let mut transient = vec![0.0; tone.len()];
    transient[3_698..3_702].copy_from_slice(&[-0.8, -0.4, 0.75, 0.4]);
    write_workspace_audio(&library.join("Tone.wav"), tone.clone());
    write_workspace_audio(&library.join("Transient.wav"), transient);

    let mut h = browse_workspace(&library);
    let original = h.state().engine.session().to_json().unwrap();
    let active = |h: &Harness<'_, SoundApp>| waveform_activity(h).map(|columns| columns.into_iter().filter(|height| *height > 1.0).count());
    h.get_by_label("🔊 Tone.wav").click_accesskit();
    wait_for_workspace(&mut h, |h| active(h).is_some_and(|count| count >= 100));
    let tone_activity = active(&h).unwrap();

    h.get_by_label("🔊 Transient.wav").click_accesskit();
    wait_for_workspace(&mut h, |h| active(h).is_some_and(|count| count > 0 && count < tone_activity / 4));
    let columns = waveform_activity(&h).unwrap();
    assert!(columns[..columns.len() / 2].iter().all(|height| *height <= 1.0));
    assert!(columns[columns.len() / 2..].iter().any(|height| *height > 1.0));

    let changing = library.join("Transient.wav");
    let replacement = library.join("replacement.wav");
    write_workspace_audio(&replacement, tone);
    let changed_at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    std::fs::OpenOptions::new().write(true).open(&replacement).unwrap().set_modified(changed_at).unwrap();
    assert_eq!(std::fs::metadata(&replacement).unwrap().len(), std::fs::metadata(&changing).unwrap().len());
    std::fs::remove_file(&changing).unwrap();
    std::fs::rename(replacement, changing).unwrap();
    wait_for_workspace(&mut h, |h| active(h).is_some_and(|count| count > tone_activity / 2));
    assert_eq!(h.state().engine.session().to_json().unwrap(), original);
    std::fs::remove_dir_all(library).unwrap();
}

#[test]
fn workspace_reuses_read_only_file_peaks_after_restart_and_invalidates_them_on_edit() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Peak-Cache").unwrap();
    let library = root.join("Library");
    let cache = root.join("Profile").join("Waveform Cache");
    std::fs::create_dir(&library).unwrap();
    let source = library.join("Cached.wav");
    let tone: Vec<f32> = (0..4_800).map(|frame| (frame as f32 * 0.47).sin() * 0.6).collect();
    write_workspace_audio(&source, tone.clone());
    let original = std::fs::read(&source).unwrap();
    let file_permissions = std::fs::metadata(&source).unwrap().permissions();
    let mut read_only = file_permissions.clone();
    read_only.set_readonly(true);
    std::fs::set_permissions(&source, read_only).unwrap();
    #[cfg(unix)]
    let library_permissions = {
        use std::os::unix::fs::PermissionsExt;
        let original = std::fs::metadata(&library).unwrap().permissions();
        std::fs::set_permissions(&library, std::fs::Permissions::from_mode(0o555)).unwrap();
        original
    };

    let launch = || {
        let services = Services { workspace_waveform_cache: Some(cache.clone()), ..Services::default() };
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, services);
        app.ui.workspace_dir = library.to_str().unwrap().into();
        app.run("window.workspace", json!({})).unwrap();
        let mut h = workspace_harness(app);
        h.run_steps(3);
        h.get_by_label("🔊 Cached.wav").click_accesskit();
        h
    };
    let active = |h: &Harness<'_, SoundApp>| waveform_activity(h).map(|columns| columns.into_iter().filter(|height| *height > 1.0).count());
    let mut first = launch();
    wait_for_workspace(&mut first, |h| active(h).is_some_and(|count| count >= 100));
    drop(first);

    let entry_path = std::fs::read_dir(&cache)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|extension| extension == "json"))
        .unwrap();
    // Distinct valid peaks in the persisted cache let the restarted view prove a disk hit.
    let mut entry: serde_json::Value = serde_json::from_slice(&std::fs::read(&entry_path).unwrap()).unwrap();
    let peaks = entry["report"]["waveform"].as_array_mut().unwrap();
    peaks.fill(json!([0.0, 0.0]));
    std::fs::write(&entry_path, serde_json::to_vec(&entry).unwrap()).unwrap();

    let mut restarted = launch();
    wait_for_workspace(&mut restarted, |h| {
        waveform_activity(h).is_some_and(|columns| !columns.is_empty() && columns.into_iter().all(|height| height <= 1.0))
    });
    assert_eq!(std::fs::read(&source).unwrap(), original);
    assert!(std::fs::metadata(&source).unwrap().permissions().readonly());
    assert_eq!(std::fs::read_dir(&library).unwrap().count(), 1);

    #[cfg(unix)]
    std::fs::set_permissions(&library, library_permissions).unwrap();
    std::fs::set_permissions(&source, file_permissions).unwrap();
    write_workspace_audio(&source, tone.into_iter().rev().collect());
    let changed_at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_001);
    std::fs::OpenOptions::new().write(true).open(&source).unwrap().set_modified(changed_at).unwrap();
    wait_for_workspace(&mut restarted, |h| active(h).is_some_and(|count| count >= 100));
    assert_ne!(std::fs::read(&source).unwrap(), original);
    let updated: serde_json::Value = serde_json::from_slice(&std::fs::read(entry_path).unwrap()).unwrap();
    assert_ne!(updated["report"]["waveform"], entry["report"]["waveform"]);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn workspace_estimates_loop_tempo_keeps_one_shots_in_seconds_and_clears_analysis() {
    let library = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Tempo").unwrap();
    let rate = 48_000;
    let mut loop_audio = vec![0.0; rate * 4];
    let mut one_shot = vec![0.0; rate / 2];
    let pulse: Vec<_> = (0..rate / 350).map(|index| (index as f32 * 0.83).sin() * (1.0 - index as f32 / (rate / 350) as f32)).collect();
    for beat in 0..8 {
        let at = rate / 8 + beat * rate / 2;
        loop_audio[at..at + pulse.len()].copy_from_slice(&pulse);
    }
    one_shot[rate / 8..rate / 8 + pulse.len()].copy_from_slice(&pulse);
    let loop_path = library.join("Loop.wav");
    write_workspace_audio(&loop_path, loop_audio);
    write_workspace_audio(&library.join("One Shot.wav"), one_shot);
    let original_audio = std::fs::read(&loop_path).unwrap();

    let mut h = browse_workspace(&library);
    let original = h.state().engine.session().to_json().unwrap();
    h.get_by_label("🔊 Loop.wav").click_accesskit();
    wait_for_workspace(&mut h, |h| h.query_by_label("Duration: 4.00 s").is_some());
    h.get_by_label("Analyze Source Tempo").click_accesskit();
    let duration =
        |h: &Harness<'_, SoundApp>| h.get_all_by_role(Role::Label).filter_map(|label| label.value()).find(|value| value.contains(" beats at "));
    wait_for_workspace(&mut h, |h| duration(h).is_some());
    let musical = duration(&h).unwrap();
    let (beats, bpm) = musical.split_once(" beats at ").unwrap();
    assert!((beats.parse::<f64>().unwrap() - 8.0).abs() < 0.1, "{musical}");
    assert!((bpm.trim_end_matches(" BPM").parse::<f64>().unwrap() - 120.0).abs() < 1.0, "{musical}");
    h.get_by_label("Clear Analysis").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    wait_for_workspace(&mut h, |h| h.query_by_label("Duration: 4.00 s").is_some());
    assert!(duration(&h).is_none());

    h.get_by_label("🔊 One Shot.wav").click_accesskit();
    wait_for_workspace(&mut h, |h| h.query_by_label("Duration: 0.50 s").is_some());
    h.get_by_label("Analyze Source Tempo").click_accesskit();
    let no_tempo = "Not enough regular transients to estimate a source tempo.";
    wait_for_workspace(&mut h, |h| h.query_by_label(no_tempo).is_some());
    h.get_by_label("Duration: 0.50 s");
    assert!(duration(&h).is_none());
    h.get_by_label("Clear Analysis").click_accesskit();
    h.run_steps(3);
    assert!(h.query_by_label(no_tempo).is_none());

    let result = h.state_mut().engine.execute("workspace.inspect_audio", &json!({"path": loop_path, "analyze_tempo": true})).unwrap();
    assert!((result["bpm"].as_f64().unwrap() - 120.0).abs() < 1.0);
    assert!((result["duration_beats"].as_f64().unwrap() - 8.0).abs() < 0.1);
    assert_eq!(h.state().engine.session().to_json().unwrap(), original);
    assert_eq!(std::fs::read(&loop_path).unwrap(), original_audio);
    assert_eq!(std::fs::read_dir(&library).unwrap().count(), 2);
    std::fs::remove_dir_all(library).unwrap();
}

#[test]
fn workspace_favorite_folders_survive_restart_and_an_unavailable_favorite() {
    use soundcraft_ui_egui::UiState;

    let library = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Favorite-Folders").unwrap();
    let first = library.join("First").join("Drums");
    let second = library.join("Second").join("Strings");
    for folder in [&first, &second] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let paths = [&first, &second].map(|path| path.to_str().unwrap().to_owned());
    let make_harness = |app| {
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1400.0, 950.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        )
    };
    let picks = std::cell::RefCell::new(std::collections::VecDeque::from([first.clone(), second.clone()]));
    let services = Services { pick_folder: Some(Box::new(move |_| picks.borrow_mut().pop_front())), ..Services::default() };
    let mut old = make_harness(SoundApp::new(soundcraft_engine::Engine::default(), None, services));
    old.state_mut().ui = serde_json::from_value(json!({"workspace_dir": library})).unwrap();
    assert!(old.state().ui.workspace_favorite_folders.is_empty());
    old.state_mut().run("window.workspace", json!({})).unwrap();
    old.run_steps(3);

    let open_menu = |h: &mut Harness<SoundApp>| {
        if h.query_by_label("Add Current Folder to Favorites").is_none() {
            h.get_by_label("Favorite Folders").click();
            h.run_steps(3);
        }
    };
    for folder in &paths {
        old.get_by_label("Choose Folder…").click();
        old.run_steps(3);
        assert_eq!(old.state().ui.workspace_dir, *folder);
        open_menu(&mut old);
        old.get_by_label("Add Current Folder to Favorites").click();
        old.run_steps(3);
    }
    assert_eq!(old.state().ui.workspace_favorite_folders, paths);
    let prefs = library.join("ui-preferences.json");
    std::fs::write(&prefs, serde_json::to_vec(&old.state().ui).unwrap()).unwrap();
    drop(old);

    let mut h = make_harness(SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default()));
    h.state_mut().ui = serde_json::from_slice::<UiState>(&std::fs::read(prefs).unwrap()).unwrap();
    h.state_mut().run("window.workspace", json!({})).unwrap();
    h.run_steps(3);
    let open_favorite = |h: &mut Harness<SoundApp>, path: &str| {
        open_menu(h);
        h.get_by_role_and_label(Role::Button, path).click();
        h.run_steps(3);
    };
    for path in &paths {
        open_favorite(&mut h, path);
        assert_eq!(h.state().ui.workspace_dir, *path);
    }

    std::fs::rename(&first, library.join("Offline Drums")).unwrap();
    h.get_by_label("Parent folder").click();
    h.run_steps(3);
    assert_eq!(Path::new(&h.state().ui.workspace_dir), second.parent().unwrap());
    open_favorite(&mut h, &paths[0]);
    h.get_by_label(&format!("Could not open favorite folder {}", paths[0]));
    assert_eq!(Path::new(&h.state().ui.workspace_dir), second.parent().unwrap());
    open_favorite(&mut h, &paths[1]);
    assert_eq!(h.state().ui.workspace_dir, paths[1]);
    assert_eq!(h.state().ui.workspace_favorite_folders, paths);
    std::fs::remove_dir_all(library).unwrap();
}

#[test]
fn the_workspace_finds_recursively_matching_media_files() {
    let library = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Library").unwrap();
    let first = Path::new("Acoustic").join("Harp.wav");
    let second = Path::new("Electric").join("Takes").join("Take HARP.wav");
    let other = Path::new("Acoustic").join("Violin.wav");
    let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.125; 120]] };
    let bytes = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap();
    for path in [&first, &second, &other] {
        let file = library.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, &bytes).unwrap();
    }
    std::fs::write(library.join("Harp.txt"), "not audio").unwrap();
    let app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1400.0, 950.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    h.state_mut().ui.workspace_dir = library.to_str().unwrap().into();
    h.state_mut().run("window.workspace", json!({})).unwrap();
    h.run_steps(3);
    h.get_by_role_and_label(Role::TextInput, "Search filenames").focus();
    h.run_steps(2);
    h.event(egui::Event::Text("hArP".into()));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while h.query_by_label(&second.to_string_lossy()).is_none() {
        h.step();
        assert!(std::time::Instant::now() < until, "workspace search did not finish");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    h.get_by_label(&first.to_string_lossy());
    assert!(h.query_by_label(&other.to_string_lossy()).is_none());
    assert!(h.query_by_label("Harp.txt").is_none());
    std::fs::remove_dir_all(library).unwrap();
}

#[test]
fn the_workspace_combines_stereo_and_sample_rate_and_labels_unavailable_metadata() {
    let library = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Audio-Filter").unwrap();
    for (file, sample_rate, channels) in [("Match.wav", 48_000, 2), ("Unmatched Rate.wav", 44_100, 2), ("Unmatched Width.wav", 48_000, 1)] {
        let audio = craft_audio::AudioBuffer { sample_rate, channels: vec![vec![0.25; 96]; channels] };
        let bytes = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap();
        std::fs::write(library.join(file), bytes).unwrap();
    }
    std::fs::write(library.join("Broken.wav"), b"not a WAV file").unwrap();

    let app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1400.0, 950.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    h.state_mut().ui.workspace_dir = library.to_str().unwrap().into();
    h.state_mut().run("window.workspace", json!({})).unwrap();
    h.run_steps(3);
    h.get_by_role_and_label(Role::CheckBox, "Stereo only").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::TextInput, "Sample rate (Hz)").focus();
    h.run_steps(2);
    h.event(egui::Event::Text("48000".into()));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        h.step();
        if h.query_by_label("Match.wav").is_some()
            && h.query_by_label("Broken.wav · Metadata unavailable").is_some()
            && h.query_by_label("Unmatched Rate.wav").is_none()
        {
            break;
        }
        assert!(std::time::Instant::now() < until, "combined Workspace metadata search did not finish");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(h.query_by_label("Unmatched Width.wav").is_none());
    assert!(h.query_by_label("Broken.wav").is_none());
    std::fs::remove_dir_all(library).unwrap();
}

#[test]
fn the_workspace_finds_only_presets_with_the_saved_tag_after_restart() {
    let library = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Tagged-Presets").unwrap();
    let first = Path::new("First").join("Lead.json");
    let second = Path::new("Second").join("Deeper").join("Backing.JSON");
    let different = Path::new("Second").join("dialogue.json");
    let mut original = soundcraft_engine::Engine::default();
    original.execute("track.new", &json!({"name": "Vox"})).unwrap();
    let before = original.session_arc();
    let undo = original.undo_history().len();
    for (relative, tags) in [(&first, json!(["Dialogue", "VO"])), (&second, json!([" dialogue "])), (&different, json!(["dialogue bus"]))] {
        let path = library.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        original.execute("track.save_preset", &json!({"track": "Vox", "path": path, "tags": tags})).unwrap();
    }
    assert!(std::sync::Arc::ptr_eq(&before, &original.session_arc()));
    assert_eq!(original.undo_history().len(), undo);
    std::fs::write(library.join("unrelated.json"), r#"{"format":"unrelated","tags":["dialogue"]}"#).unwrap();
    drop(original);

    let app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1400.0, 950.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    h.state_mut().ui.workspace_dir = library.to_str().unwrap().into();
    h.state_mut().run("window.workspace_presets", json!({})).unwrap();
    h.run_steps(3);
    h.get_by_role_and_label(Role::TextInput, "Search preset tags").focus();
    h.run_steps(2);
    h.event(egui::Event::Text(" DiALOGuE ".into()));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while h.query_by_label(&second.to_string_lossy()).is_none() {
        h.step();
        assert!(std::time::Instant::now() < until, "workspace preset search did not finish");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    h.get_by_label(&first.to_string_lossy());
    assert!(h.query_by_label(&different.to_string_lossy()).is_none());
    assert!(h.query_by_label("unrelated.json").is_none());
    assert!(h.state().engine.session().tracks.is_empty());
    std::fs::remove_dir_all(library).unwrap();
}

#[test]
fn the_workspace_plays_switches_and_stops_file_audio_without_editing_the_project() {
    use soundcraft_playback::Player;

    let library = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Preview-Library").unwrap();
    for (name, left, right) in [("First.wav", 0.5, 0.0), ("Second.wav", 0.0, -0.375)] {
        let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![left; 4_800], vec![right; 4_800]] };
        let bytes = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap();
        std::fs::write(library.join(name), bytes).unwrap();
    }
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    app.run("track.new", json!({"name": "Existing track"})).unwrap();
    app.run("edit.select", json!({"start": 9600, "end": 9600})).unwrap();
    let before = app.engine.session_arc();
    let undo = app.engine.undo_history().len();
    let (player, mut render) = Player::callback_fixture(app.engine.session_arc());
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1400.0, 950.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(2);
    h.state_mut().player = Some(player);
    h.state_mut().ui.workspace_dir = library.to_str().unwrap().into();
    h.state_mut().run("window.workspace", json!({})).unwrap();
    h.run_steps(3);
    let position = h.state().position();
    let transport_position = h.state().engine.transport.position;

    for (name, expected) in [("First.wav", [0.5, 0.0]), ("Second.wav", [0.0, -0.375])] {
        let row = format!("🔊 {name}");
        h.get_by_label(&row).click();
        h.run_steps(2);
        assert_eq!(h.get_by_label(&row).accesskit_node().toggled(), Some(egui::accesskit::Toggled::True));
        h.get_by_label("Play Preview").click();
        h.run_steps(2);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let status = format!("Previewing {name}");
        while h.query_by_label(&status).is_none() {
            h.step();
            assert!(std::time::Instant::now() < until, "no preview for {name}");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let mut output = [0.0; 512];
        render(&mut output);
        assert!((output[256] - expected[0]).abs() < 0.001);
        assert!((output[257] - expected[1]).abs() < 0.001);
    }
    h.get_by_label("Stop Preview").click();
    h.run_steps(2);
    let mut output = [1.0; 512];
    render(&mut output);
    assert!(output.iter().all(|sample| *sample == 0.0));

    let app = h.state();
    let after = app.engine.session();
    assert_eq!(before.tracks, after.tracks);
    assert_eq!(before.sources, after.sources);
    assert_eq!(before.edit.selection, after.edit.selection);
    assert_eq!(app.engine.undo_history().len(), undo);
    assert!(!app.is_playing());
    assert_eq!(app.position(), position);
    assert_eq!(app.engine.transport.position, transport_position);
    std::fs::remove_dir_all(library).unwrap();
}

#[test]
fn workspace_registers_two_sound_library_folders_and_removes_one_without_copying_media() {
    use soundcraft_engine::file_access::{AutomationRoots, confine};

    let fixture =
        soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Library-Roots").unwrap().canonicalize().unwrap();
    let home = fixture.join("Home");
    let local = fixture.join("Studio");
    let remote = fixture.join("Field");
    for folder in [&home, &local, &remote] {
        std::fs::create_dir(folder).unwrap();
    }
    let close = local.join("Tone Close.wav");
    let far = remote.join("Tone Far.wav");
    let outside = home.join("Tone Outside.wav");
    for (path, sample) in [(&close, 0.125), (&far, -0.25), (&outside, 0.375)] {
        write_workspace_audio(path, vec![sample; 96]);
    }
    let original = [std::fs::read(&close).unwrap(), std::fs::read(&far).unwrap()];
    let folders = std::cell::RefCell::new(vec![remote.clone(), local.clone()]);
    let services = Services { pick_folder: Some(Box::new(move |_| folders.borrow_mut().pop())), ..Services::default() };
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, services);
    app.ui.workspace_dir = home.to_str().unwrap().into();
    app.run("window.workspace", json!({})).unwrap();
    let project = app.engine.session_arc();
    let scope = AutomationRoots::new(&[&fixture], &[]).unwrap().unwrap();
    confine(Some(&scope), || {
        let mut h = workspace_harness(app);
        h.run_steps(3);
        for _ in 0..2 {
            h.get_by_label("Sound Library").click();
            h.run_steps(3);
            h.get_by_role_and_label(Role::Button, "Add Library Folder…").click_accesskit();
            h.run_steps(3);
        }
        let saved = serde_json::to_value(&h.state().ui).unwrap();
        let reopened: soundcraft_ui_egui::UiState = serde_json::from_value(saved).unwrap();
        assert_eq!(reopened.workspace_library_roots, [local.clone(), remote.clone()].into());
        assert_eq!(h.state().ui.workspace_dir, home.to_str().unwrap());
        h.get_by_label("Sound Library").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::CheckBox, "Search Sound Library").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Space);
        h.run_steps(2);
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        h.get_by_role_and_label(Role::TextInput, "Search library filenames").focus();
        h.run_steps(2);
        h.event(egui::Event::Text("Tone".into()));
        let result = |h: &Harness<'_, SoundApp>, path: &Path| h.query_by_role_and_label(Role::Button, path.to_str().unwrap()).is_some();
        wait_for_workspace(&mut h, |h| result(h, &close) && result(h, &far));
        assert!(!result(&h, &outside));

        h.get_by_label("Sound Library").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, &format!("Remove library folder {}", remote.display())).click_accesskit();
        h.run_steps(3);
        h.key_press(egui::Key::Escape);
        wait_for_workspace(&mut h, |h| result(h, &close) && !result(h, &far));
        assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));
        assert_eq!(h.state().ui.workspace_library_roots, [local.clone()].into());
    });
    assert_eq!(std::fs::read(&close).unwrap(), original[0]);
    assert_eq!(std::fs::read(&far).unwrap(), original[1]);
    for folder in [&home, &local, &remote] {
        assert_eq!(std::fs::read_dir(folder).unwrap().count(), 1);
    }
    std::fs::remove_dir_all(fixture).unwrap();
}

#[test]
fn workspace_edits_the_embedded_broadcast_wave_comment_without_rewriting_other_chunks() {
    use soundcraft_engine::file_access::{AutomationRoots, confine};

    let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Edit-BWF").unwrap().canonicalize().unwrap();
    let file = folder.join("Room.bwf");
    let original_comment = "Room microphone log";
    let other_comment = "External revision";
    let new_comment = "Room microphone, revised";
    let bwf = craft_audio::BwfInfo::default()
        .with_description(original_comment)
        .with_originator("Fixture recorder")
        .with_originator_reference("Room-48k")
        .with_origination("2026-04-02", "15:26:00")
        .with_time_reference(126_000);
    let buffer = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.125; 109], vec![-0.25; 109]] };
    let mut original = craft_audio::encode(&buffer, &craft_audio::EncodeOptions::default().with_bwf(bwf)).unwrap();
    // Add a private odd-sized chunk and a recognizable pad byte to check opaque chunk preservation.
    original.splice(12..12, *b"junk\x03\x00\x00\x00XYZ\x7f");
    let riff_bytes = u32::try_from(original.len() - 8).unwrap();
    original[4..8].copy_from_slice(&riff_bytes.to_le_bytes());
    std::fs::write(&file, &original).unwrap();
    let description_offset = original.windows(4).position(|tag| tag == b"bext").unwrap() + 8;
    let compare = |content: &[u8], comment: &str| {
        let (before, before_pcm) = craft_audio::decode(&original, Some("wav")).unwrap();
        let (after, after_pcm) = craft_audio::decode(content, Some("wav")).unwrap();
        let mut expected_bwf = before.bwf.unwrap();
        expected_bwf.description = comment.into();
        assert_eq!(after.bwf.unwrap(), expected_bwf);
        assert_eq!(after_pcm.channels, before_pcm.channels);
        assert_eq!(after_pcm.sample_rate, before_pcm.sample_rate);
        assert_eq!(&content[..description_offset], &original[..description_offset]);
        assert_eq!(&content[description_offset + 256..], &original[description_offset + 256..]);
    };
    let readonly = AutomationRoots::new(&[&folder], &[]).unwrap().unwrap();
    confine(Some(&readonly), || {
        assert!(soundcraft_engine::Engine::default().execute("workspace.set_file_comment", &json!({"path": file, "comment": new_comment})).is_err());
    });
    assert_eq!(std::fs::read(&file).unwrap(), original);

    let scope = AutomationRoots::new(&[&folder], &[&folder]).unwrap().unwrap();
    confine(Some(&scope), || {
        let mut h = browse_workspace(&folder);
        let project = h.state().engine.session_arc();
        h.get_by_label("🔊 Room.bwf").click_accesskit();
        h.run_steps(3);
        let field_role = Role::MultilineTextInput;
        let field_label = "Embedded file comment";
        let open = |h: &mut Harness<'_, SoundApp>, expected: &str| {
            h.get_by_role_and_label(Role::Button, "Edit File Comment…").click_accesskit();
            wait_for_workspace(h, |h| h.query_by_role_and_label(field_role, field_label).is_some_and(|node| node.accesskit_node().is_focused()));
            assert_eq!(h.get_by_role_and_label(field_role, field_label).value().as_deref(), Some(expected));
        };
        let change = |h: &mut Harness<'_, SoundApp>| {
            h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
            h.event(egui::Event::Text(new_comment.into()));
            h.run_steps(3);
            assert_eq!(h.get_by_role_and_label(field_role, field_label).value().as_deref(), Some(new_comment));
        };
        let cancel = |h: &mut Harness<'_, SoundApp>| {
            h.get_by_role_and_label(Role::Button, "Cancel File Comment").click_accesskit();
            h.run_steps(3);
            assert!(h.query_by_role_and_label(field_role, field_label).is_none());
        };
        open(&mut h, original_comment);
        change(&mut h);
        cancel(&mut h);
        assert_eq!(std::fs::read(&file).unwrap(), original);

        open(&mut h, original_comment);
        change(&mut h);
        soundcraft_engine::Engine::default().execute("workspace.set_file_comment", &json!({"path": file, "comment": other_comment})).unwrap();
        h.get_by_role_and_label(Role::Button, "Save File Comment").click_accesskit();
        let stale = format!("{}: The audio file changed. Open the comment again before editing.", file.display());
        wait_for_workspace(&mut h, |h| h.query_by_label(&stale).is_some());
        compare(&std::fs::read(&file).unwrap(), other_comment);
        cancel(&mut h);

        open(&mut h, other_comment);
        change(&mut h);
        h.get_by_role_and_label(Role::Button, "Save File Comment").click_accesskit();
        wait_for_workspace(&mut h, |h| h.query_by_label("Embedded file comment saved.").is_some());
        compare(&std::fs::read(&file).unwrap(), new_comment);
        assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));
    });
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
    std::fs::remove_dir_all(folder).unwrap();
}
