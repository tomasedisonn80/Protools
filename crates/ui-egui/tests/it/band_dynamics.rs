use craft_audio::AudioBuffer;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_mix::{MixEngine, render_range};
use soundcraft_model::{ChannelFormat, Clip, FileFormat, Route, Session, Source, SourceAudio, SourceId, TrackId, TrackKind, plugin_aux};
use soundcraft_time::{Range, SampleRate};
use soundcraft_ui_egui::{Services, SoundApp};
use std::{f32::consts::TAU, sync::Arc};

const FRAMES: i64 = 24_000;
const LOW: f32 = 100.0;
const HIGH: f32 = 6000.0;
const RANGE: Range = Range { start: 0, end: FRAMES };
const METER_BLOCK: usize = 128;
const METER_AT: usize = (FRAMES as usize / METER_BLOCK - 1) * METER_BLOCK;

fn tone(frequency: f32, sample: usize) -> (f32, f32) {
    (frequency * sample as f32 * TAU / 48_000.0).sin_cos()
}

fn amplitude(signal: &[f32], frequency: f32) -> f32 {
    let signal = &signal[12_000..];
    let (sin, cos) = signal.iter().enumerate().fold((0.0, 0.0), |(sin, cos), (index, sample)| {
        let (s, c) = tone(frequency, index);
        (sin + sample * s, cos + sample * c)
    });
    2.0 * sin.hypot(cos) / signal.len() as f32
}

fn fixture(low: f32, high: f32) -> (Session, TrackId) {
    let mut session = Session::new("Band tests", SampleRate::HZ_48000);
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Original two-tone audio"));
    let input: Vec<_> = (0..FRAMES as usize).map(|sample| low * tone(LOW, sample).0 + high * tone(HIGH, sample).0).collect();
    let source = SourceId(1);
    session.sources.push(Source {
        id: source,
        name: "Original tones".into(),
        path: "Original tones.wav".into(),
        channels: 2,
        frames: FRAMES as u64,
        sample_rate: 48_000,
        format: FileFormat::Wav,
        time_reference: 0,
        unsaved: true,
    });
    session.pool.insert(source, Arc::new(SourceAudio::new(AudioBuffer { sample_rate: 48_000, channels: vec![input.clone(), input] })));
    let clip = Clip::audio(session.new_clip_id(), "Original tones", source, 0, 0, FRAMES);
    session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
    (session, track)
}

fn windows(ui: &mut egui::Ui, app: &mut SoundApp) {
    app.logic(&ui.ctx().clone());
    app.ui(ui);
}

#[test]
fn multiband_insert_editor_exposes_independent_settings_and_the_mix_uses_them() {
    let (session, track) = fixture(0.025, 0.7);
    let mut app = SoundApp::new(Engine::new(session), None, Services::default());
    app.run("mix.insert", json!({"track": track, "slot": 0, "plugin": "multiband_compressor"})).unwrap();
    app.ui.plugin_windows.push((track, 0));
    let mut harness = Harness::builder()
        .with_context_setup(soundcraft_ui_egui::framework::install_headless)
        .with_size(egui::vec2(1200.0, 880.0))
        .build_ui_state(windows, app);
    harness.run_steps(4);
    for control in ["Low Crossover", "High Crossover", "Low Threshold", "Mid Threshold", "High Threshold", "Low Ratio", "Mid Ratio", "High Ratio"] {
        harness.get_by_label(control);
    }
    let app = harness.state_mut();
    let original = render_range(app.engine.session(), RANGE, 256);
    app.run("mix.insert_param", json!({"track": track, "slot": 0, "param": "high_threshold", "value": -24.0})).unwrap();
    let effected = render_range(app.engine.session(), RANGE, 256);
    assert!(amplitude(&effected[0], HIGH) < amplitude(&original[0], HIGH) * 0.35);
    assert!((amplitude(&effected[0], LOW) - amplitude(&original[0], LOW)).abs() < 0.001);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(render_range(app.engine.session(), RANGE, 256), original);
}

fn last_meters(session: &Session, tracks: [TrackId; 2]) -> [f32; 2] {
    let mut mixer = MixEngine::new(48_000.0, METER_BLOCK);
    mixer.sync(session);
    let mut block = vec![vec![0.0; METER_BLOCK]; 2];
    for pos in (0..=METER_AT).step_by(METER_BLOCK) {
        mixer.render(session, pos as i64, METER_BLOCK, &mut block);
    }
    tracks.map(|track| mixer.meters[&track].peak[0])
}

