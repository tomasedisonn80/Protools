use craft_audio::{AudioBuffer, EncodeFormat};
use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};
use soundcraft_ui_egui::{Services, SoundApp};
use std::path::PathBuf;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("soundcraft-clip-export-{name}-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    dir
}

#[test]
fn the_clip_export_dialog_delivers_selected_mono_and_stereo_clips_as_flac() {
    let dir = scratch("format");
    let mut engine = Engine::default();
    let session = engine.session_mut();
    let mut selected = Vec::new();
    for (name, format, frames, levels) in [("Voice", ChannelFormat::Mono, 2400, vec![0.25]), ("Room", ChannelFormat::Stereo, 4800, vec![0.5, -0.5])] {
        let track = session.add_track(TrackKind::Audio, format, Some(name));
        let audio = AudioBuffer { sample_rate: 48_000, channels: levels.iter().map(|&level| vec![level; frames]).collect() };
        let source = soundcraft_engine::io::add_source(session, name, audio, None, FileFormat::Wav);
        let id = session.new_clip_id();
        soundcraft_engine::edit::place_clip(session, track, Clip::audio(id, name, source, 0, 0, frames as i64));
        selected.push(id);
    }
    engine.execute("edit.select", &json!({"clips": selected})).unwrap();
    let folder = dir.clone();
    let services = Services { pick_folder: Some(Box::new(move |_| Some(folder.clone()))), ..Default::default() };
    let mut app = SoundApp::new(engine, None, services);
    assert!(app.dialogs.open_for_command(&app.engine, "file.export_clips"));
    let mut h = Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1400.0, 900.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        app,
    );
    h.run();
    h.get_by_label("Browse…").click();
    h.run();
    h.get_by_label("Format").click();
    h.run();
    h.get_by_label(EncodeFormat::Flac.container().name()).click();
    h.run();
    h.get_by_label("Export").click();
    h.run();
    assert!(h.state().dialogs.open.is_none());

    for (name, frames, channels, levels) in [("Voice", 2400, 1, vec![0.25]), ("Room", 4800, 2, vec![0.5, -0.5])] {
        let bytes = std::fs::read(dir.join(format!("{name}.flac"))).unwrap_or_else(|err| panic!("{err}: {}", h.state().ui.status));
        let (info, audio) = craft_audio::decode(&bytes, Some("flac")).unwrap();
        assert_eq!((info.sample_rate, info.frames, info.channels), (48_000, frames, channels));
        for (channel, level) in audio.channels.iter().zip(levels) {
            assert!((channel[1000] - level).abs() < 1e-6);
        }
    }
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    std::fs::remove_dir_all(dir).unwrap();
}
