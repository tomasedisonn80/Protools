use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_ui_egui::{Services, SoundApp, preferences::PreferencesPage};

#[test]
fn wav_import_preference_changes_the_managed_broadcast_header_without_changing_audio() {
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Import-BWF").unwrap();
    let normal = dir.join("Plain.wav");
    let turned_on = dir.join("Broadcast.wav");
    let samples = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.0, -0.75, 0.125], vec![0.625, 0.25, -0.5]] };
    let input = craft_audio::encode(
        &samples,
        &craft_audio::EncodeOptions::new(craft_audio::EncodeFormat::Wav).with_bit_depth(craft_audio::BitDepth::Int24).with_dither(false),
    )
    .unwrap();
    std::fs::write(&normal, &input).unwrap();
    std::fs::write(&turned_on, &input).unwrap();
    let picked = std::cell::RefCell::new(std::collections::VecDeque::from([normal.clone(), turned_on.clone()]));
    let services = Services { pick_open_many: Some(Box::new(move |_| picked.borrow_mut().pop_front().into_iter().collect())), ..Default::default() };
    let app = SoundApp::new(Engine::default(), None, services);
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1560.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    let import = |h: &mut Harness<'_, SoundApp>| {
        let app = h.state_mut();
        assert!(app.dialogs.open_for_command(&app.engine, "file.import_audio"));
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
        h.run();
    };
    import(&mut h);
    let app = h.state_mut();
    app.ui.preferences_page = PreferencesPage::Processing;
    app.run("setup.preferences", json!({"value": true})).unwrap();
    h.run();
    h.get_by_label("Convert Imported WAV Files to Broadcast Wave").click();
    h.run();
    h.get_by_label("OK").click();
    h.run();
    assert!(h.state().ui.convert_imported_wav_to_bwf);
    import(&mut h);

    let file = dir.join("Collected.scraft");
    h.state_mut().run("session.save_as", json!({"path": file})).unwrap();
    for (name, converted) in [("Plain", false), ("Broadcast", true)] {
        let source = h.state().engine.session().sources.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("{}", h.state().ui.status));
        let bytes = std::fs::read(dir.join(&source.path)).unwrap();
        let (meta, pcm) = craft_audio::decode(&bytes, Some("wav")).unwrap();
        assert_eq!((meta.frames, meta.channels, meta.sample_rate), (3, 2, 48_000));
        assert_eq!(pcm.channels, samples.channels);
        if converted {
            let bext = meta.bwf.unwrap();
            assert_eq!((bext.time_reference, bext.originator.as_str()), (0, "SoundCraft"));
        } else {
            assert!(meta.bwf.is_none());
        }
    }
    assert_eq!(std::fs::read(normal).unwrap(), input);
    assert_eq!(std::fs::read(turned_on).unwrap(), input);
    std::fs::remove_dir_all(dir).unwrap();
}
