use craft_audio::{AudioBuffer, BitDepth, BwfInfo, EncodeFormat, EncodeOptions, SampleFormat};
use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::BitDepthSetting;
use soundcraft_ui_egui::{Services, SoundApp};

#[test]
fn import_audio_converts_to_session_depth_preserving_alignment_bwf_and_native_copy() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Import-Depth").unwrap();
    let stamp = 993_157;
    let bwf = BwfInfo::default()
        .with_description("Measured room tone")
        .with_originator("Field Recorder")
        .with_originator_reference("TAKE-541")
        .with_origination("2026-01-15", "11:04:30")
        .with_time_reference(stamp);

    for (source_depth, session_depth, output_depth, preserve) in [
        (BitDepth::Int16, BitDepthSetting::Int24, SampleFormat::Int24, false),
        (BitDepth::Int24, BitDepthSetting::Int16, SampleFormat::Int16, false),
        (BitDepth::Int24, BitDepthSetting::Int16, SampleFormat::Int24, true),
    ] {
        let dir = root.join(format!("{source_depth:?}-{preserve}"));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("Reference.wav");
        let mut samples = vec![-0.75; 31];
        samples.push(0.375);
        samples.extend(vec![2.5 / 32768.0; 4_096]);
        let source = AudioBuffer { sample_rate: 48_000, channels: vec![samples] };
        let input = craft_audio::encode(
            &source,
            &EncodeOptions::new(EncodeFormat::Wav).with_bit_depth(source_depth).with_dither(false).with_bwf(bwf.clone()),
        )
        .unwrap();
        std::fs::write(&path, &input).unwrap();
        let picked = path.clone();
        let services = Services { pick_open_many: Some(Box::new(move |_| vec![picked.clone()])), ..Default::default() };
        let mut engine = Engine::default();
        engine.session_mut().bit_depth = session_depth;
        let mut app = SoundApp::new(engine, None, services);
        assert!(app.dialogs.open_for_command(&app.engine, "file.import_audio"));
        let mut h: Harness<'_, SoundApp> =
            Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1560.0, 1000.0)).build_ui_state(
                |ui, app: &mut SoundApp| {
                    app.logic(&ui.ctx().clone());
                    app.ui(ui);
                },
                app,
            );
        h.run();
        h.get_by_label(if preserve { "Preserve original WAV or AIFF" } else { "Convert to session bit depth" }).click();
        h.run();
        h.get_by_label("Browse…").click();
        h.run_steps(2);
        h.get_by_label("OK").click();
        h.run_steps(2);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while h.state().imports.busy() {
            assert!(std::time::Instant::now() < deadline, "{}", h.state().ui.status);
            std::thread::sleep(std::time::Duration::from_millis(1));
            h.step();
        }
        let app = h.state_mut();
        let source = app.engine.session().sources.first().unwrap_or_else(|| panic!("{}", app.ui.status));
        let source_id = source.id;
        let live = app.engine.session().pool.get(source_id).unwrap().buffer.channels.clone();
        let clip = app.engine.session().tracks.iter().find_map(|track| track.clips().first()).unwrap();
        let clip_id = clip.id;
        assert_eq!((clip.start, clip.source_offset(), clip.length), (0, 0, 4_128));
        let project = dir.join("Collected.scraft");
        app.run("session.save_as", json!({"path": project})).unwrap();
        let managed = &app.engine.session().source(source_id).unwrap().path;
        let saved = std::fs::read(dir.join(managed)).unwrap();
        let (info, decoded) = craft_audio::decode(&saved, None).unwrap();
        assert_eq!((info.sample_rate, info.frames, info.channels, info.sample_format), (48_000, 4_128, 1, output_depth));
        assert_eq!(info.bwf.as_ref(), Some(&bwf));
        assert_eq!(decoded.channels, live);
        assert!((live[0][31] - 0.375).abs() <= 1.0 / 32768.0);
        assert!(live[0][..31].iter().all(|sample| *sample < -0.74));
        let (_, original) = craft_audio::decode(&input, None).unwrap();
        match output_depth {
            SampleFormat::Int16 => assert!(live[0][32..].windows(2).any(|pair| pair[0] != pair[1])),
            _ => assert_eq!(live, original.channels),
        }
        if preserve {
            assert_eq!(saved, input);
        }
        app.run("session.open", json!({"path": project})).unwrap();
        let reopened = app.engine.session();
        assert_eq!(reopened.source(source_id).unwrap().time_reference, stamp);
        let clip = reopened.find_clip(clip_id).unwrap().1;
        assert_eq!((clip.start, clip.source_offset(), clip.length), (0, 0, 4_128));
        assert_eq!(reopened.pool.get(source_id).unwrap().buffer.channels, live);
        assert_eq!(std::fs::read(&path).unwrap(), input);
    }
    std::fs::remove_dir_all(root).unwrap();
}
