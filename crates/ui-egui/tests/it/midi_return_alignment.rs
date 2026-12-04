use std::sync::Arc;

use craft_audio::{AudioBuffer, EncodeFormat, EncodeOptions};
use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable as _};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::{ClipContent, Session, TrackId};
use soundcraft_playback::{Player, midi::MidiInputs};
use soundcraft_ui_egui::{Services, SoundApp};

const BLOCK: usize = 240;
const HIT: i64 = 1_200;

fn pulse(path: &std::path::Path, at: usize, frames: usize) {
    let mut pcm = vec![0.0; frames];
    pcm[at..at + 12].fill(0.7);
    let audio = AudioBuffer { sample_rate: 48_000, channels: vec![pcm] };
    std::fs::write(path, craft_audio::encode(&audio, &EncodeOptions::new(EncodeFormat::Wav)).unwrap()).unwrap();
}

fn captured_onset(session: &Session, track: TrackId) -> (i64, i64) {
    let clip = &session.track(track).unwrap().clips()[0];
    let ClipContent::Audio { source, offset: source_in } = clip.content else { panic!("expected audio take") };
    let audio = &session.pool.get(source).unwrap().buffer.channels[0];
    let index = audio[source_in as usize..][..clip.length as usize].iter().position(|sample| sample.abs() > 0.1).unwrap();
    (clip.start + index as i64, source_in)
}

fn record_pair(aligned: bool) -> (i64, (i64, i64), (i64, i64)) {
    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-midi-return-alignment").unwrap();
    let kick = root.join("Original pad pulse.wav");
    let independent = root.join("Original unrelated pulse.wav");
    pulse(&kick, 0, 48);
    pulse(&independent, HIT as usize, 3_600);

    let mut engine = Engine::default();
    engine.execute("session.save_as", &json!({"path": root.join("Paired capture.scraft")})).unwrap();
    let mut make = |name, kind| {
        engine.execute("track.new", &json!({"name":name,"kind":kind,"format":"stereo"})).unwrap();
        engine.session().track_by_name(name).unwrap().id
    };
    let instrument = make("Pulse instrument", "instrument");
    let unrelated = make("Unrelated audio source", "audio");
    let returned = make("Instrument return take", "audio");
    let other_take = make("Unrelated take", "audio");
    for bus in ["Instrument return", "Unrelated audio"] {
        engine.execute("mix.new_bus", &json!({"name":bus,"format":"stereo"})).unwrap();
    }
    for (track, bus) in [(instrument, "Instrument return"), (unrelated, "Unrelated audio")] {
        engine.execute("track.output", &json!({"track":track,"output":bus})).unwrap();
    }
    for (track, bus) in [(returned, "Instrument return"), (other_take, "Unrelated audio")] {
        engine.execute("track.input", &json!({"track":track,"input":bus})).unwrap();
    }
    engine.execute("mix.instrument", &json!({"track":instrument,"plugin":"drum_synth"})).unwrap();
    engine.execute("mix.drum_pad_load", &json!({"track":instrument,"note":36,"path":kick})).unwrap();
    engine.execute("mix.insert", &json!({"track":instrument,"slot":0,"plugin":"compressor","params":{"lookahead":10.0,"ratio":1.0}})).unwrap();
    engine.execute("file.import_audio", &json!({"track":unrelated,"path":independent,"at":0})).unwrap();
    for track in [instrument, returned, other_take] {
        engine.execute("mix.record_arm", &json!({"track":track,"value":true})).unwrap();
    }
    engine.execute("options.midi_live_mode", &json!({"value":aligned})).unwrap();

    let (player, mut callback) = Player::callback_fixture(engine.session_arc());
    let midi = MidiInputs::with_port_names(vec![], vec!["Original MIDI sender".into()]);
    let feed = Arc::clone(midi.feed());
    let port = feed.ports().assign("Original MIDI sender");
    feed.set_clock(10_000);
    player.set_midi(Arc::clone(&feed));
    let mut app = SoundApp::new(engine, Some(player), Services::default());
    app.midi_inputs = Some(midi);
    app.ui.show_transport = true;
    let mut harness =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1400.0, 900.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(4);
    harness.get_by_label("transport.record").click();
    harness.run_steps(3);
    assert!(harness.state().engine.transport.recording, "{}", harness.state().ui.status);

    let mut block = [0.0; 2 * BLOCK];
    for index in 0..15 {
        feed.set_clock(10_000 + index * 5_000);
        match index {
            5 => feed.receive(port, &[0x90, 36, 127]),
            9 => feed.receive(port, &[0x80, 36, 0]),
            _ => {}
        }
        callback(&mut block);
    }
    harness.state_mut().run("transport.stop", json!({})).unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for _ in 0..64 {
                callback(&mut block);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        });
        harness.run_steps(3);
    });
    let session = harness.state().engine.session();
    let clip = &session.track(instrument).unwrap().clips()[0];
    let ClipContent::Midi { sequence } = &clip.content else { panic!("expected MIDI take") };
    let start_tick = session.tempo.samples_to_ticks(clip.start, session.sample_rate);
    let midi = session.tempo.tick_to_samples(start_tick + sequence.notes[0].start, session.sample_rate);
    let result = (midi, captured_onset(session, returned), captured_onset(session, other_take));
    let mut replay = session.clone();
    for track in &mut replay.tracks {
        track.mixer.record_arm = false;
        track.mixer.input_monitor = false;
    }
    replay.track_mut(other_take).unwrap().mixer.mute = true;
    let bus = replay.busses.iter().find(|bus| bus.name == "Instrument return").unwrap().id;
    let span = soundcraft_time::Range::new(0, 3_000);
    let instrument_pcm = soundcraft_mix::render_bus(&replay, bus, span, 257);
    let return_pcm = soundcraft_mix::render_range(&replay, span, 257);
    let onset = |audio: &[Vec<f32>]| audio[0].iter().position(|sample| sample.abs() > 0.1).unwrap() as i64;
    assert_eq!(onset(&instrument_pcm), midi);
    assert_eq!(onset(&return_pcm), result.1.0);

    std::fs::remove_dir_all(root).unwrap();
    result
}

#[test]
fn midi_live_mode_aligns_a_delayed_instrument_return_without_moving_an_unrelated_take() {
    let (raw_midi, raw_return, raw_other) = record_pair(false);
    let (midi, aligned_return, other) = record_pair(true);
    assert_eq!(raw_midi, HIT);
    assert_eq!(midi, raw_midi);
    assert_eq!(raw_return, (HIT + 720, 0));
    assert_eq!(aligned_return, (HIT, 720));
    assert_eq!(other, raw_other);
    assert_eq!(other.1, 0);
}
