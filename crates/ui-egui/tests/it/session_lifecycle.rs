use egui::accesskit::Role;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::BitDepthSetting;
use soundcraft_ui_egui::{Services, SoundApp, UiState, menus};
use std::path::PathBuf;

struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("soundcraft-session-{label}-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn harness(ui: UiState) -> Harness<'static, SoundApp> {
    let mut app = SoundApp::new(Engine::default(), None, Services::default());
    app.ui = ui;
    Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1600.0, 1000.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        app,
    )
}

fn click(h: &mut Harness<'_, SoundApp>, label: &str) {
    h.get_by_label(label).click();
    h.run_steps(4);
}

fn type_text(h: &mut Harness<'_, SoundApp>, label: &str, text: &str) {
    let role = if label.contains("one per line") { Role::MultilineTextInput } else { Role::TextInput };
    h.get_by_role_and_label(role, label).focus();
    h.run_steps(2);
    h.event(egui::Event::Paste(text.into()));
    h.run_steps(2);
}

fn new_session(h: &mut Harness<'_, SoundApp>) {
    menus::invoke_menu(h.state_mut(), "session.new", "File > New...");
    h.run_steps(4);
}

#[test]
fn bounce_dialog_recalls_a_default_subfolder_from_the_moved_session() {
    let scratch = Scratch::new("move-bounce-session");
    let original = scratch.0.join("Original");
    let moved = scratch.0.join("Moved");
    let path = original.join("Song.scraft");
    let mut h = harness(UiState::default());
    h.state_mut().run("session.save_as", json!({"path": path})).unwrap();
    menus::invoke_menu(h.state_mut(), "file.bounce_mix", "File > Bounce Mix...");
    h.run_steps(4);
    click(&mut h, "Default Project Folder");
    type_text(&mut h, "Folder relative to the session", "Review Bounces");
    click(&mut h, "Set Default Folder");
    click(&mut h, "Cancel");
    h.state_mut().run("session.save", json!({})).unwrap();

    std::fs::rename(original, &moved).unwrap();
    h.state_mut().run("session.open", json!({"path": moved.join("Song.scraft")})).unwrap();
    menus::invoke_menu(h.state_mut(), "file.bounce_mix", "File > Bounce Mix...");
    h.run_steps(4);
    click(&mut h, "Bounce");
    h.run_steps(4);
    assert!(moved.join("Review Bounces/Song Bounce.wav").is_file());
}

#[test]
fn missing_plugin_report_opens_with_the_session_and_exports_from_the_dialog() {
    use soundcraft_model::{ChannelFormat, Insert, TrackKind};

    let scratch = Scratch::new("missing-plugin-dialog");
    let path = scratch.0.join("Opening.scraft");
    let mut source = Engine::default();
    let session = source.session_mut();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Dialogue"));
    session.track_mut(track).unwrap().mixer.inserts[1] = Some(Insert::new("fixture_dialog_missing_plugin"));
    source.execute("session.save_as", &json!({"path": path})).unwrap();

    let mut h = harness(UiState::default());
    h.state_mut().run("session.open", json!({"path": path})).unwrap();
    h.run_steps(4);
    assert_eq!(h.state().dialogs.open_name(), Some("missing_plugins"));
    h.get_by_label("fixture_dialog_missing_plugin");
    click(&mut h, "Export Report");
    let output = scratch.0.join("Opening Missing Plugins.json");
    let bytes = std::fs::read(output).unwrap();
    let report: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(report["missing_plugins"][0]["track_name"], "Dialogue");
    assert_eq!(report["missing_plugins"][0]["slot"], "B");
}

#[test]
fn new_session_depth_survives_saving_and_reopening() {
    let scratch = Scratch::new("depths");
    let mut h = harness(UiState::default());
    for (label, depth) in [("16-bit", BitDepthSetting::Int16), ("24-bit", BitDepthSetting::Int24), ("32-bit float", BitDepthSetting::Float32)] {
        new_session(&mut h);
        if depth != BitDepthSetting::Int24 {
            h.get_by_role_and_label(Role::ComboBox, "Bit Depth").click();
            h.run_steps(4);
            click(&mut h, label);
        }
        click(&mut h, "Create");
        let path = scratch.0.join(format!("{label}.scraft"));
        h.state_mut().run("session.save_as", json!({"path": path})).unwrap();
        h.state_mut().run("session.open", json!({"path": path})).unwrap();
        assert_eq!(h.state().engine.session().bit_depth, depth);
    }
}

