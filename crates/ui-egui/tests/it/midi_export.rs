use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_midi::{CtrlEvent, CtrlKind, Note, PPQ, Sequence};
use soundcraft_model::{ChannelFormat, Clip, TrackKind};
use soundcraft_ui_egui::{Services, SoundApp};

#[test]
fn midi_export_can_deliver_a_single_stream_with_tempo_and_both_channels() {
    let beat = i64::from(PPQ);
    let mut engine = Engine::default();
    let session = engine.session_mut();
    session.tempo.set_tempo(0, 120.0).unwrap();
    session.tempo.set_tempo(beat, 90.0).unwrap();
    // Original test phrase with a note, note-off and controller on each channel.
    for (name, channel, pitch, start) in [("Lead", 1, 60, 0), ("Answer", 6, 67, beat)] {
        let track = session.add_track(TrackKind::Midi, ChannelFormat::Mono, Some(name));
        let sequence = Sequence {
            notes: vec![Note { start: 120, length: 240, pitch, velocity: 105, release_velocity: 32, muted: false, channel }],
            ctrls: vec![CtrlEvent { tick: 96, kind: CtrlKind::Cc(11), value: 80, channel }],
            ..Default::default()
        };
        let id = session.new_clip_id();
        let at = session.tempo.tick_to_samples(start, session.sample_rate);
        let end = session.tempo.tick_to_samples(start + beat, session.sample_rate);
        soundcraft_engine::edit::place_clip(session, track, Clip::midi(id, name, at, end - at, sequence));
    }

    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-MIDI-Export").unwrap();
    let path = dir.join("Phrase.mid");
    let destination = path.clone();
    let services = Services { pick_save: Some(Box::new(move |_, _| Some(destination.clone()))), ..Default::default() };
    let mut app = SoundApp::new(engine, None, services);
    assert!(app.dialogs.open_for_command(&app.engine, "file.export_midi"));
    let mut h = Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1400.0, 900.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        app,
    );
    h.run();
    h.get_by_label("Single MIDI track (Format 0)").click();
    h.run();
    h.get_by_label("Browse…").click();
    h.run();
    h.get_by_label("OK").click();
    h.run();

    let bytes = std::fs::read(&path).unwrap_or_else(|error| panic!("{error}: {}", h.state().ui.status));
    let single = soundcraft_midi::read_smf(&bytes).unwrap();
    assert_eq!((single.format, single.tracks.len()), (0, 1));
    assert_eq!(single.tempos.iter().map(|(tick, _)| *tick).collect::<Vec<_>>(), [0, beat]);
    assert!((single.tempos[1].1 - 90.0).abs() < 0.001);
    let notes = &single.tracks[0].sequence.notes;
    assert_eq!(
        notes.iter().map(|n| (n.start, n.length, n.channel, n.pitch, n.release_velocity)).collect::<Vec<_>>(),
        [(120, 240, 1, 60, 32), (beat + 120, 240, 6, 67, 32)]
    );
    let controls = &single.tracks[0].sequence.ctrls;
    assert_eq!(controls.iter().map(|c| (c.tick, c.channel, c.value)).collect::<Vec<_>>(), [(96, 1, 80), (beat + 96, 6, 80)]);

    let default = dir.join("Default.mid");
    h.state_mut().run("file.export_midi", json!({"path": default})).unwrap();
    let default = std::fs::read(default).unwrap();
    // The SMF header counts its conductor track. The reader returns only tracks with content.
    assert_eq!(&default[8..12], &[0, 1, 0, 3]);
    let multiple = soundcraft_midi::read_smf(&default).unwrap();
    assert_eq!((multiple.format, multiple.tracks.len()), (1, 2));
    std::fs::remove_dir_all(dir).unwrap();
}
