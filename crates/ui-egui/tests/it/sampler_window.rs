//! The Sampler's instrument window: audio dropped on it loads the sample (by path on the
//! desktop, by bytes in the browser), and built-in instruments show their parameters.

use craft_audio::{AudioBuffer, BitDepth, EncodeOptions};
use egui::{DroppedFile, Event, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use soundcraft_model::TrackId;
use soundcraft_ui_egui::{Services, SoundApp};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug)]
struct Dropped {
    path: PathBuf,
    bytes: Vec<u8>,
}

impl DroppedFile for Dropped {
    fn path(&self) -> &Path {
        &self.path
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        Ok(self.bytes.clone())
    }
}

fn wav(secs: f32) -> Vec<u8> {
    let n = (48_000.0 * secs) as usize;
    let one: Vec<f32> = (0..n).map(|i| 0.4 * (std::f32::consts::TAU * 220.0 * i as f32 / 48_000.0).sin()).collect();
    let buf = AudioBuffer { sample_rate: 48_000, channels: vec![one; 2] };
    let opts = EncodeOptions::new(craft_audio::EncodeFormat::Wav).with_bit_depth(BitDepth::Int16);
    craft_audio::encode(&buf, &opts).unwrap()
}

/// Feed one harness frame through the raw-input hook before stepping, so dropped files and scripted input are
/// handled.
fn step(h: &mut Harness<'_, SoundApp>) {
    let mut raw = std::mem::take(h.input_mut());
    let ctx = h.ctx.clone();
    h.state_mut().raw_input_hook(&ctx, &mut raw);
    *h.input_mut() = raw;
    h.step();
}

/// A demo app with the Keys sampler window open and six settled frames, plus that track's id.
fn harness() -> (Harness<'static, SoundApp>, TrackId) {
    let engine = soundcraft_engine::demo::demo_engine();
    let keys = engine.session().tracks.iter().find(|t| t.name == "Keys").unwrap().id;
    (sampler_harness(engine, keys), keys)
}

fn sampler_harness(engine: soundcraft_engine::Engine, keys: TrackId) -> Harness<'static, SoundApp> {
    let mut app = SoundApp::new(engine, None, Services::default());
    app.ui.plugin_windows.push((keys, soundcraft_mix::INSTRUMENT_SLOT));
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
    for _ in 0..6 {
        step(&mut h);
    }
    h
}

fn instrument(h: &Harness<'_, SoundApp>, t: TrackId) -> soundcraft_model::Insert {
    h.state().engine.session().track(t).unwrap().instrument.clone().unwrap()
}

/// Drops `file` with the pointer at the centre of the Keys sampler window.
fn drop_on_window(h: &mut Harness<'_, SoundApp>, keys: TrackId, file: Dropped) {
    let r = h.state().sample_drop_targets.iter().rev().find(|(_, t)| *t == keys).map(|(r, _)| *r).expect("the sampler window is a drop target");
    h.state_mut().synthetic.push(Event::PointerMoved(r.center()));
    for _ in 0..3 {
        step(h);
    }
    h.input_mut().dropped_files.push(Arc::new(file));
    step(h);
    for _ in 0..3 {
        step(h);
    }
}

#[test]
fn built_in_instruments_show_their_parameters() {
    let (h, keys) = harness();
    assert_eq!(instrument(&h, keys).plugin, "subtractive_synth");
    let _ = h.get_by_label("Cutoff");
}

