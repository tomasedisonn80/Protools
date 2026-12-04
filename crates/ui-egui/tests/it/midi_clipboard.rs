use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_midi::{Note, Sequence};
use soundcraft_model::{ChannelFormat, Clip, ClipContent, TrackKind};
use soundcraft_ui_egui::{Services, SoundApp};

#[test]
fn midi_clipboard_commands_copy_an_smf_and_paste_notes_at_the_selected_insertion_point() {
    let mut engine = Engine::default();
    let session = engine.session_mut();
    let track = session.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Passage"));
    let destination = session.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Destination"));
    let id = session.new_clip_id();
    let notes = vec![
        Note { pitch: 64, velocity: 92, release_velocity: 64, muted: false, channel: 2, start: 0, length: 240 },
        Note { pitch: 70, velocity: 77, release_velocity: 64, muted: false, channel: 2, start: 360, length: 120 },
    ];
    let sequence = Sequence { notes: notes.clone(), ..Default::default() };
    soundcraft_engine::edit::place_clip(session, track, Clip::midi(id, "Passage", 24_000, 18_000, sequence));
    engine.execute("edit.select", &json!({"clips": [id], "tracks": [track]})).unwrap();
    let context = std::rc::Rc::new(std::cell::RefCell::new(None));
    let host_context = context.clone();
    let mut h = Harness::builder()
        .with_context_setup(move |ctx| {
            soundcraft_ui_egui::framework::install_headless(ctx);
            host_context.replace(Some(ctx.clone()));
        })
        .with_size(vec2(1440.0, 980.0))
        .build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                soundcraft_ui_egui::menus::menu_bar(app, ui);
            },
            SoundApp::new(engine, None, Services::default()),
        );
    let menu = |h: &mut Harness<'_, SoundApp>, action: &str| {
        h.run();
        h.get_by_label("Edit").click();
        h.run();
        h.get_by_label("MIDI Clipboard").click();
        h.run();
        h.get_by_label(action).click();
        // Clipboard and viewport commands belong to the click frame.
        h.step();
    };
    let original = h.state().engine.session_arc();
    menu(&mut h, "Copy MIDI Passage");
    let text = h
        .output()
        .platform_output
        .commands
        .iter()
        .find_map(|command| match command {
            egui::OutputCommand::CopyText(text) => Some(text),
            _ => None,
        })
        .unwrap_or_else(|| panic!("copy reached the desktop platform: {}", h.state().ui.status));
    let bytes = craft_mime::base64::STANDARD.decode(text.strip_prefix("data:audio/midi;base64,").unwrap()).unwrap();
    let file = soundcraft_midi::read_smf(&bytes).unwrap();
    assert_eq!(file.tracks.iter().flat_map(|track| track.sequence.notes.iter().copied()).collect::<Vec<_>>(), notes);
    assert!(std::sync::Arc::ptr_eq(&original, &h.state().engine.session_arc()));

    // Independent type-0 MIDI bytes at 960 PPQ. Note 65 arrives with velocity 81, followed by
    // note 73 with velocity 63 and a different duration.
    let mut inbound = b"MThd\x00\x00\x00\x06\x00\x00\x00\x01\x03\xc0MTrk\x00\x00\x00\x16".to_vec();
    inbound.extend_from_slice(&[0, 0x92, 65, 81, 0x81, 0x70, 0x82, 65, 64, 120, 0x92, 73, 63, 0x81, 0x34, 0x82, 73, 64, 0, 0xff, 0x2f, 0]);
    let inbound = format!("data:audio/midi;base64,{}", craft_mime::base64::STANDARD.encode(&inbound));
    h.state_mut().engine.execute("edit.select", &json!({"clips": [], "tracks": [destination], "start": 96_000, "end": 96_000})).unwrap();
    menu(&mut h, "Paste MIDI Passage");
    assert!(
        h.output()
            .viewport_output
            .values()
            .any(|viewport| viewport.commands.iter().any(|command| matches!(command, egui::ViewportCommand::RequestPaste)))
    );
    let mut raw = egui::RawInput { events: vec![egui::Event::Paste(inbound)], ..Default::default() };
    h.state_mut().raw_input_hook(context.borrow().as_ref().unwrap(), &mut raw);
    assert!(raw.events.is_empty());
    h.run();

    let session = h.state().engine.session();
    let [clip] = session.track(destination).unwrap().clips() else { panic!("{}", h.state().ui.status) };
    assert_eq!(clip.start, 96_000);
    let ClipContent::Midi { sequence } = &clip.content else { panic!("MIDI clip expected") };
    let actual: Vec<_> = sequence.notes.iter().map(|note| (note.pitch, note.velocity, note.start, note.length, note.channel)).collect();
    assert_eq!(actual, [(65, 81, 0, 240, 2), (73, 63, 360, 180, 2)]);
    assert_eq!(session.track(track).unwrap().clips().len(), 1);
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert!(h.state().engine.session().track(destination).unwrap().clips().is_empty());
}