#[test]
fn saved_projects_use_selected_roots_and_keep_managed_media_there() {
    let scratch = Scratch::new("locations");
    let roots = [scratch.0.join("one"), scratch.0.join("two")];
    let mut h = harness(UiState::default());
    for root in &roots {
        std::fs::create_dir(root).unwrap();
        new_session(&mut h);
        type_text(&mut h, "Project folder location", root.to_str().unwrap());
        click(&mut h, "Create");
        let expected = root.join("Untitled/Untitled.scraft");
        assert_eq!(h.state().engine.path.as_deref(), expected.to_str());
        let app = h.state_mut();
        let source = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 240]] };
        soundcraft_engine::io::add_source(app.engine.session_mut(), "Test input", source, None, soundcraft_model::FileFormat::Wav);
        app.run("session.save", json!({})).unwrap();
        let managed = &app.engine.session().sources[0].path;
        assert!(expected.parent().unwrap().join(managed).is_file());
    }

    let prefs: UiState = serde_json::from_value(serde_json::to_value(&h.state().ui).unwrap()).unwrap();
    assert_eq!(prefs.session_locations, [roots[1].to_str().unwrap(), roots[0].to_str().unwrap()]);
    let before = h.state().engine.path.clone();
    new_session(&mut h);
    h.get_by_role_and_label(Role::ComboBox, "Saved locations").click();
    h.run_steps(4);
    click(&mut h, roots[0].to_str().unwrap());
    click(&mut h, "Cancel");
    assert_eq!(h.state().engine.path, before);
}

#[test]
fn metadata_inspector_updates_tempo_and_preserves_credits_across_save_as() {
    let scratch = Scratch::new("metadata");
    let mut h = harness(UiState { show_metadata: true, ..Default::default() });
    h.run_steps(4);
    h.get_by_label("120 BPM");
    h.state_mut().run("event.tempo", json!({"at": 48_000, "bpm": 96})).unwrap();
    h.state_mut().run("event.tempo", json!({"at": 96_000, "bpm": 132})).unwrap();
    h.run_steps(4);
    h.get_by_label("96–132 BPM");
    h.state_mut().run("edit.undo", json!({})).unwrap();
    h.run_steps(4);
    h.get_by_label("96–120 BPM");

    click(&mut h, "Edit Session Metadata");
    type_text(&mut h, "Session title", "Session title example");
    type_text(&mut h, "Artists (one per line)", "Synth duo\nGuest quartet");
    type_text(&mut h, "Contributors (one per line)", "Session engineer");
    type_text(&mut h, "Recording location", "Room A");
    click(&mut h, "Apply");
    let first = scratch.0.join("Original.scraft");
    let second = scratch.0.join("Renamed.scraft");
    let app = h.state_mut();
    app.run("session.save_as", json!({"path": first})).unwrap();
    app.run("session.open", json!({"path": first})).unwrap();
    app.run("session.save_as", json!({"path": second})).unwrap();
    app.run("session.open", json!({"path": second})).unwrap();
    let info = app.run("file.get_info", json!({})).unwrap();
    assert_eq!(info["name"], "Renamed");
    assert_eq!(
        info["credits"],
        json!({"title":"Session title example", "artists":["Synth duo","Guest quartet"], "contributors":["Session engineer"], "recording_location":"Room A"})
    );
}

#[test]
fn removing_one_recent_survives_loading_saved_preferences() {
    let scratch = Scratch::new("recents");
    let paths = [scratch.0.join("First.scraft"), scratch.0.join("Second.scraft")];
    let mut h = harness(UiState::default());
    for path in &paths {
        Engine::default().execute("session.save_as", &json!({"path": path})).unwrap();
        h.state_mut().run("session.open", json!({"path": path})).unwrap();
    }
    h.run_steps(4);
    assert!(h.state_mut().take_recent_changed());
    click(&mut h, "File");
    click(&mut h, "Open Recent");
    let folder = scratch.0.file_name().unwrap().to_str().unwrap();
    click(&mut h, &format!("Remove First  —  {folder} from recent sessions"));
    assert!(h.state_mut().take_recent_changed());

    let prefs: UiState = serde_json::from_value(serde_json::to_value(&h.state().ui).unwrap()).unwrap();
    let mut reopened = harness(prefs);
    assert_eq!(reopened.state().ui.recent_sessions, [paths[1].to_str().unwrap()]);
    reopened.state_mut().run("session.open", json!({"path": paths[0]})).unwrap();
    assert_eq!(reopened.state().engine.session().name, "First");
}

#[test]
fn automatic_click_preference_applies_to_new_sessions_only() {
    let scratch = Scratch::new("auto-click");
    let old_project = scratch.0.join("Original.scraft");
    Engine::default().execute("session.save_as", &json!({"path": old_project})).unwrap();

    let mut h =
        harness(UiState { show_preferences: true, preferences_page: soundcraft_ui_egui::preferences::PreferencesPage::Midi, ..Default::default() });
    h.run_steps(4);
    h.get_by_role_and_label(Role::CheckBox, "Create a click track in new sessions").click();
    h.run_steps(4);
    assert!(!h.state().ui.auto_click_track, "the preference remains staged until accepted");
    click(&mut h, "OK");

    let prefs: UiState = serde_json::from_value(serde_json::to_value(&h.state().ui).unwrap()).unwrap();
    let mut h = harness(prefs);
    for name in ["One", "Two"] {
        h.state_mut().run("session.new", json!({"name": name, "location": scratch.0})).unwrap();
        let path = h.state().engine.path.clone();
        h.state_mut().run("session.open", json!({"path": path})).unwrap();
        let session = h.state().engine.session();
        let route = soundcraft_model::metronome::routed_track(session).unwrap();
        let track = session.track(route).unwrap();
        assert_eq!(track.name, "Click");
        assert_eq!(track.mixer.output, soundcraft_model::Route::Main);
        assert_eq!(session.tracks.len(), 1);
    }

    let app = h.state_mut();
    app.run("session.open", json!({"path": old_project})).unwrap();
    assert!(app.engine.session().tracks.is_empty());
    assert!(!app.engine.is_dirty());
    app.run("ui.auto_click_track", json!({"value": false})).unwrap();
    app.run("session.new", json!({})).unwrap();
    assert!(app.engine.session().tracks.is_empty());
    app.run("track.create_click", json!({})).unwrap();
    assert_eq!(app.engine.session().tracks.len(), 1);
    assert!(app.engine.session().edit.click);
}

