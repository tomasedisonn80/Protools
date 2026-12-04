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

fn browse_export_folder(engine: Engine, dir: PathBuf) -> Harness<'static, SoundApp> {
    let folder = dir;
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
    h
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
    let mut h = browse_export_folder(engine, dir.clone());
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

#[test]
fn the_clip_export_dialog_converts_to_44100_without_changing_duration_pitch_or_source() {
    let dir = scratch("rate");
    let mut engine = Engine::default();
    let session = engine.session_mut();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Reference tone"));
    let frames = 24_000;
    let signal = (0..frames).map(|i| (std::f64::consts::TAU * 440.0 * f64::from(i) / 48_000.0).sin() as f32 * 0.4).collect();
    let audio = AudioBuffer { sample_rate: 48_000, channels: vec![signal] };
    let source = soundcraft_engine::io::add_source(session, "Reference tone", audio, None, FileFormat::Wav);
    let id = session.new_clip_id();
    soundcraft_engine::edit::place_clip(session, track, Clip::audio(id, "Reference tone", source, 0, 0, i64::from(frames)));
    engine.execute("edit.select", &json!({"clips": [id]})).unwrap();
    let original = engine.session_arc();
    let mut h = browse_export_folder(engine, dir.clone());
    h.get_by_label("Sample Rate").click();
    h.run();
    h.get_by_label("44100 Hz").click();
    h.run();
    h.get_by_label("Export").click();
    h.run();
    assert!(h.state().dialogs.open.is_none());

    let bytes = std::fs::read(dir.join("Reference tone.wav")).unwrap_or_else(|err| panic!("{err}: {}", h.state().ui.status));
    let (info, audio) = craft_audio::decode(&bytes, Some("wav")).unwrap();
    assert_eq!((info.sample_rate, info.frames, info.channels), (44_100, 22_050, 1));
    let crossings: Vec<_> =
        audio.channels[0].windows(2).enumerate().filter_map(|(frame, pair)| (pair[0] <= 0.0 && pair[1] > 0.0).then_some(frame)).collect();
    let period = (crossings.last().unwrap() - crossings[0]) as f64 / (crossings.len() - 1) as f64;
    let pitch = f64::from(info.sample_rate) / period;
    assert!((pitch - 440.0).abs() < 0.2, "decoded pitch {pitch} Hz");
    assert!(std::sync::Arc::ptr_eq(&original, &h.state().engine.session_arc()));
    assert_eq!(h.state().engine.session().find_clip(id).unwrap().1.length, i64::from(frames));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn clip_export_selects_pcm_precision_and_dithers_only_integer_reductions() {
    let root = scratch("precision");
    let source_offset = 111;
    let frames = 4_096;
    let mut signal = vec![-0.75; source_offset];
    signal.extend((0..frames).map(|frame| match frame {
        0 => 0.375,
        1..2048 => 2.5 / 32768.0,
        _ => -2.5 / 8388608.0,
    }));
    signal.push(0.75);
    for (label, dither, depth) in [
        ("16-bit", false, craft_audio::SampleFormat::Int16),
        ("16-bit", true, craft_audio::SampleFormat::Int16),
        ("24-bit", false, craft_audio::SampleFormat::Int24),
        ("24-bit", true, craft_audio::SampleFormat::Int24),
        ("32-bit float", false, craft_audio::SampleFormat::Float32),
    ] {
        let dir = root.join(format!("{label}-{dither}"));
        std::fs::create_dir(&dir).unwrap();
        let mut engine = Engine::default();
        let session = engine.session_mut();
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
        let audio = AudioBuffer { sample_rate: 48_000, channels: vec![signal.clone()] };
        let source = soundcraft_engine::io::add_source(session, "Precision", audio, None, FileFormat::Wav);
        let id = session.new_clip_id();
        soundcraft_engine::edit::place_clip(session, track, Clip::audio(id, "Precision", source, source_offset as i64, 909, frames as i64));
        engine.execute("edit.select", &json!({"clips": [id]})).unwrap();
        let original = engine.session_arc();
        let mut h = browse_export_folder(engine, dir.clone());
        if dither || depth == craft_audio::SampleFormat::Float32 {
            h.get_by_label("Dither (TPDF)").click();
            h.run();
        }
        if depth != craft_audio::SampleFormat::Int24 {
            h.get_by_label("Bit depth").click();
            h.run();
            h.get_by_label(label).click();
            h.run();
        }
        h.get_by_label("Export").click();
        h.run();
        let bytes = std::fs::read(dir.join("Precision.wav")).unwrap_or_else(|err| panic!("{err}: {}", h.state().ui.status));
        let (info, audio) = craft_audio::decode(&bytes, None).unwrap();
        assert_eq!((info.sample_rate, info.frames, info.channels, info.sample_format), (48_000, frames as u64, 1, depth));
        let output = &audio.channels[0];
        assert!((output[0] - 0.375).abs() < 1.0 / 32768.0);
        let plateau = match depth {
            craft_audio::SampleFormat::Int16 => &output[1..2048],
            craft_audio::SampleFormat::Int24 => &output[2048..],
            _ => {
                assert_eq!(output.as_slice(), &signal[source_offset..source_offset + frames]);
                &[]
            }
        };
        assert_eq!(plateau.windows(2).any(|pair| pair[0] != pair[1]), dither);
        assert!(std::sync::Arc::ptr_eq(&original, &h.state().engine.session_arc()));
    }
    std::fs::remove_dir_all(root).unwrap();
}
