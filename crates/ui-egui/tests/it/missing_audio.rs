use egui::accesskit::Role;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use serde_json::json;
use soundcraft_engine::{Engine, file_access};
use soundcraft_model::SourceId;
use soundcraft_ui_egui::{Services, SoundApp, menus};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

fn write_take(path: &Path, frames: usize, level: f32) {
    let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![level; frames]] };
    let options = craft_audio::EncodeOptions::new(craft_audio::EncodeFormat::Wav).with_bit_depth(craft_audio::BitDepth::Int24);
    std::fs::write(path, craft_audio::encode(&audio, &options).unwrap()).unwrap();
}

struct Project {
    folder: PathBuf,
    session: PathBuf,
    sources: Vec<(SourceId, PathBuf)>,
}

impl Project {
    fn new(takes: &[(&str, usize, f32, bool)]) -> Self {
        let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Missing-Audio").unwrap();
        let session = folder.join("Project").join("Project.scraft");
        let mut engine = Engine::default();
        for (name, frames, level, native) in takes {
            let path = folder.join(name);
            write_take(&path, *frames, *level);
            engine.execute("file.import_audio", &json!({"path": path, "preserve_native": native, "at":0})).unwrap();
        }
        engine.execute("session.save", &json!({"path": session})).unwrap();
        let sources = engine.session().sources.iter().map(|source| (source.id, session.parent().unwrap().join(&source.path))).collect();
        for (name, ..) in takes {
            std::fs::remove_file(folder.join(name)).unwrap();
        }
        Self { folder, session, sources }
    }

    fn move_take(&self, index: usize, folder: &str, name: Option<&str>) -> PathBuf {
        let folder = self.folder.join(folder);
        std::fs::create_dir_all(&folder).unwrap();
        let original = &self.sources[index].1;
        let file = folder.join(name.map_or_else(|| original.file_name().unwrap(), std::ffi::OsStr::new));
        std::fs::rename(original, &file).unwrap();
        file
    }