#[test]
fn dropping_audio_with_a_path_loads_the_sampler() {
    let dir = std::env::temp_dir().join(format!("sc-sampler-window-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("pluck.wav");
    std::fs::write(&path, wav(0.5)).unwrap();
    let (mut h, keys) = harness();
    drop_on_window(&mut h, keys, Dropped { path: path.clone(), bytes: Vec::new() });
    let ins = instrument(&h, keys);
    assert_eq!(ins.plugin, "sampler");
    let src = h.state().engine.session().source(ins.sample.unwrap()).cloned().unwrap();
    assert_eq!(src.name, "pluck");
    assert_eq!(src.frames, 24_000);
    assert!(h.state().engine.session().pool.get(src.id).is_some());
    assert!(h.state().ui.status.contains("loaded into the sampler"), "{}", h.state().ui.status);
    // The window now shows the sample strip and the sampler's own parameters.
    let _ = h.get_by_label("Load Sample…");
    let _ = h.get_by_label("Root Note");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn dropping_audio_without_a_path_reads_its_bytes() {
    let (mut h, keys) = harness();
    drop_on_window(&mut h, keys, Dropped { path: PathBuf::from("web drop.wav"), bytes: wav(0.25) });
    // Nothing loads until the shell has read the bytes (asynchronously, in the browser).
    assert_eq!(instrument(&h, keys).plugin, "subtractive_synth");
    let reads = h.state_mut().take_sample_reads();
    assert_eq!(reads.len(), 1);
    assert_eq!(reads[0].track, keys);
    for r in &reads {
        let bytes = r.file.bytes();
        h.state_mut().load_sample_bytes(r, bytes);
    }
    let ins = instrument(&h, keys);
    assert_eq!(ins.plugin, "sampler");
    assert_eq!(h.state().engine.session().source(ins.sample.unwrap()).map(|s| s.name.as_str()), Some("web drop"));
    assert_eq!(h.state().engine.undo_label(), Some("Load Sampler Sample"));
    // Unreadable bytes leave the track alone and say why.
    let before = h.state().engine.session().sources.len();
    h.state_mut().load_sample_bytes(&reads[0], Err("permission denied".into()));
    assert!(h.state().ui.status.contains("permission denied"));
    assert_eq!(h.state().engine.session().sources.len(), before);
}

/// A non-audio drop goes to the shell exactly once and does not change the instrument or queue a sample read.
#[test]
fn non_audio_drops_are_left_to_the_shell() {
    let (mut h, keys) = harness();
    drop_on_window(&mut h, keys, Dropped { path: PathBuf::from("/tmp/song.scraft"), bytes: Vec::new() });
    assert_eq!(instrument(&h, keys).plugin, "subtractive_synth");
    assert!(h.state_mut().take_sample_reads().is_empty());
    let host = h.state_mut().take_dropped_files();
    assert_eq!(host.len(), 1, "a session drop is handed to the shell once");
    assert!(host.first().is_some_and(|f| f.path().ends_with("song.scraft")));
    assert!(h.state_mut().take_dropped_files().is_empty(), "later steps do not replay it");
}

#[test]
fn a_built_in_instruments_menu_opens_its_parameters() {
    let engine = soundcraft_engine::demo::demo_engine();
    let keys = engine.session().tracks.iter().find(|t| t.name == "Keys").unwrap().id;
    let app = SoundApp::new(engine, None, Services::default());
    let mut h = Harness::builder()
        .with_size(vec2(400.0, 400.0))
        .build_ui_state(move |ui, app: &mut SoundApp| soundcraft_ui_egui::mix_window::instrument_menu(app, ui, keys), app);
    h.step();
    assert!(h.state().ui.plugin_windows.is_empty());
    h.get_by_label("Edit Parameters…").click();
    h.step();
    assert_eq!(h.state().ui.plugin_windows, vec![(keys, soundcraft_mix::INSTRUMENT_SLOT)]);
}

#[test]
fn desktop_audio_drop_aligns_the_clip_tail_to_the_edit_cursor() {
    use serde_json::json;
    use soundcraft_ui_egui::{dialogs, framework, menus};

    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-drop-tail").unwrap();
    let path = root.join("Pickup.wav");
    std::fs::write(&path, wav(0.5)).unwrap();
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    app.run("edit.select", json!({"start": 96_000})).unwrap();
    menus::invoke_menu(&mut app, "options.align_audio_import_tail", "Options > Align Imported Audio Tail to Edit Cursor");
    let mut h = Harness::builder().with_context_setup(framework::install_headless).with_size(vec2(1000.0, 700.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(ui.ctx());
            for file in app.take_dropped_files() {
                dialogs::open_path(app, file.path());
            }
            app.ui(ui);
        },
        app,
    );
    for _ in 0..6 {
        step(&mut h);
    }
    h.input_mut().dropped_files.push(Arc::new(Dropped { path: path.clone(), bytes: Vec::new() }));
    for _ in 0..400 {
        step(&mut h);
        if !h.state().engine.session().tracks.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    let session = h.state().engine.session();
    assert_eq!(session.tracks.len(), 1, "{:?}", h.state().ui.status);
    let clip = &session.tracks[0].clips()[0];
    assert_eq!((clip.start, clip.end(), clip.length, clip.stretch), (72_000, 96_000, 24_000, 1.0));
    assert_eq!(session.edit.selection.start, 96_000);
    let source = session.source(clip.source().unwrap()).unwrap();
    assert_eq!(source.frames, 24_000);

    let rejected = h.state_mut().engine.execute("file.import_audio", &json!({"path": path, "at": 12_000}));
    assert!(rejected.unwrap_err().to_string().contains("before the session"));
    assert_eq!(h.state().engine.session().sources.len(), 1);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn sampler_end_control_omits_the_one_shot_tail_and_keeps_its_loop_points() {
    use egui::accesskit::Role;
    use serde_json::json;
    let (mut h, keys) = harness();
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-sampler-end").unwrap();
    let path = dir.join("Two Part Hit.wav");
    let fixture = AudioBuffer { sample_rate: 48_000, channels: vec![[vec![0.25; 2_400], vec![-0.75; 2_400]].concat()] };
    let options = EncodeOptions::new(craft_audio::EncodeFormat::Wav).with_bit_depth(BitDepth::Int16);
    std::fs::write(&path, craft_audio::encode(&fixture, &options).unwrap()).unwrap();
    drop_on_window(&mut h, keys, Dropped { path, bytes: Vec::new() });
    h.state_mut().engine.session_mut().track_mut(keys).unwrap().playlist_mut().unwrap().clips.clear();
    for (param, value) in [("play_mode", 1.0), ("loop_start", 10.0), ("loop_end", 90.0)] {
        h.state_mut().run("mix.instrument_param", json!({"track": keys.0, "param": param, "value": value})).unwrap();
    }
    let clip = h.state_mut().run("midi.new_clip", json!({"track":keys.0,"start":0,"end":12000})).unwrap()["clip"].clone();
    h.state_mut().run("midi.note_add", json!({"clip":clip,"pitch":60,"start_ticks":0,"length_ticks":480,"velocity":127})).unwrap();
    h.run_steps(3);
    let range = soundcraft_time::Range::new(0, 8_000);
    let baseline = soundcraft_mix::render_track_pre_fader(h.state().engine.session(), keys, range);
    assert!(baseline[0][3_000] < -0.2);

    let control = h.get_by_role_and_label(Role::Slider, "Sample End");
    control.scroll_to_me();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Slider, "Sample End").set_value_accesskit(50.0);
    h.run_steps(3);
    let settings = instrument(&h, keys);
    assert_eq!(settings.params.get("end"), Some(&50.0));
    assert_eq!(settings.params.get("loop_start"), Some(&10.0));
    assert_eq!(settings.params.get("loop_end"), Some(&90.0));
    let session = h.state().engine.session();
    let processed = soundcraft_mix::render_track_pre_fader(session, keys, range);
    assert!(processed[0][300] > 0.05);
    assert!(processed[0][2_400..].iter().all(|&sample| sample.abs() < 1e-6));
    assert!(session.pool.get(settings.sample.unwrap()).unwrap().buffer.channels[0][3_000] < -0.7);
    let (bytes, _) = soundcraft_engine::io::session_bundle(session).unwrap();
    let mut engine = soundcraft_engine::Engine::default();
    soundcraft_engine::io::open_session_bytes(&mut engine, "Trimmed Hit.scraftz", &bytes).unwrap();
    assert_eq!(rendered(&engine, keys, range), processed);
    std::fs::remove_dir_all(dir).unwrap();
}

fn rendered(engine: &soundcraft_engine::Engine, track: TrackId, range: soundcraft_time::Range) -> Vec<Vec<f32>> {
    soundcraft_mix::render_track_pre_fader(engine.session(), track, range)
}

#[test]
fn drum_pad_solo_in_the_instrument_window_preserves_existing_mute_settings() {
    use egui::accesskit::Role;
    use serde_json::json;
    use soundcraft_time::{Range, TICKS_PER_QUARTER};

    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    app.run("track.new", json!({"kind":"instrument","name":"Original Drum Kit"})).unwrap();
    let track = app.engine.session().track_by_name("Original Drum Kit").unwrap().id;
    app.run("mix.instrument", json!({"track":track.0,"plugin":"drum_synth"})).unwrap();
    let clip = app.run("midi.new_clip", json!({"track":track.0,"start":0,"end":96_000})).unwrap()["clip"].clone();
    app.run("midi.note_add", json!({"clip":clip,"pitch":36,"velocity":127,"start_ticks":0,"length_ticks":120})).unwrap();
    app.run("midi.note_add", json!({"clip":clip,"pitch":38,"velocity":127,"start_ticks":TICKS_PER_QUARTER * 2,"length_ticks":120})).unwrap();
    app.ui.plugin_windows.push((track, soundcraft_mix::INSTRUMENT_SLOT));
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(5);
    h.get_by_label("Drum Pads").click();
    h.run_steps(2);

    let render = |h: &Harness<'_, SoundApp>| soundcraft_mix::render_track_pre_fader(h.state().engine.session(), track, Range::new(0, 54_000));
    let peak = |block: &[f32]| block.iter().map(|sample| sample.abs()).fold(0.0f32, f32::max);
    let all = render(&h);
    assert!(peak(&all[0][..4_000]) > 0.05);
    assert!(peak(&all[0][48_000..]) > 0.05);
    h.get_by_role_and_label(Role::CheckBox, "Mute Snare").click();
    h.run_steps(2);
    let muted = render(&h);
    assert_eq!(&muted[0][..4_000], &all[0][..4_000]);
    assert!(peak(&muted[0][48_000..]) < 0.001);
    h.get_by_role_and_label(Role::CheckBox, "Solo Snare").click();
    h.run_steps(2);
    let isolated = render(&h);
    assert_eq!(peak(&isolated[0][..48_000]), 0.0);
    assert!(peak(&isolated[0][48_000..]) > 0.05);
    h.get_by_role_and_label(Role::CheckBox, "Solo Snare").click();
    h.run_steps(2);
    assert_eq!(render(&h), muted);
    assert_eq!(instrument(&h, track).params.get("pad_mute"), Some(&2.0));
    assert_eq!(instrument(&h, track).params.get("pad_solo"), Some(&0.0));
}

#[test]
fn sampler_macro_recalls_two_authored_ranges_and_drives_their_parameters() {
    use egui::accesskit::Role;
    use serde_json::json;
    use soundcraft_mix::{LiveMidi, MixEngine};

    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-sampler-macro").unwrap();
    let sample = root.join("Original tone.wav");
    std::fs::write(&sample, wav(0.5)).unwrap();
    let mut engine = soundcraft_engine::Engine::default();
    engine.execute("track.new", &json!({"kind":"instrument","format":"stereo","name":"Macro"})).unwrap();
    let keys = engine.session().track_by_name("Macro").unwrap().id;
    engine.execute("mix.sampler_load", &json!({"track":keys,"path":sample})).unwrap();
    let mut h = sampler_harness(engine, keys);
    h.get_by_label("Sampler Macro").click();
    h.run_steps(2);
    for (name, start, end) in [("Attack", 16.0, 256.0), ("Level", -24.0, 0.0)] {
        h.get_by_role_and_label(Role::Button, "Add Macro Destination").click();
        h.run_steps(2);
        h.get_by_role_and_label(Role::Button, name).click();
        h.run_steps(2);
        h.get_by_role_and_label(Role::SpinButton, &format!("At 0% for {name}")).set_value_accesskit(start);
        h.run_steps(2);
        h.get_by_role_and_label(Role::SpinButton, &format!("At 100% for {name}")).set_value_accesskit(end);
        h.run_steps(2);
    }
    h.get_by_role_and_label(Role::SpinButton, "Macro Position (%)").set_value_accesskit(50.0);
    h.run_steps(2);
    let snapshot = instrument(&h, keys);
    assert!((snapshot.params["attack"] - 64.0).abs() < 0.000_1);
    assert!((snapshot.params["level"] + 12.0).abs() < 0.000_1);

    let path = root.join("Macro.scraft");
    h.state_mut().engine.execute("session.save_as", &json!({"path":path})).unwrap();
    h.state_mut().engine.execute("session.open", &json!({"path":path})).unwrap();
    h.state_mut().engine.execute("mix.record_arm", &json!({"track":keys,"value":true})).unwrap();
    h.run_steps(2);
    assert_eq!(instrument(&h, keys).params, snapshot.params);

    let amplitude = |session: &soundcraft_model::Session| {
        let mut mix = MixEngine::new(48_000.0, 1024);
        mix.monitor_only = true;
        mix.midi.push(LiveMidi { offset: 0, port: 0, status: 0x90, data1: 60, data2: 127 });
        let mut output = vec![vec![0.0; 1024]; 2];
        for block in 0..12 {
            mix.render(session, block * 1024, 1024, &mut output);
            mix.midi.clear();
        }
        output[0].iter().map(|sample| sample.abs()).fold(0.0, f32::max)
    };
    let quieter = amplitude(h.state().engine.session());
    h.get_by_role_and_label(Role::SpinButton, "Macro Position (%)").set_value_accesskit(75.0);
    h.run_steps(2);
    let edited = instrument(&h, keys);
    assert!((edited.params["attack"] - 128.0).abs() < 0.000_2);
    assert!((edited.params["level"] + 6.0).abs() < 0.000_1);
    let louder = amplitude(h.state().engine.session());
    assert!(quieter > 0.01 && (louder / quieter - 10.0f32.powf(6.0 / 20.0)).abs() < 0.001, "PCM peaks {quieter} and {louder}");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn sampler_legato_glides_without_restarting_the_envelope_or_sample_cursor() {
    use egui::accesskit::Role;
    use serde_json::json;
    use soundcraft_mix::{LiveMidi, MixEngine};

    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-sampler-legato").unwrap();
    let sample = root.join("Original glide probe.wav");
    let tone: Vec<_> = (0..96_000).map(|frame| 0.45 * (std::f32::consts::TAU * 220.0 * frame as f32 / 48_000.0).sin()).collect();
    // The initial right-channel accent detects cursor restarts. The later level change identifies
    // continuous motion through the sample while the left channel independently measures pitch.
    let cursor: Vec<_> = (0..96_000)
        .map(|frame| {
            if frame < 1_600 {
                0.75
            } else if frame < 27_000 {
                0.38
            } else {
                0.50
            }
        })
        .collect();
    let wave = AudioBuffer { sample_rate: 48_000, channels: vec![tone, cursor] };
    let opts = EncodeOptions::new(craft_audio::EncodeFormat::Wav).with_bit_depth(BitDepth::Int16);
    std::fs::write(&sample, craft_audio::encode(&wave, &opts).unwrap()).unwrap();

    let mut engine = soundcraft_engine::Engine::default();
    engine.execute("track.new", &json!({"kind":"instrument","format":"stereo","name":"Glide"})).unwrap();
    let keys = engine.session().track_by_name("Glide").unwrap().id;
    engine.execute("mix.sampler_load", &json!({"track":keys,"path":sample,"params":{"attack":16,"release":40}})).unwrap();
    engine.execute("mix.record_arm", &json!({"track":keys,"value":true})).unwrap();
    let mut h = sampler_harness(engine, keys);

    let render = |session: &soundcraft_model::Session, block: usize| {
        let events = [(0, 0x90, 60), (12_000, 0x90, 72), (24_000, 0x80, 72), (36_000, 0x80, 60)];
        let mut mix = MixEngine::new(48_000.0, block);
        mix.monitor_only = true;
        let mut buffer = vec![vec![0.0; block]; 2];
        let mut pcm = [Vec::new(), Vec::new()];
        let mut position = 0;
        while position < 40_000 {
            let count = block.min(40_000 - position);
            for (frame, status, note) in events {
                if (position..position + count).contains(&frame) {
                    mix.midi.push(LiveMidi { offset: (frame - position) as u32, port: 0, status, data1: note, data2: 127 });
                }
            }
            mix.render(session, position as i64, count, &mut buffer);
            mix.midi.clear();
            for (channel, audio) in pcm.iter_mut().zip(&buffer) {
                channel.extend_from_slice(&audio[..count]);
            }
            position += count;
        }
        pcm
    };
    let baseline = render(h.state().engine.session(), 997);
    h.get_by_role_and_label(Role::ComboBox, "Play Mode").scroll_to_me();
    h.run_steps(6);
    h.get_by_role_and_label(Role::ComboBox, "Play Mode").click();
    h.run_steps(2);
    h.get_by_label("Legato Glide").click();
    h.run_steps(2);

    let frequency = |samples: &[f32]| {
        let crossings: Vec<_> = samples
            .windows(2)
            .enumerate()
            .filter_map(|(frame, pair)| {
                let (a, b) = (pair[0], pair[1]);
                (a <= 0.0 && b > 0.0).then(|| frame as f32 - a / (b - a))
            })
            .collect();
        48_000.0 * (crossings.len() - 1) as f32 / (crossings.last().unwrap() - crossings.first().unwrap())
    };
    for block in [127, 997] {
        let [tone, cursor] = render(h.state().engine.session(), block);
        assert!((frequency(&tone[8_000..11_000]) - 220.0).abs() < 1.0);
        let early = frequency(&tone[13_000..14_400]);
        let late = frequency(&tone[15_100..16_400]);
        assert!((250.0..330.0).contains(&early) && (350.0..430.0).contains(&late));
        assert!((frequency(&tone[17_500..20_000]) - 440.0).abs() < 1.0);
        assert!((frequency(&tone[30_000..34_000]) - 220.0).abs() < 1.0);
        let before = cursor[11_990];
        assert!(before > 0.2 && cursor[12_000..12_600].iter().all(|value| (value - before).abs() < 0.000_1));
        assert!(baseline[1][12_500] > 1.4 * cursor[12_500]);
        assert!(cursor[22_000] > 1.2 * before);
        assert!(cursor[24_000..24_300].iter().all(|value| (value - cursor[23_990]).abs() < 0.000_1));
        assert!(tone[39_900..].iter().all(|sample| sample.abs() < 0.001));
    }
    std::fs::remove_dir_all(root).unwrap();
}
