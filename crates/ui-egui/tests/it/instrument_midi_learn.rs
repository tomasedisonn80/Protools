use egui::{Event, Modifiers, PointerButton, accesskit::Role, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_mix::INSTRUMENT_SLOT;
use soundcraft_model::TrackId;
use soundcraft_playback::midi::MidiInputs;
use soundcraft_time::Range;
use soundcraft_ui_egui::{Services, SoundApp};

fn fixture(engine: Engine, reversed: bool) -> Harness<'static, SoundApp> {
    let track = engine.session().track_by_name("Synth").unwrap().id;
    let mut names = vec!["Knob box: left".into(), "Other input".into()];
    if reversed {
        names.reverse();
    }
    let mut app = SoundApp::new(engine, None, Services::default());
    app.midi_inputs = Some(MidiInputs::with_port_names(Vec::new(), names));
    app.ui.plugin_windows.push((track, INSTRUMENT_SLOT));
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(6);
    h
}

fn send(h: &mut Harness<'_, SoundApp>, name: &str, channel: u8, cc: u8, value: u8) {
    let feed = h.state().midi_inputs.as_ref().unwrap().feed();
    let port = feed.ports().assign(name);
    feed.receive(port, &[0xb0 | (channel - 1), cc, value]);
    h.run_steps(3);
}

fn cutoff(h: &Harness<'_, SoundApp>, track: TrackId) -> f32 {
    h.state().engine.session().track(track).unwrap().instrument.as_ref().unwrap().params["cutoff"]
}

fn context(h: &mut Harness<'_, SoundApp>) {
    let point = h.get_by_role_and_label(Role::Label, "Cutoff").rect().center();
    h.hover_at(point);
    h.run_steps(2);
    for pressed in [true, false] {
        h.event(Event::PointerButton { pos: point, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE });
        h.run_steps(1);
    }
    h.run_steps(3);
}

#[test]
fn instrument_cutoff_learns_one_device_channel_and_cc_and_recalls_after_reopen() {
    const INPUT: &str = "Knob box: left";
    const OTHER: &str = "Other input";
    const CC: u8 = 74;
    let mut engine = Engine::default();
    engine.execute("track.new", &json!({"kind": "instrument", "name": "Synth", "format": "stereo"})).unwrap();
    let track = engine.session().track_by_name("Synth").unwrap().id;
    engine.execute("track.input", &json!({"tracks": [track], "input": format!("MIDI:3:{INPUT}")})).unwrap();
    engine.execute("mix.instrument", &json!({"track": track, "plugin": "subtractive_synth", "params": {"cutoff": 1000.0}})).unwrap();
    let clip = engine.execute("midi.new_clip", &json!({"track": track, "start": 0, "end": 48_000})).unwrap()["clip"].clone();
    engine.execute("midi.note_add", &json!({"clip": clip, "pitch": 60, "start_ticks": 0, "length_ticks": 960, "velocity": 104})).unwrap();
    let render = |h: &Harness<'_, SoundApp>| soundcraft_mix::render_range(h.state().engine.session(), Range::new(0, 24_000), 197);
    let mut h = fixture(engine, false);
    context(&mut h);
    h.get_by_label("MIDI Learn").click();
    h.run_steps(3);
    h.get_by_label("Move a MIDI control");
    send(&mut h, OTHER, 3, CC, 127);
    send(&mut h, INPUT, 4, CC, 127);
    assert_eq!(cutoff(&h, track), 1000.0);
    h.get_by_label("Move a MIDI control");
    send(&mut h, INPUT, 3, CC, 0);
    assert_eq!(cutoff(&h, track), 20.0);
    let low = render(&h);
    assert!(h.query_by_label("Move a MIDI control").is_none());

    let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-instrument-learn").unwrap();
    let path = folder.join("Learned cutoff.scraft");
    h.state_mut().run("session.save_as", json!({"path": path})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path": path})).unwrap();
    let mut h = fixture(reopened, true);
    context(&mut h);
    h.get_by_label("Knob box: left · Channel 3 · CC 74");
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    send(&mut h, INPUT, 3, CC + 1, 127);
    send(&mut h, INPUT, 4, CC, 127);
    send(&mut h, OTHER, 3, CC, 127);
    assert_eq!(cutoff(&h, track), 20.0);
    assert_eq!(render(&h), low);
    send(&mut h, INPUT, 3, CC, 127);
    assert!((cutoff(&h, track) - 20_000.0).abs() < 0.01);
    let high = render(&h);
    let energy = |pcm: &[Vec<f32>]| pcm[0][4096..8192].iter().map(|sample| sample.powi(2)).sum::<f32>();
    assert!(energy(&high) > 16.0 * energy(&low) && energy(&high) > 1.0);
    println!("CC 74 on Knob box: left channel 3 moved cutoff from 20 Hz to 20 kHz, PCM energy {:.3} → {:.3}", energy(&low), energy(&high));

    context(&mut h);
    h.get_by_label("Clear MIDI Learn").click();
    h.run_steps(3);
    send(&mut h, INPUT, 3, CC, 0);
    assert_eq!(render(&h), high);
    std::fs::remove_dir_all(folder).unwrap();
}