    fn open(&self, picks: Vec<PathBuf>) -> Harness<'static, SoundApp> {
        let picks = RefCell::new(VecDeque::from(picks));
        let services = Services { pick_folder: Some(Box::new(move |_| picks.borrow_mut().pop_front())), ..Services::default() };
        let mut app = SoundApp::new(Engine::default(), None, services);
        app.run("session.open", json!({"path": self.session})).unwrap();
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1500.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        )
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn find_in_folders(h: &mut Harness<'_, SoundApp>, roots: usize, expected: &str) {
    menus::invoke_menu(h.state_mut(), "file.find_missing_audio", "File > Find Missing Audio…");
    h.run_steps(3);
    h.get_by_label("Find Missing Audio");
    for _ in 0..roots {
        h.get_by_role_and_label(Role::Button, "Choose Folder…").click_accesskit();
        h.run_steps(2);
    }
    h.get_by_role_and_label(Role::Button, "Search Folders").click_accesskit();
    let limit = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while h.query_by_label(expected).is_none() {
        assert!(std::time::Instant::now() < limit, "missing-audio search did not show {expected}");
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

#[test]
fn missing_audio_search_finds_nested_candidates_only_in_chosen_roots_and_reports_unresolved() {
    let project = Project::new(&[("Foley.wav", 4_800, 0.33, true), ("Room.wav", 7_200, 0.21, false), ("Voice.wav", 9_600, 0.55, true)]);
    let first = project.move_take(0, "Left/Subfolder", Some("Renamed Foley.wav"));
    let second = project.move_take(1, "Right/Takes", None);
    let outside = project.move_take(2, "Unchosen", None);
    let roots = vec![project.folder.join("Left"), project.folder.join("Right")];
    let mut h = project.open(roots.clone());
    let snapshot = h.state().engine.session_arc();
    let revision = h.state().engine.revision;
    find_in_folders(&mut h, 2, "2 sources with candidates · 1 unresolved");
    h.get_by_role_and_label(Role::RadioButton, first.to_str().unwrap());
    h.get_by_role_and_label(Role::RadioButton, second.to_str().unwrap());
    h.get_by_label("Unresolved sources");
    h.get_by_role_and_label(Role::Label, "Voice");
    assert!(h.query_by_label(outside.to_str().unwrap()).is_none());
    assert!(h.get_by_label("2 sources with candidates · 1 unresolved").accesskit_node().live() == egui::accesskit::Live::Polite);

    let args = json!({"roots": roots});
    let permitted = file_access::AutomationRoots::new(&[&project.folder], &[]).unwrap().unwrap();
    let report = file_access::confine(Some(&permitted), || h.state_mut().engine.execute("file.find_missing_audio", &args)).unwrap();
    assert_eq!(report["unresolved"], json!([project.sources[2].0]));
    let restricted = file_access::AutomationRoots::new(&[&project.folder.join("Left")], &[]).unwrap().unwrap();
    assert!(file_access::confine(Some(&restricted), || h.state_mut().engine.execute("file.find_missing_audio", &args)).is_err());
    assert!(std::sync::Arc::ptr_eq(&snapshot, &h.state().engine.session_arc()));
    assert_eq!(h.state().engine.revision, revision);
}

#[test]
fn audio_relink_requires_a_selected_approval_and_reopens_with_the_verified_audio() {
    use soundcraft_playback::Player;

    let project = Project::new(&[("Take.wav", 9_600, 0.55, true), ("Other.wav", 4_800, -0.5, true)]);
    let first = project.move_take(0, "Chosen/A", None);
    let duplicate = project.folder.join("Chosen/B").join(first.file_name().unwrap());
    std::fs::create_dir_all(duplicate.parent().unwrap()).unwrap();
    std::fs::copy(&first, &duplicate).unwrap();
    let wrong = project.folder.join("Chosen/C").join(first.file_name().unwrap());
    std::fs::create_dir_all(wrong.parent().unwrap()).unwrap();
    write_take(&wrong, 2_400, -0.6);
    let other = project.move_take(1, "Chosen/Other files", None);
    let original_media = std::fs::read(&duplicate).unwrap();
    let root = project.folder.join("Chosen");
    let mut h = project.open(vec![root.clone(), root.clone()]);
    let snapshot = h.state().engine.session_arc();
    let clips: Vec<_> = snapshot.all_clips().cloned().collect();
    let missing = project.sources[0].0;
    let report = h.state_mut().engine.execute("file.find_missing_audio", &json!({"roots": [root]})).unwrap();
    let exact = report["sources"][0]["candidates"].as_array().unwrap().iter().find(|candidate| candidate["path"] == json!(duplicate)).unwrap();
    let fingerprint = &exact["fingerprint"];
    let invalid = json!({"source": missing, "path": wrong, "fingerprint": fingerprint});
    assert!(h.state_mut().engine.execute("file.confirm_audio_relink", &invalid).is_err());
    assert!(std::sync::Arc::ptr_eq(&snapshot, &h.state().engine.session_arc()));

    find_in_folders(&mut h, 1, "2 sources with candidates · 0 unresolved");
    let wrong_row = h.get_by_role_and_label(Role::RadioButton, wrong.to_str().unwrap());
    assert!(wrong_row.accesskit_node().is_disabled());
    h.get_by_label("Different audio identity · 0.05 s · 48000 Hz · 1 ch");
    assert_eq!(h.query_all_by_label("Saved audio identity matches · 0.20 s · 48000 Hz · 1 ch").count(), 2);
    assert!(h.get_by_role_and_label(Role::Button, "Confirm Selected Audio Link").accesskit_node().is_disabled());
    h.get_by_role_and_label(Role::RadioButton, first.to_str().unwrap()).click_accesskit();
    h.run_steps(2);
    assert!(std::sync::Arc::ptr_eq(&snapshot, &h.state().engine.session_arc()));
    h.get_by_role_and_label(Role::Button, "Cancel").click_accesskit();
    h.run_steps(3);
    assert!(h.query_by_label("Find Missing Audio").is_none());
    assert!(std::sync::Arc::ptr_eq(&snapshot, &h.state().engine.session_arc()));

    find_in_folders(&mut h, 1, "2 sources with candidates · 0 unresolved");
    h.get_by_role_and_label(Role::RadioButton, duplicate.to_str().unwrap()).click_accesskit();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "Confirm Selected Audio Link").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    let session = h.state().engine.session();
    assert_eq!(Path::new(&session.source(missing).unwrap().path), duplicate);
    assert!(session.pool.contains(missing));
    assert!(!session.pool.contains(project.sources[1].0));
    assert!(session.all_clips().eq(clips.iter()));
    h.get_by_role_and_label(Role::RadioButton, other.to_str().unwrap());
    h.state_mut().run("session.save", json!({})).unwrap();
    drop(h);

    let reopened = project.open(Vec::new());
    let session = reopened.state().engine.session();
    assert_eq!(Path::new(&session.source(missing).unwrap().path), duplicate);
    assert!(!session.pool.contains(project.sources[1].0));
    assert_eq!(session.source(project.sources[1].0), snapshot.source(project.sources[1].0));
    assert!(session.all_clips().eq(clips.iter()));
    let (player, mut render) = Player::callback_fixture(reopened.state().engine.session_arc());
    player.play(0, None, None);
    let mut pcm = [0.0_f32; 512];
    render(&mut pcm);
    assert!(pcm[128..].iter().any(|sample| *sample > 0.3));
    assert!(pcm.iter().all(|sample| *sample >= 0.0));
    assert_eq!(std::fs::read(duplicate).unwrap(), original_media);
}