#[test]
fn saved_template_creates_independent_projects_with_routing_and_groups() {
    let scratch = Scratch::new("instantiate-template");
    let path = scratch.0.join("Studio.scraft");
    let mut engine = Engine::default();
    engine.execute("session.new", &json!({"sample_rate": 96_000, "bit_depth": 16})).unwrap();
    engine.execute("track.new", &json!({"name": "Drums"})).unwrap();
    engine.execute("track.new", &json!({"name": "Bass"})).unwrap();
    engine.execute("mix.new_bus", &json!({"name": "Band"})).unwrap();
    engine.execute("track.output", &json!({"tracks": ["Drums", "Bass"], "output": "Band"})).unwrap();
    engine.execute("track.group", &json!({"name": "Rhythm", "tracks": ["Drums", "Bass"]})).unwrap();
    engine.execute("session.save_template", &json!({"path": path})).unwrap();
    let template = std::fs::read(&path).unwrap();

    let mut h = harness(UiState::default());
    let mut projects = Vec::new();
    for name in ["One", "Two"] {
        new_session(&mut h);
        type_text(&mut h, "Template file (optional)", path.to_str().unwrap());
        type_text(&mut h, "Project folder location", scratch.0.to_str().unwrap());
        if let Some(soundcraft_ui_egui::dialogs::Dialog::NewSession { name: draft, .. }) = &mut h.state_mut().dialogs.open {
            *draft = name.into();
        }
        h.run_steps(2);
        click(&mut h, "Create");
        let session = h.state().engine.session();
        assert_eq!(session.sample_rate.hz(), 96_000);
        assert_eq!(session.bit_depth, BitDepthSetting::Int16);
        assert_eq!(session.groups[0].name, "Rhythm");
        assert_eq!(session.groups[0].members.len(), 2);
        for track in &session.tracks {
            assert!(track.clips().is_empty());
            assert_eq!(track.mixer.output, soundcraft_model::Route::Bus(session.busses[0].id));
        }
        projects.push(h.state().engine.path.clone().unwrap());
    }
    let app = h.state_mut();
    app.run("track.new", json!({"name": "Added to second project"})).unwrap();
    assert!(app.run("session.save_as", json!({"path": path})).is_err());
    assert!(app.run("session.save_as", json!({"path": projects[0]})).is_err());
    app.run("session.save", json!({})).unwrap();
    app.run("session.open", json!({"path": projects[0]})).unwrap();
    assert_eq!(app.engine.session().tracks.len(), 2);
    assert_eq!(std::fs::read(path).unwrap(), template);
}

#[test]
fn saved_templates_remain_browsable_in_their_categories_after_preferences_reload() {
    let scratch = Scratch::new("template-categories");
    let mut h = harness(UiState::default());
    for (category, template, track) in [("Recording", "Solo recording", "Vocal"), ("Mixing", "Stereo mix", "Keys")] {
        h.state_mut().run("session.new", json!({})).unwrap();
        h.state_mut().run("track.new", json!({"name": track})).unwrap();
        menus::invoke_menu(h.state_mut(), "session.save_template", "File > Save As Template...");
        h.run_steps(4);
        let path = scratch.0.join(format!("{template}.scraft"));
        if let Some(soundcraft_ui_egui::dialogs::Dialog::SaveSessionTemplate { path: draft, .. }) = &mut h.state_mut().dialogs.open {
            *draft = path.to_str().unwrap().into();
        }
        h.run_steps(2);
        type_text(&mut h, "Category (optional)", category);
        click(&mut h, "OK");
        assert!(path.is_file());
    }

    let prefs: UiState = serde_json::from_value(serde_json::to_value(&h.state().ui).unwrap()).unwrap();
    let mut h = harness(prefs);
    for (category, template, not_in_category, track) in
        [("Recording", "Solo recording", "Stereo mix", "Vocal"), ("Mixing", "Stereo mix", "Solo recording", "Keys")]
    {
        new_session(&mut h);
        h.get_by_role_and_label(Role::ComboBox, "Template category").click();
        h.run_steps(4);
        click(&mut h, category);
        h.get_by_role_and_label(Role::ComboBox, "Saved templates").click();
        h.run_steps(4);
        assert!(h.query_by_label(not_in_category).is_none());
        click(&mut h, template);
        click(&mut h, "Create");
        assert!(h.state().engine.session().track_by_name(track).is_some());
    }
}
