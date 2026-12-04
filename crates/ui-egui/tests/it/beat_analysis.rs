use egui::{accesskit::Role, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::{Value, json};
use soundcraft_engine::Engine;
use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};
use soundcraft_ui_egui::{Services, SoundApp};

fn audio_analysis_harness(audio: Vec<f32>) -> Harness<'static, SoundApp> {
    let length = audio.len() as i64;
    let mut app = SoundApp::new(Engine::default(), None, Services::default());
    let session = app.engine.session_mut();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Analysis fixture"));
    let source = soundcraft_engine::io::add_source(
        session,
        "Generated hits",
        craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![audio] },
        None,
        FileFormat::Wav,
    );
    let clip = Clip::audio(session.new_clip_id(), "Generated hits", source, 0, 0, length);
    session.track_mut(track).unwrap().playlists[0].clips.push(clip);
    app.run("edit.select", json!({"tracks": [track.0], "start": 0, "end": length})).unwrap();
    app.run("window.beat_detective", json!({"value": true})).unwrap();
    let mut harness =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1120.0, 840.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(4);
    harness
}

fn sine_burst(audio: &mut [f32], at: usize, frequency: f32) {
    for (index, sample) in audio[at..][..4_800].iter_mut().enumerate() {
        let phase = index as f32 * frequency * std::f32::consts::TAU / 48_000.0;
        let ramp = |shape: f32| (1.0 - (shape.clamp(0.0, 1.0) * std::f32::consts::PI).cos()) * 0.5;
        let rise = ramp(index as f32 / 240.0);
        let fall = ramp((4_800 - index) as f32 / 2_400.0);
        *sample = phase.sin() * rise * fall * 0.85;
    }
}

fn analyze(harness: &mut Harness<'_, SoundApp>) -> Value {
    harness.get_by_label("Analyze").click();
    harness.run_steps(2);
    serde_json::from_str(&harness.state().ops.beat_result).unwrap()
}

#[test]
fn beat_analysis_frequency_emphasis_separates_bass_and_treble_attacks() {
    let hits = [(9_600, 130.0), (24_000, 6_000.0), (38_400, 130.0), (52_800, 6_000.0)];
    let mut audio = vec![0.0; 64_000];
    for (at, frequency) in hits {
        sine_burst(&mut audio, at, frequency);
    }
    let mut harness = audio_analysis_harness(audio);
    let project = harness.state().engine.session_arc();
    let assert_hits = |report: Value, expected: &[i64]| {
        let actual = report["beats"].as_array().unwrap();
        assert_eq!(actual.len(), expected.len(), "{report}");
        for (detected, &target) in actual.iter().zip(expected) {
            assert!(detected.as_i64().unwrap().abs_diff(target) <= 480, "{report}, expected {target}");
        }
    };
    assert_hits(analyze(&mut harness), &[9_600, 24_000, 38_400, 52_800]);
    for (selection, expected) in [("Low Frequencies", [9_600, 38_400]), ("High Frequencies", [24_000, 52_800])] {
        harness.get_by_role_and_label(Role::ComboBox, "Frequency Emphasis").click();
        harness.run_steps(2);
        harness.get_by_label(selection).click();
        harness.run_steps(2);
        assert_hits(analyze(&mut harness), &expected);
    }
    assert!(std::sync::Arc::ptr_eq(&harness.state().engine.session_arc(), &project));
}
