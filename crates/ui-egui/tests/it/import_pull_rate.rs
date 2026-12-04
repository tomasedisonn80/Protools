use craft_audio::{AudioBuffer, BitDepth, BwfInfo, EncodeFormat, EncodeOptions};
use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_ui_egui::{Services, SoundApp};

#[test]
fn import_reinterprets_pull_rate_audio_without_resampling_any_frames() {
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Pull-Rate").unwrap();
    let input = dir.join("Production.wav");
    let mut signal = vec![0.125; 48_048];
    signal[1001] = 0.75;
    signal[48_047] = -0.625;
    let audio = AudioBuffer { sample_rate: 48_048, channels: vec![signal.clone()] };
    let bwf = BwfInfo::default()
        .with_description("Original production recording")
        .with_originator("Synthetic field recorder")
        .with_time_reference(4_804_800);
    let original =
        craft_audio::encode(&audio, &EncodeOptions::new(EncodeFormat::Wav).with_bit_depth(BitDepth::Float32).with_bwf(bwf.clone())).unwrap();
    std::fs::write(&input, &original).unwrap();
    let picked = input.clone();
    let services = Services { pick_open_many: Some(Box::new(move |_| vec![picked.clone()])), ..Default::default() };
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1560.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            SoundApp::new(Engine::default(), None, services),
        );
    for reinterpret in [false, true] {
        let app = h.state_mut();
        assert!(app.dialogs.open_for_command(&app.engine, "file.import_audio"));
        h.run();
        if reinterpret {
            h.get_by_label("Interpret at session sample rate").click();
            h.run();
        }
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
    }
    let app = h.state_mut();
    let doc = dir.join("Collected.scraft");
    app.run("session.save_as", json!({"path": doc})).unwrap();
    app.run("session.open", json!({"path": doc})).unwrap();
    let session = app.engine.session();
    let [resampled, interpreted] = session.sources.as_slice() else { panic!("{}", app.ui.status) };
    assert_eq!((resampled.frames, interpreted.frames), (48_000, 48_048));
    assert_eq!(session.tracks[1].clips()[0].length, 48_048);
    for source in [resampled, interpreted] {
        let data = std::fs::read(dir.join(&source.path)).unwrap();
        let (info, pcm) = craft_audio::decode(&data, Some("wav")).unwrap();
        assert_eq!((info.sample_rate, info.frames), (48_000, source.frames));
        if source.id == interpreted.id {
            assert_eq!(info.bwf, Some(bwf.clone().with_time_reference(4_800_000)));
            assert_eq!(pcm.channels[0], signal);
            assert_eq!(session.pool.get(source.id).unwrap().buffer.channels[0], signal);
        }
    }
    assert_eq!(std::fs::read(input).unwrap(), original);
    std::fs::remove_dir_all(dir).unwrap();
}
