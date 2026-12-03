use egui::accesskit::Role;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::{ChannelFormat, Clip, FileFormat, Insert, TrackKind};
use soundcraft_time::TimeFormat;
use soundcraft_ui_egui::{Services, SoundApp};

#[test]
fn session_report_exports_two_checked_edit_lists_and_inserts_without_markers() {
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Session-Report").unwrap();
    let file = dir.join("Session Report.txt");
    let destination = file.clone();
    let services = Services {
        pick_save: Some(Box::new(move |purpose, _| {
            assert_eq!(purpose, "file.export_session_text");
            Some(destination.clone())
        })),
        ..Services::default()
    };
    let mut app = SoundApp::new(Engine::default(), None, services);
    let s = app.engine.session_mut();
    let input = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 24_000]] };
    let source = soundcraft_engine::io::add_source(s, "Source tone", input, None, FileFormat::Wav);
    let mut edits = Vec::new();
    for (name, start, plugin) in [("Atlas", 48_000, "compressor"), ("Birch", 96_000, "room_reverb"), ("Cedar", 144_000, "mod_delay")] {
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(name));
        let clip = Clip::audio(s.new_clip_id(), format!("{name} edit"), source, 0, start, 24_000);
        let time = |sample| s.format_position(sample, TimeFormat::MinSecs);
        edits.push(format!("1\t1\t{}\t{}\t{}\t{}\tUnmuted", clip.name, time(start), time(start + 24_000), time(24_000)));
        let track = s.track_mut(track).unwrap();
        track.mixer.inserts[2] = Some(Insert::new(plugin));
        track.playlists[0].clips.push(clip);
    }
    s.edit.selected_tracks.clear();
    app.run("markers.add", json!({"name": "Exclude this marker", "at": 24_000})).unwrap();
    soundcraft_ui_egui::menus::invoke_menu(&mut app, "file.export_session_text", "File > Export > Session Info as Text...");
    assert_eq!(app.dialogs.open_name(), Some("export_session_text"));

    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1400.0, 900.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(3);
    for label in ["Only checked tracks", "Include Atlas", "Include Birch", "Plug-in inventory", "Markers"] {
        h.get_by_role_and_label(Role::CheckBox, label).click();
        h.run_steps(2);
    }
    h.get_by_label("Browse…").click();
    h.run_steps(2);
    h.get_by_label("Export Report").click();
    h.run_steps(2);

    let report = std::fs::read_to_string(&file).unwrap();
    assert!(report.contains("# OF AUDIO TRACKS:\t2"));
    for edit in &edits[..2] {
        assert!(report.lines().any(|line| line == edit), "{report}");
    }
    assert!(report.contains("Atlas\tC\tCompressor/Limiter\tcompressor"));
    assert!(report.contains("Birch\tC\tRoom Reverb\troom_reverb"));
    assert!(!report.contains("Cedar"));
    assert!(!report.contains("mod_delay"));
    assert!(!report.contains("Exclude this marker"));
    assert!(!report.contains("M A R K E R S"));
    std::fs::remove_dir_all(dir).unwrap();
}