#[test]
fn band_splitter_routes_in_the_native_editor_and_meters_independent_aux_returns() {
    let (mut session, producer) = fixture(0.25, 0.2);
    let low = session.add_track(TrackKind::Aux, ChannelFormat::Stereo, Some("Low Aux"));
    let high = session.add_track(TrackKind::Aux, ChannelFormat::Stereo, Some("High Aux"));
    let low_bus = session.add_bus("Dedicated Low Input", ChannelFormat::Stereo);
    let high_bus = session.add_bus("Dedicated High Input", ChannelFormat::Stereo);
    let mono_bus = session.add_bus("Incompatible Mono Input", ChannelFormat::Mono);
    let low_print = session.add_bus("Low Measurement", ChannelFormat::Stereo);
    let high_print = session.add_bus("High Measurement", ChannelFormat::Stereo);
    for (track, input, output) in [(low, low_bus, low_print), (high, high_bus, high_print)] {
        let mixer = &mut session.track_mut(track).unwrap().mixer;
        mixer.input = Route::Bus(input);
        mixer.output = Route::Bus(output);
    }

    let mut app = SoundApp::new(Engine::new(session), None, Services::default());
    app.run("mix.insert", json!({"track": producer, "slot": 0, "plugin": "band_splitter"})).unwrap();
    let main = render_range(app.engine.session(), RANGE, 128);
    assert!((amplitude(&main[0], LOW) - 0.25).abs() < 0.001);
    assert!((amplitude(&main[0], HIGH) - 0.2).abs() < 0.001);
    assert!(app.run("mix.plugin_aux_output", json!({"track": producer, "slot": 0, "port": 0, "bus": mono_bus})).is_err());
    assert!(plugin_aux::routes(&app.engine.session().edit).next().is_none());
    app.run("mix.insert_param", json!({"track": producer, "slot": 0, "param": "main_output", "value": 0})).unwrap();
    app.ui.plugin_windows.push((producer, 0));
    let mut harness = Harness::builder()
        .with_context_setup(soundcraft_ui_egui::framework::install_headless)
        .with_size(egui::vec2(1200.0, 880.0))
        .build_ui_state(windows, app);
    harness.run_steps(4);
    for (band, bus) in [("Low Band", "Dedicated Low Input"), ("High Band", "Dedicated High Input")] {
        if harness.query_by_label(band).is_none() {
            harness.get_by_label("Plugin Auxiliary Outputs").click();
            harness.run_steps(2);
        }
        harness.get_by_label(band).click();
        harness.run_steps(2);
        harness.get_by_label(bus).click();
        harness.run_steps(2);
    }

    let app = harness.state_mut();
    let s = app.engine.session();
    let assigned: Vec<_> = plugin_aux::routes(&s.edit).map(|route| (route.port, route.bus)).collect();
    assert_eq!(assigned.len(), 2);
    assert!(assigned.contains(&(0, low_bus)) && assigned.contains(&(1, high_bus)));
    let low_before = soundcraft_mix::render_bus(s, low_print, RANGE, 128);
    let high_before = soundcraft_mix::render_bus(s, high_print, RANGE, 128);
    assert!((amplitude(&low_before[0], LOW) - 0.25).abs() < 0.001);
    assert!(amplitude(&low_before[0], HIGH) < 0.001);
    assert!((amplitude(&high_before[0], HIGH) - 0.2).abs() < 0.001);
    assert!(amplitude(&high_before[0], LOW) < 0.001);
    assert!(render_range(s, RANGE, 128)[0].iter().all(|sample| *sample == 0.0));
    let meters = last_meters(s, [low, high]);
    // A discrete sample meter can read below the interpolated sinusoid amplitude.
    let expected_peaks =
        [&low_before[0], &high_before[0]].map(|audio| audio[METER_AT..METER_AT + METER_BLOCK].iter().map(|sample| sample.abs()).fold(0.0, f32::max));
    for (meter, peak) in meters.into_iter().zip(expected_peaks) {
        assert!(meter > 0.15 && (meter - peak).abs() < 1e-6, "{meter} vs {peak}");
    }

    app.run("mix.volume", json!({"track": low, "db": -12.0})).unwrap();
    let s = app.engine.session();
    let quieter = soundcraft_mix::render_bus(s, low_print, RANGE, 128);
    let next = last_meters(s, [low, high]);
    let gain = 10.0_f32.powf(-12.0 / 20.0);
    assert!((amplitude(&quieter[0], LOW) - 0.25 * gain).abs() < 0.001);
    assert_eq!(soundcraft_mix::render_bus(s, high_print, RANGE, 128), high_before);
    assert!((next[0] - meters[0] * gain).abs() < 0.001 && next[1] == meters[1], "{next:?}");

    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(soundcraft_mix::render_bus(app.engine.session(), low_print, RANGE, 128), low_before);

    let directory = std::env::temp_dir().join(format!(
        "soundcraft-band-splitter-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir(&directory).unwrap();
    let path = directory.join("Bands.scraft");
    app.run("session.save_as", json!({"path": path})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path": path})).unwrap();
    for (bus, expected) in [(low_print, low_before), (high_print, high_before)] {
        let reopened = soundcraft_mix::render_bus(reopened.session(), bus, RANGE, 128);
        assert!(reopened[0].iter().zip(&expected[0]).all(|(a, b)| (a - b).abs() < 1e-6));
    }
    std::fs::remove_dir_all(directory).unwrap();
}
