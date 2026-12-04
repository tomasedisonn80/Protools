use craft_audio::{AudioBuffer, EncodeFormat, EncodeOptions};
use egui::{accesskit::Role, vec2};
use egui_kittest::{Harness, kittest::Queryable as _};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_mix::MixEngine;
use soundcraft_model::Session;
use soundcraft_ui_egui::{Services, SoundApp};

#[test]
fn mod_delay_eighth_note_repeats_track_a_host_tempo_change() {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-tempo-delay").unwrap();
    let path = root.join("Original impulses.wav");
    let mut impulses = vec![0.0; 288_000];
    impulses[24_000] = 0.8;
    impulses[240_000] = 0.8;
    let original = AudioBuffer { sample_rate: 48_000, channels: vec![impulses] };
    std::fs::write(&path, craft_audio::encode(&original, &EncodeOptions::new(EncodeFormat::Wav)).unwrap()).unwrap();
    let mut engine = Engine::default();
    engine.execute("track.new", &json!({"kind":"audio","format":"mono","name":"Impulse"})).unwrap();
    let track = engine.session().track_by_name("Impulse").unwrap().id;
    engine.execute("file.import_audio", &json!({"track":track,"path":path,"at":0})).unwrap();
    engine.execute("mix.insert", &json!({"track":track,"slot":0,"plugin":"mod_delay","params":{"mix":100,"feedback":30}})).unwrap();
    engine.execute("event.tempo", &json!({"at":0,"bpm":120})).unwrap();
    engine.execute("event.tempo", &json!({"at":96000,"bpm":90})).unwrap();
    let mut app = SoundApp::new(engine, None, Services::default());
    app.ui.plugin_windows.push((track, 0));
    let mut harness =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(6);

    let render = |session: &Session, block: usize| {
        let mut mix = MixEngine::new(48_000.0, block);
        let mut output = vec![vec![0.0; block]; 2];
        let mut left = Vec::new();
        let mut position = 0;
        while position < 280_000 {
            let frames = block.min(280_000 - position);
            mix.render(session, position as i64, frames, &mut output);
            left.extend_from_slice(&output[0][..frames]);
            position += frames;
        }
        left
    };
    let peak = |pcm: &[f32], expected: usize| {
        let neighborhood = &pcm[expected - 8..expected + 9];
        let (index, value) = neighborhood.iter().enumerate().max_by(|(_, a), (_, b)| a.abs().total_cmp(&b.abs())).unwrap();
        assert!((expected - 8 + index).abs_diff(expected) <= 1 && value.abs() > 0.04, "missing repeat at sample {expected}");
    };

    let manual = render(harness.state().engine.session(), 257);
    for at in [36_000, 48_000, 252_000, 264_000] {
        peak(&manual, at);
    }
    assert!(manual[255_980..256_020].iter().all(|sample| sample.abs() < 0.000_1));

    let choose = |harness: &mut Harness<'_, SoundApp>, label: &str, option: &str| {
        harness.get_by_role_and_label(Role::ComboBox, label).click();
        harness.run_steps(2);
        harness.get_by_label(option).click();
        harness.run_steps(2);
    };
    choose(&mut harness, "Delay Time Mode", "Tempo Sync");
    choose(&mut harness, "Delay Subdivision", "1/4");
    choose(&mut harness, "Delay Subdivision", "1/8");

    let saved = root.join("Tempo delay.scraft");
    harness.state_mut().engine.execute("session.save_as", &json!({"path":saved})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path":saved})).unwrap();
    for block in [127, 997] {
        let synced = render(reopened.session(), block);
        for at in [36_000, 48_000, 256_000, 272_000] {
            peak(&synced, at);
        }
        assert!(synced[251_980..252_020].iter().all(|sample| sample.abs() < 0.000_1));
    }
    std::fs::remove_dir_all(root).unwrap();
}
