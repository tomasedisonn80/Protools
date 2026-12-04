use egui::{Event, PointerButton, Pos2, Rect, accesskit::Role, pos2, vec2};
use egui_kittest::{
    Harness,
    kittest::{Queryable, by},
};
use serde_json::json;
use soundcraft_ui_egui::{Services, SoundApp, midi_editor};

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() }
}

#[test]
fn a_selected_video_clip_is_not_a_midi_target() {
    use soundcraft_model::{ChannelFormat, Clip, ClipContent, SourceId, Track, TrackKind};
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    app.run("edit.select", json!({"tracks": ["Keys"]})).unwrap();
    let midi = midi_editor::target_clip(&app).unwrap();
    let s = app.engine.session_mut();
    let track = s.add_track(TrackKind::Video, ChannelFormat::Mono, None);
    let video = s.new_clip_id();
    let source = SourceId(s.alloc());
    s.track_mut(track).and_then(Track::playlist_mut).unwrap().clips.push(Clip::video(video, "picture", source, 0, 0, 48_000));

    app.run("edit.select", json!({"clips": [video.0]})).unwrap();
    assert_eq!(midi_editor::target_clip(&app), None, "a video clip alone leaves the MIDI editors without a target");
    app.run("edit.select", json!({"clips": [video.0, midi.0]})).unwrap();
    assert_eq!(midi_editor::target_clip(&app), Some(midi), "the MIDI clip after a video clip is the target");
    let (_, clip) = app.engine.session().find_clip(midi).unwrap();
    assert!(matches!(clip.content, ClipContent::Midi { .. }));
}

#[test]
fn only_pencil_inserts_notes_in_the_midi_roll() {
    use soundcraft_model::Tool;

    let (mut h, clip) = roll_harness(&[]);
    let row = h.get_by_role_and_label(Role::Button, "C3").rect();
    let point = pos2(row.right() + 200.0, row.center().y);
    for tool in Tool::ALL.into_iter().filter(|tool| *tool != Tool::Pencil).chain([Tool::Pencil]) {
        h.state_mut().run("edit.tool", json!({"tool": tool.id()})).unwrap();
        let before = h.state().engine.session_arc();
        click_roll(&mut h, point, egui::Modifiers::NONE);
        let notes = h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
        let notes = notes["notes"].as_array().unwrap();
        if tool == Tool::Pencil {
            assert_eq!(notes.len(), 1);
            assert_eq!(notes[0]["pitch"], 60);
            h.state_mut().run("edit.undo", json!({})).unwrap();
        } else {
            assert!(notes.is_empty(), "{tool:?} click must not insert a note");
        }
        assert!(*h.state().engine.session() == *before, "{tool:?} click must not change the session after undoing the Pencil insertion");
    }
}

fn roll_harness(pitches: &[u8]) -> (Harness<'static, SoundApp>, serde_json::Value) {
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    app.run("track.new", json!({"name": "Test MIDI", "kind": "midi"})).unwrap();
    let clip = app.run("midi.new_clip", json!({"track": "Test MIDI", "start": 0, "end": 96_000})).unwrap()["clip"].clone();
    for (i, pitch) in pitches.iter().enumerate() {
        app.run("midi.note_add", json!({"clip": clip, "pitch": pitch, "start_ticks": 240 * i, "length_ticks": 120, "velocity": 20 + 40 * i}))
            .unwrap();
    }
    app.run("edit.select", json!({"clips": [clip]})).unwrap();
    app.ui.show_midi_editor = true;
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(5);
    (h, clip)
}

#[test]
fn mirrored_midi_edits_only_linked_copies_when_enabled() {
    use soundcraft_ui_egui::menus;

    let (mut h, original) = roll_harness(&[60]);
    let app = h.state_mut();
    for at in [0, 96_000] {
        app.run("edit.duplicate", json!({"track":"Test MIDI","start":at,"end":at + 96_000})).unwrap();
    }
    let clips = app.engine.session().track_by_name("Test MIDI").unwrap().clips();
    let (linked, independent) = (clips[1].id, clips[2].id);
    app.run("edit.select", json!({"clips":[original,linked.0]})).unwrap();
    let path = "Clip > Link MIDI Clips";
    let command = menus::command_for_path(path, &menus::ui_aliases()).unwrap();
    menus::invoke_menu(app, &command, path);
    app.run("edit.select", json!({"clips":[original]})).unwrap();
    app.run("options.mirrored_midi", json!({"value":true})).unwrap();
    let notes = |app: &mut SoundApp, id| app.run("midi.notes", json!({"clip":id})).unwrap();
    let before = notes(app, original.as_u64().unwrap());
    h.run_steps(4);
    let rect = drawn_note(&h, "C3").rect;
    click_roll(&mut h, rect.center(), egui::Modifiers::NONE);
    h.key_press(egui::Key::ArrowRight);
    h.run_steps(2);
    let moved = notes(h.state_mut(), original.as_u64().unwrap());
    assert_ne!(moved, before);
    assert_eq!(notes(h.state_mut(), linked.0), moved);
    assert_eq!(notes(h.state_mut(), independent.0), before);

    h.state_mut().run("options.mirrored_midi", json!({"value":false})).unwrap();
    h.key_press(egui::Key::ArrowRight);
    h.run_steps(2);
    assert_ne!(notes(h.state_mut(), original.as_u64().unwrap()), moved);
    assert_eq!(notes(h.state_mut(), linked.0), moved);
    assert_eq!(notes(h.state_mut(), independent.0), before);
}

#[test]
fn spelling_switch_renames_black_keys_without_editing_midi() {
    let (mut h, clip) = roll_harness(&[61]);
    let original_notes = h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let sharp = h.get_by_role_and_label(Role::Button, "C#3").rect();
    h.get_by_label("Piano roll view").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::CheckBox, "Spell notes with flats").click();
    h.run_steps(3);
    let flat = h.get_by_role_and_label(Role::Button, "D♭3").rect();
    assert!(sharp.intersects(flat));
    assert!(h.query_by_role_and_label(Role::Button, "C#3").is_none());
    assert_eq!(h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap(), original_notes);
}

fn pencil_note(h: &mut Harness<'_, SoundApp>, row: Rect) {
    h.state_mut().run("edit.tool", json!({"tool": "pencil"})).unwrap();
    let point = pos2(row.right() + 200.0, row.center().y);
    h.hover_at(point);
    h.run_steps(1);
    h.event(button(point, true));
    h.run_steps(1);
    h.event(button(point, false));
    h.run_steps(2);
}

#[test]
fn pitch_fit_resizes_rows_and_preserves_edit_targeting() {
    let (mut h, clip) = roll_harness(&[60, 76]);
    let start_height = h.get_by_role_and_label(Role::Button, "G#3").rect().height();
    let before = h.state().engine.session().edit.zoom;
    h.get_by_label("Piano roll view").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Slider, "Pitch row height").set_value_accesskit(30.0);
    h.run_steps(3);
    assert!(h.get_by_role_and_label(Role::Button, "G#3").rect().height() > start_height);
    h.get_by_label("Fit pitches").click();
    h.run_steps(3);
    let low = h.get_by_role_and_label(Role::Button, "C3").rect();
    let high = h.get_by_role_and_label(Role::Button, "E4").rect();
    assert!(high.bottom() < low.top());
    assert_eq!(h.state().engine.session().edit.zoom, before);

    pencil_note(&mut h, low);
    let notes = h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    assert_eq!(notes["notes"].as_array().unwrap().iter().filter(|note| note["pitch"] == 60).count(), 2);
}

#[test]
fn used_pitch_mode_removes_unused_rows_and_accepts_notes_in_a_new_row() {
    let (mut h, clip) = roll_harness(&[60, 64, 67]);
    h.get_by_role_and_label(Role::Button, "F3");
    h.get_by_label("Piano roll view").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::CheckBox, "Show used pitches only").click();
    h.run_steps(2);
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(h.query_by_role_and_label(Role::Button, "F3").is_none());
    let c = h.get_by_role_and_label(Role::Button, "C3").rect();
    let e = h.get_by_role_and_label(Role::Button, "E3").rect();
    let g = h.get_by_role_and_label(Role::Button, "G3").rect();
    assert!(g.bottom() <= e.top() && e.bottom() <= c.top());
    h.state_mut().run("midi.note_add", json!({"clip": clip, "pitch": 65, "start_ticks": 960, "length_ticks": 120})).unwrap();
    h.run_steps(3);
    let f = h.get_by_role_and_label(Role::Button, "F3").rect();
    assert!(g.bottom() <= f.top() && f.bottom() <= c.top());
    pencil_note(&mut h, f);
    let notes = h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    assert_eq!(notes["notes"].as_array().unwrap().iter().filter(|note| note["pitch"] == 65).count(), 2);
}

fn drawn_note(h: &Harness<'_, SoundApp>, pitch: &str) -> egui::epaint::RectShape {
    let key = h.get_by_role_and_label(Role::Button, pitch).rect();
    h.output()
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Rect(rect) => Some(rect),
            _ => None,
        })
        .find(|rect| rect.rect.left() > key.right() && rect.rect.bottom() < key.bottom() && rect.rect.top() > key.top())
        .cloned()
        .unwrap()
}

fn note_colors(h: &Harness<'_, SoundApp>, pitches: &[&str]) -> Vec<egui::Color32> {
    pitches.iter().map(|pitch| drawn_note(h, pitch).fill).collect()
}

#[test]
fn velocity_coloring_tracks_live_velocity_edits_without_changing_track_color() {
    let (mut h, clip) = roll_harness(&[60, 64, 67]);
    let pitches = ["C3", "E3", "G3"];
    let prior = note_colors(&h, &pitches);
    let track_color = h.state().engine.session().tracks[0].color;
    h.get_by_label("Piano roll view").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::CheckBox, "Color notes by velocity").click();
    h.run_steps(2);
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    let colored = note_colors(&h, &pitches);
    assert_ne!(prior, colored);
    assert_ne!(colored[0], colored[1]);
    assert_ne!(colored[0], colored[2]);
    assert_ne!(colored[1], colored[2]);

    h.state_mut().run("midi.note_edit", json!({"clip": clip, "index": 0, "velocity": 90})).unwrap();
    h.run_steps(3);
    let edited = note_colors(&h, &pitches);
    assert_ne!(colored[0], edited[0]);
    assert_eq!(colored[1..], edited[1..]);
    assert_eq!(h.state().engine.session().tracks[0].color, track_color);
}

#[test]
fn piano_roll_previews_transpose_and_delay_without_editing_the_source_notes() {
    let (mut h, clip) = roll_harness(&[60, 64]);
    h.state_mut().run("event.midi_rtp", json!({"track": "Test MIDI", "transpose": 5, "delay": 240})).unwrap();
    h.run_steps(3);
    let notes = h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let original = drawn_note(&h, "C3").rect;
    let shifted_x = drawn_note(&h, "E3").rect.left();
    assert!(shifted_x > original.left());

    h.get_by_label("Piano roll view").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::CheckBox, "Show real-time note changes").click();
    h.run_steps(2);
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    let shifted = drawn_note(&h, "F3");
    assert_eq!(shifted.fill, egui::Color32::TRANSPARENT);
    assert!(shifted.stroke.width > 0.0);
    assert!((shifted.rect.left() - shifted_x).abs() < 1.0);
    assert!((shifted.rect.width() - original.width()).abs() < 1.0);
    assert_eq!(drawn_note(&h, "C3").rect.left(), original.left());
    assert_eq!(h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap(), notes);

    h.get_by_label("Piano roll view").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::CheckBox, "Show real-time note changes").click();
    h.run_steps(2);
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    let f3 = h.get_by_role_and_label(Role::Button, "F3").rect();
    assert!(h.output().shapes.iter().all(|shape| match &shape.shape {
        egui::Shape::Rect(rect) => !(rect.rect.left() > f3.right() && rect.rect.bottom() < f3.bottom() && rect.rect.top() > f3.top()),
        _ => true,
    }));
}

#[test]
fn pencil_inserts_an_eighth_note_without_changing_sixteenth_note_snap() {
    let (mut h, clip) = roll_harness(&[60, 64]);
    h.get_by_role_and_label(Role::ComboBox, "Piano roll grid").click();
    h.run_steps(3);
    h.get_by_label("1/16 note").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::ComboBox, "New note length").click();
    h.run_steps(3);
    h.get_by_label("1/8 note").click();
    h.run_steps(3);

    let original = h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let zero = drawn_note(&h, "C3").rect.left();
    let one_step = drawn_note(&h, "E3").rect.left() - zero;
    let x = zero + 1.45 * one_step;
    h.state_mut().run("edit.tool", json!({"tool": "pencil"})).unwrap();
    let row = h.get_by_role_and_label(Role::Button, "D3").rect();
    click_roll(&mut h, pos2(x, row.center().y), egui::Modifiers::NONE);

    h.get_by_role_and_label(Role::ComboBox, "New note length").click();
    h.run_steps(3);
    h.get_by_label("Follow piano roll grid").click();
    h.run_steps(3);
    let row = h.get_by_role_and_label(Role::Button, "F3").rect();
    click_roll(&mut h, pos2(x, row.center().y), egui::Modifiers::NONE);
    let notes = h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let notes = notes["notes"].as_array().unwrap();
    for (pitch, length) in [(62, 480), (65, 240)] {
        let note = notes.iter().find(|note| note["pitch"] == pitch).unwrap();
        assert_eq!((note["start"].as_i64().unwrap(), note["length"].as_i64().unwrap()), (240, length));
    }
    for note in original["notes"].as_array().unwrap() {
        assert!(notes.contains(note));
    }
}

#[test]
fn one_pencil_drag_paints_four_grid_steps_and_one_undo_removes_the_gesture() {
    let (mut h, clip) = roll_harness(&[64, 67]);
    h.state_mut().run("view.grid", json!({"value": "1/16"})).unwrap();
    h.state_mut().run("edit.tool", json!({"tool": "pencil"})).unwrap();
    h.run_steps(3);
    let read = |h: &mut Harness<'_, SoundApp>| h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let before = read(&mut h);
    let zero = drawn_note(&h, "E3").rect.left();
    let step = drawn_note(&h, "G3").rect.left() - zero;
    let row = h.get_by_role_and_label(Role::Button, "C3").rect();
    let from = pos2(zero + 0.25 * step, row.center().y);
    let to = pos2(zero + 3.25 * step, row.center().y);
    h.hover_at(from);
    h.run_steps(1);
    h.event(button(from, true));
    h.run_steps(1);
    h.hover_at(to);
    h.run_steps(2);
    h.event(button(to, false));
    h.run_steps(3);

    let after = read(&mut h);
    let notes = after["notes"].as_array().unwrap();
    let painted: Vec<_> = notes
        .iter()
        .filter(|n| n["pitch"] == 60)
        .map(|n| (n["start"].as_i64().unwrap(), n["length"].as_i64().unwrap(), n["velocity"].as_u64().unwrap()))
        .collect();
    assert_eq!(painted, [(0, 240, 100), (240, 240, 100), (480, 240, 100), (720, 240, 100)]);
    for note in before["notes"].as_array().unwrap() {
        assert!(notes.contains(note));
    }
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(read(&mut h), before);
}

#[test]
fn each_pencil_note_uses_the_current_insertion_velocity() {
    let (mut h, clip) = roll_harness(&[61]);
    for (pitch, velocity) in [("C3", 30.0), ("D3", 90.0)] {
        h.get_by_role_and_label(Role::SpinButton, "New note velocity").set_value_accesskit(velocity);
        h.run_steps(2);
        let row = h.get_by_role_and_label(Role::Button, pitch).rect();
        pencil_note(&mut h, row);
    }
    let notes = h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let note_velocity =
        |pitch: u8| notes["notes"].as_array().unwrap().iter().find(|note| note["pitch"] == pitch).unwrap()["velocity"].as_u64().unwrap();
    assert_eq!((note_velocity(60), note_velocity(61), note_velocity(62)), (30, 20, 90));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn edit_toolbar_distinguishes_live_input_from_native_midi_clip_playback() {
    use soundcraft_playback::{Player, midi::MidiInputs};
    use std::time::Duration;

    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    app.advance_test_clock(Duration::ZERO);
    app.run("track.new", json!({"name": "Fixture instrument", "kind": "instrument"})).unwrap();
    app.run("mix.record_arm", json!({"tracks": ["Fixture instrument"], "value": true})).unwrap();
    app.run("track.input", json!({"tracks": ["Fixture instrument"], "input": "MIDI:1:Fixture keys"})).unwrap();
    let clip = app.run("midi.new_clip", json!({"track": "Fixture instrument", "start": 0, "end": 48_000})).unwrap()["clip"].clone();
    app.run("midi.note_add", json!({"clip": clip, "pitch": 67, "start_ticks": 8, "length_ticks": 8})).unwrap();
    let (player, mut callback) = Player::callback_fixture(app.engine.session_arc());
    let inputs = MidiInputs::with_port_names(Vec::new(), vec!["Fixture keys".into()]);
    let feed = std::sync::Arc::clone(inputs.feed());
    let keyboard = feed.ports().assign("Fixture keys");
    player.set_midi(std::sync::Arc::clone(&feed));
    app.player = Some(player);
    app.midi_inputs = Some(inputs);
    let mut h = Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1024.0, 768.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    let mut output = vec![0.0; 1024];
    h.run_steps(4);
    assert!(h.query_by_label("MIDI input idle").is_none());
    h.state_mut().run("view.midi_input_display", json!({"value": true})).unwrap();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Status, "MIDI input idle");
    h.get_by_role_and_label(Role::Status, "MIDI playback idle");

    feed.receive(keyboard, &[0x90, 61, 90]);
    feed.receive(keyboard, &[0x80, 61, 64]);
    callback(&mut output);
    h.run_steps(2);
    h.get_by_role_and_label(Role::Status, "MIDI input active");
    h.get_by_role_and_label(Role::Status, "MIDI playback idle");

    h.state_mut().advance_test_clock(Duration::from_millis(300));
    h.run_steps(2);
    h.get_by_role_and_label(Role::Status, "MIDI input idle");
    h.state_mut().run("transport.play", json!({})).unwrap();
    h.run_steps(2);
    callback(&mut output);
    h.run_steps(2);
    h.get_by_role_and_label(Role::Status, "MIDI input idle");
    let playback = h.get_by_role_and_label(Role::Status, "MIDI playback active").rect();
    assert!(playback.bottom() < 160.0 && playback.right() < 400.0);
    assert!(h.output().shapes.iter().any(|paint| {
        matches!(&paint.shape, egui::Shape::Text(text) if text.galley.text() == "MIDI playback active"
            && paint.clip_rect.contains_rect(text.galley.rect.translate(text.pos.to_vec2())))
    }));

    h.state_mut().advance_test_clock(Duration::from_millis(300));
    h.run_steps(2);
    h.get_by_role_and_label(Role::Status, "MIDI playback idle");
    h.get_by_role_and_label(Role::Status, "MIDI input idle");

    h.state_mut().run("window.transport", json!({"value": true})).unwrap();
    h.run_steps(3);
    assert_eq!(h.get_all_by_role_and_label(Role::Status, "MIDI input idle").count(), 2);
    assert_eq!(h.get_all_by_role_and_label(Role::Status, "MIDI playback idle").count(), 2);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn edit_toolbar_tracks_routed_keys_and_updates_its_chord_as_notes_change() {
    use soundcraft_playback::{Player, midi::MidiInputs};

    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    app.run("track.new", json!({"name": "Fixture instrument", "kind": "instrument"})).unwrap();
    app.run("mix.record_arm", json!({"tracks": ["Fixture instrument"], "value": true})).unwrap();
    app.run("track.input", json!({"tracks": ["Fixture instrument"], "input": "MIDI:3:Fixture keys"})).unwrap();
    let (player, mut callback) = Player::callback_fixture(app.engine.session_arc());
    let inputs = MidiInputs::with_port_names(Vec::new(), vec!["Fixture keys".into(), "Fixture pads".into()]);
    let feed = std::sync::Arc::clone(inputs.feed());
    let keyboard = feed.ports().assign("Fixture keys");
    let pads = feed.ports().assign("Fixture pads");
    player.set_midi(std::sync::Arc::clone(&feed));
    app.player = Some(player);
    app.midi_inputs = Some(inputs);
    let mut h = Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1024.0, 768.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    let mut output = vec![0.0; 1024];
    h.run_steps(4);
    assert!(!h.state().ui.show_midi_editor);
    h.get_by_role_and_label(Role::Status, "MIDI Input");

    // Original fixture: a major triad that becomes a minor triad, then a single note.
    feed.receive(pads, &[0x92, 65, 100]);
    feed.receive(keyboard, &[0x91, 66, 100]);
    feed.receive(keyboard, &[0x92, 60, 100]);
    callback(&mut output);
    h.run_steps(2);
    h.get_by_role_and_label(Role::Status, "Held notes · C3");

    for pitch in [64, 67] {
        feed.receive(keyboard, &[0x92, pitch, 100]);
    }
    callback(&mut output);
    h.run_steps(2);
    let major = h.get_by_role_and_label(Role::Status, "Chord · C").rect();
    assert!(major.bottom() > major.top() && major.right() < 512.0, "the readout is visible without scrolling");
    assert!(h.output().shapes.iter().any(|paint| {
        matches!(&paint.shape, egui::Shape::Text(text) if text.galley.text() == "Chord · C"
            && paint.clip_rect.contains_rect(text.galley.rect.translate(text.pos.to_vec2())))
    }));

    // Add the major seventh and a lower E to exercise the wider inversion readout.
    for pitch in [52, 71] {
        feed.receive(keyboard, &[0x92, pitch, 100]);
    }
    callback(&mut output);
    h.run_steps(2);
    h.get_by_role_and_label(Role::Status, "Chord · Cmaj7/E");
    assert!(h.output().shapes.iter().any(|paint| {
        matches!(&paint.shape, egui::Shape::Text(text) if text.galley.text() == "Chord · Cmaj7/E"
            && paint.clip_rect.contains_rect(text.galley.rect.translate(text.pos.to_vec2())))
    }));
    for pitch in [52, 71] {
        feed.receive(keyboard, &[0x82, pitch, 0]);
    }

    feed.receive(keyboard, &[0x92, 64, 0]);
    feed.receive(keyboard, &[0x92, 63, 100]);
    callback(&mut output);
    h.run_steps(2);
    h.get_by_role_and_label(Role::Status, "Chord · Cm");
    assert!(h.query_by_role_and_label(Role::Status, "Chord · C").is_none());

    for pitch in [60, 67] {
        feed.receive(keyboard, &[0x82, pitch, 0]);
    }
    callback(&mut output);
    h.run_steps(2);
    h.get_by_role_and_label(Role::Status, "Held notes · D#3");
    feed.receive(keyboard, &[0x82, 63, 0]);
    callback(&mut output);
    h.run_steps(2);
    h.get_by_role_and_label(Role::Status, "MIDI Input");
    assert!(h.query_by_label_contains("Held notes ·").is_none());
}

#[test]
fn routed_live_keys_show_a_note_a_chord_and_unrecognized_notes_until_release() {
    use soundcraft_playback::midi::MidiInputs;

    let (mut h, _) = roll_harness(&[61]);
    let inputs = MidiInputs::with_port_names(Vec::new(), vec!["Keyboard".into(), "Pad".into()]);
    let feed = std::sync::Arc::clone(inputs.feed());
    let keyboard = feed.ports().assign("Keyboard");
    let pad = feed.ports().assign("Pad");
    h.state_mut().midi_inputs = Some(inputs);
    h.state_mut().run("track.input", json!({"tracks": ["Test MIDI"], "input": "MIDI:3:Keyboard"})).unwrap();

    feed.receive(pad, &[0x92, 64, 100]);
    feed.receive(keyboard, &[0x91, 67, 100]);
    feed.receive(keyboard, &[0x92, 60, 100]);
    h.run_steps(2);
    h.get_by_role_and_label(Role::Status, "Held notes · C3");

    feed.receive(keyboard, &[0x92, 64, 100]);
    feed.receive(keyboard, &[0x92, 67, 100]);
    h.run_steps(2);
    h.get_by_role_and_label(Role::Status, "Chord · C");

    feed.receive(keyboard, &[0x82, 64, 0]);
    feed.receive(keyboard, &[0x92, 67, 0]);
    feed.receive(keyboard, &[0x92, 61, 100]);
    feed.receive(keyboard, &[0x92, 63, 100]);
    h.run_steps(2);
    h.get_by_role_and_label(Role::Status, "Held notes · C3 C#3 D#3");

    for pitch in [60, 61, 63] {
        feed.receive(keyboard, &[0x82, pitch, 0]);
    }
    h.run_steps(2);
    assert!(h.query_by_label_contains("Held notes ·").is_none());

    feed.receive(keyboard, &[0x92, 60, 100]);
    h.run_steps(2);
    h.get_by_role_and_label(Role::Status, "Held notes · C3");
    h.state_mut().set_midi_input_enabled("Keyboard", false);
    h.run_steps(2);
    assert!(h.query_by_label_contains("Held notes ·").is_none());
}

fn click_roll(h: &mut Harness<'_, SoundApp>, pos: Pos2, modifiers: egui::Modifiers) {
    h.event(Event::ModifiersChanged(modifiers));
    h.hover_at(pos);
    h.run_steps(1);
    for pressed in [true, false] {
        h.event(Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers });
        h.run_steps(1);
    }
    h.event(Event::ModifiersChanged(egui::Modifiers::NONE));
    h.run_steps(1);
}

#[test]
fn piano_roll_moves_and_deletes_only_one_expressive_notes_member_events() {
    use soundcraft_midi::{CtrlEvent, CtrlKind};
    use soundcraft_model::{ClipContent, ClipId};

    let (mut h, clip) = roll_harness(&[60, 64]);
    let id = ClipId(clip.as_u64().unwrap());
    let read = |app: &SoundApp| {
        let ClipContent::Midi { sequence } = &app.engine.session().find_clip(id).unwrap().1.content else { panic!("MIDI required") };
        sequence.clone()
    };
    let app = h.state_mut();
    app.run("track.midi_expression", json!({"track": "Test MIDI", "enabled": true})).unwrap();
    let ClipContent::Midi { sequence } = &mut app.engine.session_mut().find_clip_mut(id).unwrap().content else { panic!("MIDI required") };
    sequence.notes[0].channel = 1;
    sequence.notes[0].length = 480;
    sequence.notes[1].channel = 2;
    sequence.ctrls = vec![
        CtrlEvent { tick: 61, channel: 1, kind: CtrlKind::PitchBend, value: 2112 },
        CtrlEvent { tick: 270, channel: 2, kind: CtrlKind::ChannelPressure, value: 93 },
    ];
    let original = read(h.state());
    h.run_steps(3);
    let note = drawn_note(&h, "C3").rect;
    click_roll(&mut h, note.center(), egui::Modifiers::NONE);
    h.key_press(egui::Key::ArrowRight);
    h.run_steps(2);
    let moved = read(h.state());
    let first = moved.notes.iter().find(|note| note.channel == 1).unwrap();
    assert!(first.start > 0);
    assert!(moved.ctrls.contains(&CtrlEvent { tick: first.start + 61, ..original.ctrls[0] }));
    assert!(moved.ctrls.contains(&original.ctrls[1]));

    h.key_press(egui::Key::Delete);
    h.run_steps(2);
    let deleted = read(h.state());
    assert_eq!(deleted.notes, [original.notes[1]]);
    assert_eq!(deleted.ctrls, [original.ctrls[1]]);
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(read(h.state()), moved);
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(read(h.state()), original);
}

#[test]
fn moving_notes_in_one_or_more_parts_uses_each_notes_clip_identity() {
    let (mut h, first) = roll_harness(&[60]);
    let second = {
        let app = h.state_mut();
        app.run("track.new", json!({"name": "Second MIDI", "kind": "midi"})).unwrap();
        let clip = app.run("midi.new_clip", json!({"track": "Second MIDI", "start": 48_000, "end": 144_000})).unwrap()["clip"].clone();
        app.run("midi.note_add", json!({"clip": clip, "pitch": 64, "start_ticks": 0, "length_ticks": 120})).unwrap();
        app.run("edit.select", json!({"clips": [first, clip]})).unwrap();
        clip
    };
    h.run_steps(5);
    let left = drawn_note(&h, "C3").rect;
    let right = drawn_note(&h, "E3").rect;
    assert!(left.right() < right.left(), "equal local onsets align to their clip positions");
    click_roll(&mut h, right.center(), egui::Modifiers::NONE);
    h.key_press(egui::Key::ArrowUp);
    h.run_steps(2);
    let read = |h: &mut Harness<'_, SoundApp>, clip: &serde_json::Value| h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let first_before = read(&mut h, &first);
    let second_before = read(&mut h, &second);
    assert_eq!(first_before["notes"][0]["pitch"], 60);
    assert_eq!(second_before["notes"][0]["pitch"], 65);
    let left = drawn_note(&h, "C3").rect;
    click_roll(&mut h, left.center(), egui::Modifiers::SHIFT);
    assert_eq!(h.state().midi.selected.len(), 2);
    h.key_press(egui::Key::ArrowRight);
    h.run_steps(2);
    for (clip, before) in [(&first, &first_before), (&second, &second_before)] {
        let moved = read(&mut h, clip);
        assert!(moved["notes"][0]["start"].as_i64().unwrap() > before["notes"][0]["start"].as_i64().unwrap());
    }
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(read(&mut h, &first), first_before);
    assert_eq!(read(&mut h, &second), second_before);
    assert!(h.state().midi.selected.is_empty());
}

#[test]
fn the_pencil_inserts_in_its_assigned_part_over_another_parts_note() {
    let (mut h, first) = roll_harness(&[61]);
    let others = ["Second MIDI", "Third MIDI"].map(|name| {
        let app = h.state_mut();
        app.run("track.new", json!({"name": name, "kind": "midi"})).unwrap();
        app.run("midi.new_clip", json!({"track": name, "start": 0, "end": 96_000})).unwrap()["clip"].clone()
    });
    h.state_mut().run("clip.rename", json!({"clip": others[1], "name": "Write here"})).unwrap();
    h.state_mut().run("edit.select", json!({"clips": [first, others[0], others[1]]})).unwrap();
    h.run_steps(3);
    h.get_by_role_and_label(Role::ComboBox, "Pencil target").click();
    h.run_steps(3);
    h.get_by_label("Third MIDI · Write here").click();
    h.run_steps(3);
    h.state_mut().run("edit.tool", json!({"tool": "pencil"})).unwrap();
    let displayed = drawn_note(&h, "C#3").rect;
    click_roll(&mut h, displayed.center(), egui::Modifiers::NONE);

    let notes = |h: &mut Harness<'_, SoundApp>, clip: &serde_json::Value| h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let original = notes(&mut h, &first);
    let unused = notes(&mut h, &others[0]);
    let inserted = notes(&mut h, &others[1]);
    assert_eq!(original["notes"].as_array().unwrap().len(), 1);
    assert!(unused["notes"].as_array().unwrap().is_empty());
    assert_eq!(inserted["notes"].as_array().unwrap().len(), 1);
    assert_eq!(inserted["notes"][0]["start"], original["notes"][0]["start"]);
    assert_eq!(inserted["notes"][0]["pitch"], original["notes"][0]["pitch"]);
}

#[test]
fn local_rulers_align_conductor_events_to_notes_without_changing_edit_rulers() {
    use soundcraft_time::TICKS_PER_QUARTER;

    let (mut h, _) = roll_harness(&[]);
    let (tempo_tick, meter_tick) = (2 * TICKS_PER_QUARTER, 4 * TICKS_PER_QUARTER);
    let edit_rulers = {
        let app = h.state_mut();
        for ruler in ["bars_beats", "tempo", "meter"] {
            app.run("view.ruler", json!({"ruler": ruler, "visible": false})).unwrap();
        }
        let s = app.engine.session();
        let tempo_sample = s.tempo.tick_to_samples(tempo_tick, s.sample_rate);
        let meter_sample = s.tempo.tick_to_samples(meter_tick, s.sample_rate);
        app.run("event.meter", json!({"numerator": 3, "denominator": 4, "at": meter_sample})).unwrap();
        app.run("event.tempo", json!({"bpm": 150, "at": tempo_sample})).unwrap();
        let clip = app.run("midi.new_clip", json!({"track": "Test MIDI", "start": 0, "end": 192_000})).unwrap()["clip"].clone();
        for (pitch, tick) in [(60, tempo_tick), (64, meter_tick)] {
            app.run("midi.note_add", json!({"clip": clip, "pitch": pitch, "start_ticks": tick, "length_ticks": 120})).unwrap();
        }
        app.run("edit.select", json!({"clips": [clip]})).unwrap();
        app.engine.session().edit.rulers.clone()
    };
    h.run_steps(3);
    assert!(h.query(by().role(Role::Label).value("3/4")).is_none());
    for label in ["Show piano roll bars and beats", "Show piano roll tempo", "Show piano roll meter"] {
        if h.query_by_role_and_label(Role::CheckBox, label).is_none() {
            h.get_by_label("Piano roll view").click();
            h.run_steps(3);
        }
        h.get_by_role_and_label(Role::CheckBox, label).click();
        h.run_steps(2);
    }
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert_eq!(h.state().engine.session().edit.rulers, edit_rulers);
    h.get(by().role(Role::Label).value("Bars"));
    for (event, pitch) in [("150 BPM", "C3"), ("3/4", "E3")] {
        let label = h.get(by().role(Role::Label).value(event)).rect();
        let note = drawn_note(&h, pitch).rect;
        assert!((label.left() - note.left()).abs() < 12.0, "{event} and {pitch} should align");
        assert!(label.bottom() < note.top(), "{event} should be in a ruler above the notes");
    }
}

#[test]
fn piano_keys_select_all_notes_of_a_pitch_and_extend_across_adjacent_pitches() {
    let (mut h, clip) = roll_harness(&[60, 62, 60, 61, 65]);
    let id = soundcraft_model::ClipId(clip.as_u64().unwrap());
    let before = h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let read = |h: &Harness<'_, SoundApp>| {
        let (_, clip) = h.state().engine.session().find_clip(id).unwrap();
        let soundcraft_model::ClipContent::Midi { sequence } = &clip.content else { panic!("expected MIDI clip") };
        let mut pitches: Vec<_> = h
            .state()
            .midi
            .selected
            .iter()
            .map(|note| {
                assert_eq!(note.clip, id);
                sequence.notes[note.index].pitch
            })
            .collect();
        pitches.sort_unstable();
        pitches
    };
    let c = h.get_by_role_and_label(Role::Button, "C3").rect();
    click_roll(&mut h, c.center(), egui::Modifiers::NONE);
    assert_eq!(read(&h), [60, 60]);
    let d = h.get_by_role_and_label(Role::Button, "D3").rect();
    click_roll(&mut h, d.center(), egui::Modifiers::SHIFT);
    assert_eq!(read(&h), [60, 60, 61, 62]);
    assert_eq!(h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap(), before);
}

#[test]
fn one_octave_duplicate_gesture_preserves_the_originals_and_every_other_note_field() {
    let (mut h, clip) = roll_harness(&[60, 65, 70]);
    let read = |h: &mut Harness<'_, SoundApp>| h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let before = read(&mut h);
    let first = drawn_note(&h, "C3").rect;
    let second = drawn_note(&h, "F3").rect;
    click_roll(&mut h, first.center(), egui::Modifiers::NONE);
    click_roll(&mut h, second.center(), egui::Modifiers::SHIFT);
    assert_eq!(h.state().midi.selected.len(), 2);

    let modifiers = egui::Modifiers { alt: true, shift: true, ..egui::Modifiers::NONE };
    h.event(Event::ModifiersChanged(modifiers));
    h.event(Event::Key { key: egui::Key::PageUp, physical_key: None, pressed: true, repeat: false, modifiers });
    h.run_steps(1);
    h.event(Event::Key { key: egui::Key::PageUp, physical_key: None, pressed: false, repeat: false, modifiers });
    h.event(Event::ModifiersChanged(egui::Modifiers::NONE));
    h.run_steps(2);
    let after = read(&mut h);
    let originals = before["notes"].as_array().unwrap();
    let notes = after["notes"].as_array().unwrap();
    assert_eq!(notes.len(), originals.len() + 2);
    for note in originals {
        assert!(notes.contains(note));
    }
    for note in &originals[..2] {
        let mut copy = note.clone();
        copy["pitch"] = json!(note["pitch"].as_u64().unwrap() + 12);
        assert!(notes.contains(&copy), "the copy should differ only in pitch");
    }
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(read(&mut h), before);
}

#[test]
fn alternate_arrows_step_through_chord_tones_and_extend_selection_without_editing_notes() {
    let (mut h, clip) = roll_harness(&[60, 64, 67]);
    h.state_mut().run("midi.note_edit", json!({"clip": clip, "index": 1, "start_ticks": 0})).unwrap();
    h.run_steps(3);
    let first_note = drawn_note(&h, "C3").rect;
    h.hover_at(first_note.center());
    h.run_steps(1);
    let id = soundcraft_model::ClipId(clip.as_u64().unwrap());
    let before = h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let selected = |h: &Harness<'_, SoundApp>| {
        let (_, clip) = h.state().engine.session().find_clip(id).unwrap();
        let soundcraft_model::ClipContent::Midi { sequence } = &clip.content else { panic!("expected MIDI clip") };
        h.state()
            .midi
            .selected
            .iter()
            .map(|key| {
                assert_eq!(key.clip, id);
                sequence.notes[key.index].pitch
            })
            .collect::<Vec<_>>()
    };
    let step = |h: &mut Harness<'_, SoundApp>, key, shift| {
        let modifiers = egui::Modifiers { alt: true, shift, ..egui::Modifiers::NONE };
        h.event(Event::ModifiersChanged(modifiers));
        for pressed in [true, false] {
            h.event(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers });
            h.run_steps(1);
        }
        h.event(Event::ModifiersChanged(egui::Modifiers::NONE));
        h.run_steps(1);
    };
    for pitch in [60, 64, 67] {
        step(&mut h, egui::Key::ArrowRight, false);
        assert_eq!(selected(&h), [pitch]);
    }
    step(&mut h, egui::Key::ArrowLeft, true);
    assert_eq!(selected(&h), [64, 67]);
    assert_eq!(h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap(), before);
}

#[test]
fn dragging_one_selected_release_changes_only_the_selected_note_lengths() {
    use soundcraft_time::TICKS_PER_QUARTER;

    let (mut h, clip) = roll_harness(&[60, 64, 67]);
    let step_ticks = TICKS_PER_QUARTER / 4;
    h.state_mut().run("view.grid", json!({"value": "1/16"})).unwrap();
    h.state_mut().run("midi.note_edit", json!({"clip": clip, "index": 1, "length_ticks": 360})).unwrap();
    h.run_steps(3);
    let first = drawn_note(&h, "C3").rect;
    let second = drawn_note(&h, "E3").rect;
    let step_px = second.left() - first.left();
    click_roll(&mut h, first.center(), egui::Modifiers::NONE);
    click_roll(&mut h, second.center(), egui::Modifiers::SHIFT);
    assert_eq!(h.state().midi.selected.len(), 2);

    let read = |h: &mut Harness<'_, SoundApp>| h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let before = read(&mut h);
    assert_ne!(before["notes"][0]["length"], before["notes"][1]["length"]);
    let edge = pos2(first.right() - 1.0, first.center().y);
    let release = edge + vec2(step_px, 0.0);
    h.hover_at(edge);
    h.run_steps(1);
    h.event(button(edge, true));
    h.run_steps(1);
    h.hover_at(release);
    h.run_steps(2);
    h.event(button(release, false));
    h.run_steps(2);

    let mut expected = before.clone();
    for note in &mut expected["notes"].as_array_mut().unwrap()[..2] {
        note["length"] = json!(note["length"].as_i64().unwrap() + step_ticks);
    }
    assert_eq!(read(&mut h), expected);
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(read(&mut h), before);
}

#[test]
fn dragging_selected_leading_edges_moves_onsets_and_keeps_releases_fixed() {
    use soundcraft_time::TICKS_PER_QUARTER;

    let (mut h, clip) = roll_harness(&[60, 64, 67]);
    let grid = TICKS_PER_QUARTER / 4;
    h.state_mut().run("view.grid", json!({"value": "1/16"})).unwrap();
    for (index, length) in [(0, 2 * grid), (1, 3 * grid)] {
        h.state_mut().run("midi.note_edit", json!({"clip": clip, "index": index, "length_ticks": length})).unwrap();
    }
    h.run_steps(3);
    let first = drawn_note(&h, "C3").rect;
    let second = drawn_note(&h, "E3").rect;
    let step_px = second.left() - first.left();
    click_roll(&mut h, first.center(), egui::Modifiers::NONE);
    click_roll(&mut h, second.center(), egui::Modifiers::SHIFT);
    assert_eq!(h.state().midi.selected.len(), 2);
    let read = |h: &mut Harness<'_, SoundApp>| h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let original = read(&mut h);

    let edge = pos2(first.left() + 1.0, first.center().y);
    let release = edge + vec2(step_px, 0.0);
    h.hover_at(edge);
    h.run_steps(1);
    h.event(button(edge, true));
    h.run_steps(1);
    h.hover_at(release);
    h.run_steps(2);
    h.event(button(release, false));
    h.run_steps(2);

    let mut expected = original.clone();
    for note in &mut expected["notes"].as_array_mut().unwrap()[..2] {
        note["start"] = json!(note["start"].as_i64().unwrap() + grid);
        note["length"] = json!(note["length"].as_i64().unwrap() - grid);
    }
    assert_eq!(read(&mut h), expected);
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(read(&mut h), original);
}

#[test]
fn a_typed_musical_start_moves_the_selected_notes_by_one_exact_delta() {
    use soundcraft_time::TICKS_PER_QUARTER;

    let (mut h, clip) = roll_harness(&[60, 63, 67, 70]);
    h.state_mut().run("view.main_counter", json!({"format": "samples"})).unwrap();
    h.run_steps(3);
    let read = |h: &mut Harness<'_, SoundApp>| h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let before = read(&mut h);
    for (pitch, shift) in [("C3", false), ("D#3", true), ("G3", true)] {
        let note = drawn_note(&h, pitch).rect;
        click_roll(&mut h, note.center(), egui::Modifiers { shift, ..egui::Modifiers::NONE });
    }
    assert_eq!(h.state().midi.selected.len(), 3);

    h.get_by_label("Set note start").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::TextInput, "Bar|Beat|Tick").set_text_value_accesskit("1|2|007");
    h.run_steps(2);
    h.get_by_label("Apply").click();
    h.run_steps(3);

    let originals = before["notes"].as_array().unwrap();
    let after = read(&mut h);
    let edited = after["notes"].as_array().unwrap();
    assert_eq!(edited.len(), originals.len());
    let delta = TICKS_PER_QUARTER + 7 - originals[0]["start"].as_i64().unwrap();
    for note in &originals[..3] {
        let mut shifted = note.clone();
        shifted["start"] = json!(note["start"].as_i64().unwrap() + delta);
        assert!(edited.contains(&shifted), "the same exact tick delta must apply to each selected onset");
    }
    assert!(edited.contains(&originals[3]), "the unselected note stays in place");
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(read(&mut h), before);
}

#[test]
fn dragging_a_chord_tones_body_with_alt_changes_only_its_velocity() {
    let (mut h, clip) = roll_harness(&[60, 64]);
    h.state_mut().run("midi.note_edit", json!({"clip": clip, "index": 1, "start_ticks": 0})).unwrap();
    h.run_steps(3);
    let c = drawn_note(&h, "C3").rect;
    let e = drawn_note(&h, "E3").rect;
    assert_eq!(c.left(), e.left(), "the two velocity stalks share an onset");
    let read = |h: &mut Harness<'_, SoundApp>| h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let before = read(&mut h);

    let origin = e.center();
    let end = origin - vec2(0.0, 32.0);
    let modifiers = egui::Modifiers { alt: true, ..egui::Modifiers::NONE };
    h.event(Event::ModifiersChanged(modifiers));
    h.hover_at(origin);
    h.run_steps(1);
    h.event(Event::PointerButton { pos: origin, button: PointerButton::Primary, pressed: true, modifiers });
    h.run_steps(1);
    h.hover_at(end);
    h.run_steps(2);
    h.event(Event::PointerButton { pos: end, button: PointerButton::Primary, pressed: false, modifiers });
    h.run_steps(2);
    h.event(Event::ModifiersChanged(egui::Modifiers::NONE));

    let after = read(&mut h);
    let velocity = after["notes"][1]["velocity"].as_i64().unwrap();
    assert!(velocity > before["notes"][1]["velocity"].as_i64().unwrap());
    let mut expected = before.clone();
    expected["notes"][1]["velocity"] = json!(velocity);
    assert_eq!(after, expected);
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(read(&mut h), before);
}

#[test]
fn legato_settings_apply_both_overlap_and_gap_at_the_next_attack() {
    let (mut h, clip) = roll_harness(&[60, 64, 67]);
    let read = |h: &mut Harness<'_, SoundApp>| h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let before = read(&mut h);
    for gap in [-30, 30] {
        h.get_by_label("Duration settings").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::SpinButton, "Gap (+) or overlap (−) in ticks").set_value_accesskit(gap as f64);
        h.run_steps(2);
        h.get_by_label("Apply Legato").click();
        h.run_steps(3);
        let mut expected = before.clone();
        let notes = expected["notes"].as_array_mut().unwrap();
        for index in 0..notes.len() - 1 {
            let start = notes[index]["start"].as_i64().unwrap();
            let next = notes[index + 1]["start"].as_i64().unwrap();
            notes[index]["length"] = json!(next - gap - start);
        }
        assert_eq!(read(&mut h), expected);
    }
}

#[test]
fn trimming_same_pitch_overlaps_leaves_other_notes_and_existing_gaps_alone() {
    let (mut h, clip) = roll_harness(&[]);
    for (pitch, channel, start, length) in
        [(60, 0, 0, 360), (60, 0, 240, 220), (64, 0, 80, 380), (60, 1, 160, 440), (60, 0, 470, 100), (67, 0, 700, 120)]
    {
        h.state_mut()
            .run("midi.note_add", json!({"clip": clip, "pitch": pitch, "channel": channel, "start_ticks": start, "length_ticks": length}))
            .unwrap();
    }
    let read = |h: &mut Harness<'_, SoundApp>| h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let mut expected = read(&mut h);
    h.run_steps(3);
    h.get_by_label("Duration settings").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::SpinButton, "Same-pitch overlap gap (ticks)").set_value_accesskit(30.0);
    h.run_steps(2);
    h.get_by_label("Trim same-pitch overlaps").click();
    h.run_steps(3);
    expected["notes"][0]["length"] = json!(210);
    assert_eq!(read(&mut h), expected);
}

#[test]
fn duration_ramp_uses_the_chosen_curve_without_moving_note_attacks() {
    let (mut h, clip) = roll_harness(&[60, 64, 67]);
    let read = |h: &mut Harness<'_, SoundApp>| h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let mut expected = read(&mut h);
    h.get_by_label("Duration settings").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::SpinButton, "Start length (ticks)").set_value_accesskit(120.0);
    h.get_by_role_and_label(Role::SpinButton, "End length (ticks)").set_value_accesskit(360.0);
    h.run_steps(2);
    h.get_by_role_and_label(Role::RadioButton, "Ease in").click();
    h.run_steps(2);
    h.get_by_label("Apply duration ramp").click();
    h.run_steps(3);
    for (note, length) in expected["notes"].as_array_mut().unwrap().iter_mut().zip([120, 180, 360]) {
        note["length"] = json!(length);
    }
    assert_eq!(read(&mut h), expected);
}

#[test]
fn change_release_velocity_offsets_note_offs_without_editing_attacks() {
    let (mut h, clip) = roll_harness(&[60, 64, 67]);
    let read = |h: &mut Harness<'_, SoundApp>| h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let original = read(&mut h);
    h.state_mut().ui.show_midi_ops = true;
    h.run_steps(3);
    h.get_by_role_and_label(Role::ComboBox, "Operation").click();
    h.run_steps(3);
    h.get_by_label("change release velocity").click();
    h.run_steps(3);
    h.get_by_label("Apply").click();
    h.run_steps(3);
    let mut expected = original.clone();
    for note in expected["notes"].as_array_mut().unwrap() {
        note["release_velocity"] = json!(note["release_velocity"].as_u64().unwrap() + 10);
    }
    assert_eq!(read(&mut h), expected);
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(read(&mut h), original);
}

#[test]
fn change_velocity_scales_then_randomizes_and_enforces_final_limits_on_selected_notes() {
    use soundcraft_model::ClipId;
    let (mut h, clip) = roll_harness(&[60, 64, 67, 72]);
    let read = |h: &mut Harness<'_, SoundApp>| h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let original = read(&mut h);
    let id = ClipId(clip.as_u64().unwrap());
    h.state_mut().midi.selected = [0, 1, 3].map(|index| midi_editor::NoteRef { clip: id, index }).to_vec();
    h.state_mut().ui.show_midi_ops = true;
    h.run_steps(3);
    h.get_by_role_and_label(Role::ComboBox, "Operation").click();
    h.run_steps(3);
    h.get_by_label("change velocity").click();
    h.run_steps(3);
    for (label, value) in [
        ("Velocity scale (%)", 150.0),
        ("Velocity offset", 0.0),
        ("Velocity randomization (±)", 10.0),
        ("Minimum velocity", 40.0),
        ("Maximum velocity", 110.0),
    ] {
        h.get_by_role_and_label(Role::SpinButton, label).set_value_accesskit(value);
        h.run_steps(2);
    }
    h.get_by_label("Apply").click();
    h.run_steps(3);
    let mut expected = original.clone();
    for (index, velocity) in [(0, 40), (1, 80), (3, 110)] {
        expected["notes"][index]["velocity"] = json!(velocity);
    }
    assert_eq!(read(&mut h), expected);
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(read(&mut h), original);
}

#[test]
fn duration_can_convert_sustain_holds_and_optionally_remove_processed_events() {
    use soundcraft_midi::{CtrlEvent, CtrlKind, Note, Sequence};
    use soundcraft_model::{ClipContent, ClipId};

    let (mut h, clip) = roll_harness(&[]);
    let id = ClipId(clip.as_u64().unwrap());
    let read = |app: &SoundApp| {
        let (_, clip) = app.engine.session().find_clip(id).unwrap();
        let ClipContent::Midi { sequence } = &clip.content else { panic!("MIDI clip required") };
        sequence.clone()
    };
    let cc = |tick, channel, number, value| CtrlEvent { tick, channel, kind: CtrlKind::Cc(number), value };
    let base = Note { pitch: 60, velocity: 77, release_velocity: 23, muted: false, channel: 0, start: 0, length: 60 };
    let channel_one = Note { pitch: 62, channel: 1, start: 60, length: 65, ..base };
    let held = Note { pitch: 64, start: 60, length: 65, ..base };
    let held_later = Note { pitch: 65, start: 180, length: 40, ..base };
    let at_pedal_up = Note { pitch: 67, start: 260, length: 140, ..base };
    let unfinished = Note { pitch: 69, start: 525, length: 35, ..base };
    let mut original = Sequence {
        notes: vec![base, channel_one, held, held_later, at_pedal_up, unfinished],
        ctrls: vec![
            cc(100, 0, 64, 127),
            cc(150, 1, 64, 100),
            cc(175, 0, 64, 90),
            cc(200, 0, 1, 80),
            cc(300, 1, 64, 0),
            cc(400, 0, 64, 63),
            cc(450, 0, 64, 65),
            cc(475, 0, 64, 0),
            cc(500, 0, 64, 127),
        ],
        ..Sequence::default()
    };
    original.sort();
    let clip = h.state_mut().engine.session_mut().find_clip_mut(id).unwrap();
    clip.content = ClipContent::Midi { sequence: original.clone() };
    h.run_steps(3);

    let mut expected = original.clone();
    expected.notes[2].length = 340;
    expected.notes[3].length = 220;
    for remove_processed in [false, true] {
        h.get_by_label("Duration settings").click();
        h.run_steps(3);
        if remove_processed {
            h.get_by_role_and_label(Role::CheckBox, "Remove converted sustain events").click();
            h.run_steps(2);
            expected.ctrls.retain(|event| ![100, 175, 400].contains(&event.tick));
        }
        h.get_by_label("Convert sustain to note lengths").click();
        h.run_steps(3);
        assert_eq!(read(h.state()), expected);
        h.state_mut().run("edit.undo", json!({})).unwrap();
        assert_eq!(read(h.state()), original);
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn stopped_hardware_step_input_commits_a_chord_once_then_advances_for_the_next_note() {
    use soundcraft_playback::{Player, midi::MidiInputs};

    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    app.run("track.new", json!({"name": "Step target", "kind": "midi"})).unwrap();
    app.run("track.input", json!({"track": "Step target", "input": "MIDI:2:Fixture keys"})).unwrap();
    let clip = app.run("midi.new_clip", json!({"track": "Step target", "start": 0, "end": 48_000})).unwrap()["clip"].clone();
    app.run("edit.select", json!({"clips": [clip], "start": 0})).unwrap();
    soundcraft_ui_egui::menus::invoke_menu(&mut app, "event.step_input", "Event > MIDI Operations > Step Input...");
    let (player, mut callback) = Player::callback_fixture(app.engine.session_arc());
    let inputs = MidiInputs::with_port_names(Vec::new(), vec!["Fixture keys".into(), "Other port".into()]);
    let feed = std::sync::Arc::clone(inputs.feed());
    let keys = feed.ports().assign("Fixture keys");
    let other = feed.ports().assign("Other port");
    player.set_midi(std::sync::Arc::clone(&feed));
    app.player = Some(player);
    app.midi_inputs = Some(inputs);
    let mut h = Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1024.0, 768.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    h.run_steps(4);
    for (label, value) in [("Step length (ticks)", 960.0), ("Tuplet notes", 3.0), ("In time of", 2.0), ("Gate (%)", 80.0)] {
        h.get_by_role_and_label(Role::SpinButton, label).set_value_accesskit(value);
        h.run_steps(2);
    }
    h.get_by_role_and_label(Role::CheckBox, "Step Input from MIDI").click();
    h.run_steps(2);
    let mut output = vec![0.0; 1024];
    let read = |h: &mut Harness<'_, SoundApp>| h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let cursor = |h: &Harness<'_, SoundApp>| {
        let session = h.state().engine.session();
        session.tempo.samples_to_ticks(session.edit.selection.start, session.sample_rate)
    };
    feed.receive(other, &[0x91, 65, 100]);
    feed.receive(keys, &[0x90, 66, 100]);
    feed.receive(keys, &[0x91, 60, 91]);
    feed.receive(keys, &[0x91, 64, 115]);
    feed.receive(keys, &[0x81, 60, 64]);
    callback(&mut output);
    h.run_steps(2);
    assert_eq!(cursor(&h), 0, "the chord advances only once, after the final key is released");
    assert!(read(&mut h)["notes"].as_array().unwrap().is_empty());

    feed.receive(keys, &[0x91, 64, 0]);
    callback(&mut output);
    h.run_steps(2);
    assert_eq!(cursor(&h), 640);
    feed.receive(keys, &[0x91, 67, 73]);
    feed.receive(keys, &[0x81, 67, 64]);
    callback(&mut output);
    h.run_steps(2);
    let notes = read(&mut h);
    let produced: Vec<_> = notes["notes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|note| {
            (note["pitch"].as_u64().unwrap(), note["start"].as_i64().unwrap(), note["length"].as_i64().unwrap(), note["velocity"].as_u64().unwrap())
        })
        .collect();
    assert_eq!(produced, [(60, 0, 512, 91), (64, 0, 512, 115), (67, 640, 512, 73)]);
    assert_eq!(cursor(&h), 1280);

    // A vanished input cannot leave the next step waiting on a release that will never arrive.
    feed.receive(keys, &[0x91, 71, 90]);
    h.run_steps(2);
    feed.port_lost(keys);
    feed.receive(keys, &[0x91, 72, 82]);
    feed.receive(keys, &[0x81, 72, 64]);
    callback(&mut output);
    h.run_steps(2);
    let after_loss = read(&mut h);
    let notes = after_loss["notes"].as_array().unwrap();
    assert_eq!(notes.len(), 4);
    assert_eq!((notes[3]["pitch"].as_u64(), notes[3]["start"].as_i64()), (Some(72), Some(1280)));
    assert_eq!(cursor(&h), 1920);
    assert!(!h.state().engine.transport.recording && !h.state().is_playing());
}

#[test]
fn midi_step_input_writes_three_eighty_percent_notes_in_two_quarter_steps() {
    let (mut h, clip) = roll_harness(&[]);
    let app = h.state_mut();
    app.run("edit.select", json!({"clips": [clip], "start": 0})).unwrap();
    soundcraft_ui_egui::menus::invoke_menu(app, "event.step_input", "Event > MIDI Operations > Step Input...");
    assert!(app.ui.show_midi_keyboard);
    h.run_steps(5);
    for (label, value) in [("Step length (ticks)", 960.0), ("Tuplet notes", 3.0), ("In time of", 2.0), ("Gate (%)", 80.0)] {
        h.get_by_role_and_label(Role::SpinButton, label).set_value_accesskit(value);
        h.run_steps(2);
    }
    let keys = h.get_by_label("Step input keys").rect();
    let width = keys.width() / 28.0;
    for white in [0_u8, 2, 4] {
        let point = pos2(keys.left() + (f32::from(white) + 0.5) * width, keys.bottom() - 8.0);
        click_roll(&mut h, point, egui::Modifiers::NONE);
    }
    let notes = h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let produced: Vec<_> = notes["notes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| (n["pitch"].as_u64().unwrap(), n["start"].as_i64().unwrap(), n["length"].as_i64().unwrap()))
        .collect();
    assert_eq!(produced, [(48, 0, 512), (52, 640, 512), (55, 1280, 512)]);
    let session = h.state().engine.session();
    assert_eq!(session.tempo.samples_to_ticks(session.edit.selection.start, session.sample_rate), 1920);
}

#[test]
fn velocity_ramp_updates_only_selected_notes_and_interpolates_by_onset() {
    use soundcraft_model::ClipId;
    let (mut h, clip) = roll_harness(&[60, 62, 64, 67, 69]);
    let read = |h: &mut Harness<'_, SoundApp>| h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let original = read(&mut h);
    let id = ClipId(clip.as_u64().unwrap());
    h.state_mut().midi.selected = [1, 2, 3].map(|index| midi_editor::NoteRef { clip: id, index }).to_vec();
    h.state_mut().ui.show_midi_ops = true;
    h.run_steps(3);
    h.get_by_role_and_label(Role::ComboBox, "Operation").click();
    h.run_steps(3);
    h.get_by_label("velocity ramp").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::SpinButton, "Start velocity").set_value_accesskit(30.0);
    h.get_by_role_and_label(Role::SpinButton, "End velocity").set_value_accesskit(90.0);
    h.run_steps(2);
    h.get_by_label("Apply").click();
    h.run_steps(3);

    let mut expected = original.clone();
    for (index, velocity) in [(1, 30), (2, 60), (3, 90)] {
        expected["notes"][index]["velocity"] = json!(velocity);
    }
    assert_eq!(read(&mut h), expected);
    assert_eq!(h.state().midi.selected.iter().map(|note| note.index).collect::<Vec<_>>(), [1, 2, 3]);
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(read(&mut h), original);
}

#[test]
fn select_chord_voice_then_velocity_edits_only_the_chosen_extremes() {
    let (mut h, clip) = roll_harness(&[]);
    for (start, pitch) in [(240, 48), (240, 55), (240, 60), (960, 65), (960, 69), (960, 72), (1920, 76)] {
        h.state_mut().run("midi.note_add", json!({"clip": clip, "start_ticks": start, "pitch": pitch, "velocity": 64})).unwrap();
    }
    h.run_steps(3);
    let read = |h: &mut Harness<'_, SoundApp>| h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let original = read(&mut h);
    let mut expected = original.clone();
    for (action, indices, button, velocity) in [("Highest notes", [2_usize, 5], "Vel +10", 74), ("Lowest notes", [0, 3], "Vel −10", 54)] {
        h.get_by_label("Select chord voice").click();
        h.run_steps(3);
        h.get_by_label(action).click();
        h.run_steps(3);
        assert_eq!(h.state().midi.selected.iter().map(|note| note.index).collect::<Vec<_>>(), indices);
        h.get_by_label(button).click();
        h.run_steps(3);
        for index in indices {
            expected["notes"][index]["velocity"] = json!(velocity);
        }
        assert_eq!(read(&mut h), expected);
    }
    for _ in 0..2 {
        h.state_mut().run("edit.undo", json!({})).unwrap();
    }
    assert_eq!(read(&mut h), original);
}

#[test]
fn piano_roll_mutes_one_note_and_unmute_restores_the_original_audio() {
    use soundcraft_engine::Engine;
    use soundcraft_model::{ClipContent, ClipId, Insert};
    use soundcraft_time::Range;

    let (mut h, clip) = roll_harness(&[60, 67]);
    let id = ClipId(clip.as_u64().unwrap());
    let owner = h.state_mut().engine.session_mut().track_by_name("Test MIDI").unwrap().id;
    h.state_mut().engine.session_mut().track_mut(owner).unwrap().instrument = Some(Insert::new("subtractive_synth"));
    let range = Range::new(0, 24_000);
    let rendered = |session: &soundcraft_model::Session| soundcraft_mix::render_range(session, range, 173);
    let mut other_only = h.state().engine.session().clone();
    let clip_mut = other_only.track_mut(owner).unwrap().playlist_mut().unwrap().clips.iter_mut().find(|clip| clip.id == id).unwrap();
    let ClipContent::Midi { sequence } = &mut clip_mut.content else { panic!("expected MIDI fixture") };
    let omitted = sequence.notes.remove(0);
    let other_only = rendered(&other_only);
    let original = rendered(h.state().engine.session());
    assert_ne!(other_only, original);
    assert!(other_only.iter().flatten().any(|sample| sample.abs() > 0.001));
    let read = |h: &mut Harness<'_, SoundApp>| h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let original_notes = read(&mut h);
    let toggle = |h: &mut Harness<'_, SoundApp>, label| {
        let point = drawn_note(h, "C3").rect.center();
        h.hover_at(point);
        h.run_steps(2);
        for pressed in [true, false] {
            h.event(Event::PointerButton { pos: point, button: PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE });
            h.run_steps(1);
        }
        h.run_steps(3);
        h.get_by_label(label).click();
        h.run_steps(3);
    };
    toggle(&mut h, "Mute note");
    let mut muted_notes = original_notes.clone();
    muted_notes["notes"][0]["muted"] = json!(true);
    assert_eq!(read(&mut h), muted_notes);
    assert_eq!(rendered(h.state().engine.session()), other_only);

    let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-muted-note").unwrap();
    let path = folder.join("Muted note.scraft");
    h.state_mut().run("session.save_as", json!({"path": path})).unwrap();
    let mut engine = Engine::default();
    engine.execute("session.open", &json!({"path": path})).unwrap();
    let mut reopened = SoundApp::new(engine, None, Services::default());
    reopened.ui.show_midi_editor = true;
    reopened.run("edit.select", json!({"clips": [clip]})).unwrap();
    *h.state_mut() = reopened;
    h.run_steps(4);
    assert_eq!(read(&mut h), muted_notes);
    assert_eq!(rendered(h.state().engine.session()), other_only);
    toggle(&mut h, "Unmute note");
    assert_eq!(read(&mut h), original_notes);
    assert_eq!(rendered(h.state().engine.session()), original);
    println!("Unmuted pitch {} at tick {} with velocity {} and identical PCM", omitted.pitch, omitted.start, omitted.velocity);
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn piano_roll_splits_a_sustained_note_at_the_pointer_and_undoes_both_halves() {
    let (mut h, clip) = roll_harness(&[]);
    for (pitch, start, length) in [(60, 240, 720), (67, 1500, 120)] {
        h.state_mut()
            .run(
                "midi.note_add",
                json!({
                    "clip": clip, "pitch": pitch, "start_ticks": start, "length_ticks": length, "velocity": 81, "channel": 3,
                }),
            )
            .unwrap();
    }
    h.run_steps(3);
    let read = |h: &mut Harness<'_, SoundApp>| h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let original = read(&mut h);
    let midpoint = drawn_note(&h, "C3").rect.center();
    h.hover_at(midpoint);
    h.run_steps(2);
    for pressed in [true, false] {
        h.event(Event::PointerButton { pos: midpoint, button: PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE });
        h.run_steps(1);
    }
    // The popup measures its contents before exposing a visible menu item.
    h.run_steps(3);
    h.get_by_label("Split note here").click();
    h.run_steps(3);
    let mut left = original["notes"][0].clone();
    let mut right = left.clone();
    left["length"] = json!(360);
    right["start"] = json!(600);
    right["length"] = json!(360);
    assert_eq!(read(&mut h), json!({"notes": [left, right, original["notes"][1]]}));
    assert_eq!(h.state().midi.selected.iter().map(|note| note.index).collect::<Vec<_>>(), [0, 1]);
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(read(&mut h), original);
}

#[test]
fn scale_degree_transpose_uses_the_key_at_each_selected_notes_attack() {
    use soundcraft_model::ClipId;
    let (mut h, clip) = roll_harness(&[62, 64, 66, 69]);
    let read = |h: &mut Harness<'_, SoundApp>| h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let original = read(&mut h);
    let app = h.state_mut();
    let session = app.engine.session();
    let change = session.tempo.tick_to_samples(480, session.sample_rate);
    app.run("event.add_key_change", json!({"key": "C major", "at": 0})).unwrap();
    app.run("event.add_key_change", json!({"key": "G major", "at": change})).unwrap();
    let id = ClipId(clip.as_u64().unwrap());
    app.midi.selected = [0, 1, 2].map(|index| midi_editor::NoteRef { clip: id, index }).to_vec();
    app.ui.show_midi_ops = true;
    h.run_steps(3);
    h.get_by_role_and_label(Role::ComboBox, "Operation").click();
    h.run_steps(3);
    h.get_by_label("transpose").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::RadioButton, "Scale degrees").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::SpinButton, "Scale degree shift").set_value_accesskit(1.0);
    h.run_steps(2);
    h.get_by_label("Apply").click();
    h.run_steps(3);

    let mut expected = original.clone();
    for (index, pitch) in [(0_usize, 64), (1, 65), (2, 67)] {
        expected["notes"][index]["pitch"] = json!(pitch);
    }
    assert_eq!(read(&mut h), expected);
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(read(&mut h), original);
}

#[test]
fn groove_quantize_reuses_the_selected_performances_timing_on_selected_notes() {
    use soundcraft_model::ClipId;

    let (mut h, source) = roll_harness(&[]);
    let target;
    {
        let app = h.state_mut();
        target = app.run("midi.new_clip", json!({"track": "Test MIDI", "start": 96_000, "end": 144_000})).unwrap()["clip"].clone();
        for (clip, hits) in [(&source, [(60, 12), (64, 217), (67, 503)]), (&target, [(60, 5), (64, 238), (67, 455)])] {
            for (pitch, start) in hits {
                app.run("midi.note_add", json!({"clip": clip, "pitch": pitch, "start_ticks": start, "length_ticks": 90})).unwrap();
            }
        }
        app.ui.show_midi_ops = true;
    }
    h.run_steps(4);
    h.get_by_role_and_label(Role::ComboBox, "Operation").click();
    h.run_steps(3);
    h.get_by_label("groove quantize").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::TextInput, "New groove name").click();
    h.step();
    h.event(Event::Text("Studio take".to_owned()));
    h.run_steps(2);
    h.get_by_label("Save Groove from Selected Clip").click();
    h.run_steps(3);
    assert_eq!(soundcraft_engine::cmd::groove_names(h.state().engine.session()), ["Studio take"]);

    h.state_mut().run("edit.select", json!({"clips": [target]})).unwrap();
    h.run_steps(4);
    let id = ClipId(target.as_u64().unwrap());
    h.state_mut().midi.selected = [0, 1].map(|index| midi_editor::NoteRef { clip: id, index }).to_vec();
    let original = h.state_mut().run("midi.notes", json!({"clip": target})).unwrap();
    h.run_steps(2);
    h.get_by_label("Apply Groove").click();
    h.run_steps(3);
    let mut expected = original.clone();
    expected["notes"][0]["start"] = json!(12);
    expected["notes"][1]["start"] = json!(217);
    assert_eq!(h.state_mut().run("midi.notes", json!({"clip": target})).unwrap(), expected);
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(h.state_mut().run("midi.notes", json!({"clip": target})).unwrap(), original);
}

#[test]
fn groove_recall_reloads_two_sets_of_sliders_and_applies_their_edits() {
    use egui_kittest::kittest::NodeT;
    use soundcraft_model::{ClipId, Session};

    let (mut h, source) = roll_harness(&[]);
    let (target, doc) = {
        let app = h.state_mut();
        let target = app.run("midi.new_clip", json!({"track": "Test MIDI", "start": 96_000, "end": 144_000})).unwrap()["clip"].clone();
        for (clip, tick, length, velocity) in [(&source, 24, 120, 100), (&target, 0, 60, 60), (&target, 240, 90, 81)] {
            app.run("midi.note_add", json!({"clip": clip, "pitch": 60, "start_ticks": tick, "length_ticks": length, "velocity": velocity})).unwrap();
        }
        for (name, comment, strength, duration, velocity) in
            [("Soft take", "Rounder accents", 25, 100, 50), ("Firm take", "Shorter notes", 75, 25, 100)]
        {
            app.run("event.groove_extract", json!({
                "clip": source, "name": name, "comment": comment, "strength": strength, "duration_strength": duration, "velocity_strength": velocity,
            })).unwrap();
        }
        (target, app.engine.session().to_json().unwrap())
    };
    let mut reopened = SoundApp::new(soundcraft_engine::Engine::new(Session::from_json(&doc).unwrap()), None, Services::default());
    reopened.run("edit.select", json!({"clips": [target]})).unwrap();
    reopened.ui.show_midi_editor = true;
    reopened.ui.show_midi_ops = true;
    reopened.ops.midi_op = "groove quantize".into();
    *h.state_mut() = reopened;
    h.run_steps(5);

    let id = ClipId(target.as_u64().unwrap());
    let labels = ["Strength %", "Groove duration %", "Groove velocity %"];
    let sliders =
        |h: &Harness<'_, SoundApp>| labels.map(|label| h.get_by_role_and_label(Role::Slider, label).accesskit_node().numeric_value().unwrap());
    let select = |h: &mut Harness<'_, SoundApp>, name: &str| {
        h.get_by_role_and_label(Role::ComboBox, "Saved groove").click();
        h.run_steps(3);
        h.get_by_label(name).click();
        h.run_steps(3);
    };
    let read = |h: &mut Harness<'_, SoundApp>| h.state_mut().run("midi.notes", json!({"clip": target})).unwrap();
    let original = read(&mut h);
    assert_eq!(sliders(&h), [100.0, 0.0, 0.0]);
    h.get_by_role_and_label(Role::CheckBox, "Recall saved groove settings").click();
    h.run_steps(3);

    for (name, comment, strengths, (start, duration, velocity)) in
        [("Soft take", "Rounder accents", [25.0, 100.0, 50.0], (6, 120, 80)), ("Firm take", "Shorter notes", [75.0, 25.0, 100.0], (18, 75, 100))]
    {
        select(&mut h, name);
        h.get(by().role(Role::Label).value(comment));
        assert_eq!(sliders(&h), strengths);
        h.state_mut().midi.selected = vec![midi_editor::NoteRef { clip: id, index: 0 }];
        h.run_steps(2);
        h.get_by_label("Apply Groove").click();
        h.run_steps(3);
        let mut expected = original.clone();
        expected["notes"][0]["start"] = json!(start);
        expected["notes"][0]["length"] = json!(duration);
        expected["notes"][0]["velocity"] = json!(velocity);
        assert_eq!(read(&mut h), expected);
        h.state_mut().run("edit.undo", json!({})).unwrap();
        assert_eq!(read(&mut h), original);
    }
    h.get_by_role_and_label(Role::CheckBox, "Recall saved groove settings").click();
    h.run_steps(3);
    for (label, value) in labels.into_iter().zip([50.0, 0.0, 0.0]) {
        h.get_by_role_and_label(Role::Slider, label).set_value_accesskit(value);
        h.run_steps(2);
    }
    select(&mut h, "Soft take");
    assert_eq!(sliders(&h), [50.0, 0.0, 0.0]);
    h.state_mut().midi.selected = vec![midi_editor::NoteRef { clip: id, index: 0 }];
    h.run_steps(2);
    h.get_by_label("Apply Groove").click();
    h.run_steps(3);
    let mut expected = original.clone();
    expected["notes"][0]["start"] = json!(12);
    assert_eq!(read(&mut h), expected);
}

#[test]
fn midi_event_list_shows_only_cc_then_restores_notes_without_changing_playback() {
    use soundcraft_engine::Engine;
    use soundcraft_midi::{CtrlEvent, CtrlKind, Note, Sequence, SysExEvent};
    use soundcraft_model::{ChannelFormat, Clip, ClipContent, Insert, Session, TrackKind};
    use soundcraft_time::Range;

    // Original fixture: one sounding note, two control changes, a bend and a SysEx test packet.
    let events = Sequence {
        notes: vec![Note { pitch: 60, velocity: 83, release_velocity: 46, muted: false, channel: 0, start: 0, length: 960 }],
        ctrls: vec![
            CtrlEvent { tick: 120, channel: 0, kind: CtrlKind::Cc(1), value: 54 },
            CtrlEvent { tick: 240, channel: 0, kind: CtrlKind::PitchBend, value: 1024 },
            CtrlEvent { tick: 360, channel: 0, kind: CtrlKind::Cc(64), value: 110 },
        ],
        sysex: vec![SysExEvent { tick: 480, status: 0xf0, data: vec![0x7d, 0xf7] }],
    };
    let mut session = Session::default();
    let track = session.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Event filter fixture"));
    let id = session.new_clip_id();
    let track = session.track_mut(track).unwrap();
    track.instrument = Some(Insert::new("subtractive_synth"));
    track.playlist_mut().unwrap().clips.push(Clip::midi(id, "Authored MIDI", 0, 48_000, events.clone()));
    session.edit.selected_clips.push(id);
    let range = Range::new(0, 32_000);
    let baseline = soundcraft_mix::render_range(&session, range, 512);
    assert!(baseline.iter().flatten().any(|sample| sample.abs() > 0.001));

    let mut app = SoundApp::new(Engine::new(session), None, Services::default());
    let persisted = app.engine.session().to_json().unwrap();
    app.run("window.event_list", json!({})).unwrap();
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(5);
    let visible = |h: &Harness<'_, SoundApp>, value: &str| h.query(by().role(Role::Label).value(value)).is_some();
    for value in ["C3", "CC 1", "Pitch Bend", "CC 64", "System Exclusive"] {
        assert!(visible(&h, value), "expected {value} before filtering");
    }
    let assert_unchanged = |h: &Harness<'_, SoundApp>| {
        let session = h.state().engine.session();
        let ClipContent::Midi { sequence } = &session.find_clip(id).unwrap().1.content else { panic!("MIDI clip required") };
        assert_eq!(sequence, &events);
        assert_eq!(session.to_json().unwrap(), persisted);
        assert!(!h.state().engine.is_dirty());
        assert_eq!(soundcraft_mix::render_range(session, range, 512), baseline);
    };

    h.get_by_role_and_label(Role::ComboBox, "Event type").click();
    h.run_steps(3);
    h.get_by_label("Control Changes (CC)").click();
    h.run_steps(3);
    for value in ["CC 1", "CC 64"] {
        assert!(visible(&h, value), "expected {value} in the CC filter");
    }
    for value in ["C3", "Pitch Bend", "System Exclusive"] {
        assert!(!visible(&h, value), "unexpected {value} in the CC filter");
    }
    assert_unchanged(&h);

    h.get_by_label("Clear Filter").click();
    h.run_steps(3);
    for value in ["C3", "CC 1", "Pitch Bend", "CC 64", "System Exclusive"] {
        assert!(visible(&h, value), "expected {value} after clearing the filter");
    }
    assert_unchanged(&h);
}

#[test]
fn event_list_types_three_note_values_in_one_edit_and_keeps_row_identity_when_sorted() {
    use soundcraft_engine::Engine;
    use soundcraft_midi::{CtrlEvent, CtrlKind, Note, Sequence, SysExEvent};
    use soundcraft_model::{ChannelFormat, Clip, ClipContent, Session, TrackKind};

    // Original synthetic phrase with distinct note identities and interleaved non-note events.
    let first = Note { pitch: 60, velocity: 81, release_velocity: 41, muted: false, channel: 3, start: 24, length: 90 };
    let second = Note { pitch: 64, velocity: 97, release_velocity: 59, muted: false, channel: 5, start: 192, length: 72 };
    let original = Sequence {
        notes: vec![first, second],
        ctrls: vec![CtrlEvent { kind: CtrlKind::Cc(64), tick: 120, channel: 3, value: 100 }],
        sysex: vec![SysExEvent { tick: 240, status: 0xf0, data: vec![0x7d, 0xf7] }],
    };
    let mut session = Session::default();
    let track = session.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Typed edit fixture"));
    let id = session.new_clip_id();
    session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::midi(id, "Typed phrase", 0, 48_000, original.clone()));
    session.edit.selected_clips.push(id);
    let mut app = SoundApp::new(Engine::new(session), None, Services::default());
    app.midi.selected = [0, 1].map(|index| midi_editor::NoteRef { clip: id, index }).to_vec();
    app.run("window.event_list", json!({})).unwrap();
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    let read = |h: &Harness<'_, SoundApp>| {
        let (_, clip) = h.state().engine.session().find_clip(id).unwrap();
        let ClipContent::Midi { sequence } = &clip.content else { panic!("MIDI clip required") };
        sequence.clone()
    };
    h.get_by_role_and_label(Role::Button, "Edit note C3 at tick 24").click();
    h.run_steps(3);
    let type_field = |h: &mut Harness<'_, SoundApp>, label: &str, text: &str| {
        h.get_by_role_and_label(Role::TextInput, label).click();
        h.run_steps(2);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.step();
        h.event(Event::Text(text.to_owned()));
        h.run_steps(2);
    };
    type_field(&mut h, "Note start (ticks)", "360");
    type_field(&mut h, "Note pitch (MIDI number)", "130");
    type_field(&mut h, "Note duration (ticks)", "144");
    h.get_by_label("Apply Note Edit").click();
    h.run_steps(3);
    assert_eq!(read(&h), original);
    h.get(by().role(Role::Label).value("Enter a MIDI pitch from 0 to 127."));

    type_field(&mut h, "Note pitch (MIDI number)", "67");
    h.get_by_label("Apply Note Edit").click();
    h.run_steps(3);
    let mut expected = original.clone();
    expected.notes = vec![second, Note { pitch: 67, start: 360, length: 144, ..first }];
    assert_eq!(read(&h), expected);
    assert_eq!(h.state().midi.selected.iter().map(|note| note.index).collect::<Vec<_>>(), [1, 0]);
    let earlier = h.get_by_role_and_label(Role::Button, "Edit note E3 at tick 192").rect();
    let moved = h.get_by_role_and_label(Role::Button, "Edit note G3 at tick 360").rect();
    assert!(earlier.top() < moved.top());

    h.state_mut().run("edit.undo", json!({})).unwrap();
    h.run_steps(3);
    assert_eq!(read(&h), original);
    assert!(h.query_by_role_and_label(Role::Button, "Edit note G3 at tick 360").is_none());

    h.get_by_role_and_label(Role::Button, "Edit note C3 at tick 24").click();
    h.run_steps(3);
    type_field(&mut h, "Note duration (ticks)", "200");
    h.state_mut().run("midi.note_edit", json!({"clip": id.0, "index": 1, "start_ticks": 12})).unwrap();
    let externally_edited = read(&h);
    h.run_steps(2);
    h.get_by_label("Apply Note Edit").click();
    h.run_steps(3);
    assert_eq!(read(&h), externally_edited);
    h.get(by().role(Role::Label).value("The clip's notes changed. Reopen the note to edit it."));
}

#[test]
fn piano_roll_draws_then_moves_cc1_points_without_touching_notes_or_other_controllers() {
    use soundcraft_midi::{CtrlEvent, CtrlKind};
    use soundcraft_model::{ClipContent, ClipId};

    let (mut h, clip) = roll_harness(&[60, 64]);
    let id = ClipId(clip.as_u64().unwrap());
    let cc = |tick, channel, number, value| CtrlEvent { tick, channel, kind: CtrlKind::Cc(number), value };
    let (_, initial) = h.state().engine.session().find_clip(id).unwrap();
    let ClipContent::Midi { sequence } = &initial.content else { panic!("MIDI clip required") };
    // Synthetic control events on a second lane and on a second channel.
    let mut original = sequence.clone();
    original.ctrls = vec![cc(360, 0, 7, 77), cc(480, 1, 1, 25)];
    h.state_mut().engine.session_mut().find_clip_mut(id).unwrap().content = ClipContent::Midi { sequence: original.clone() };
    h.state_mut().run("edit.tool", json!({"tool": "pencil"})).unwrap();
    h.state_mut().run("ui.set", json!({"midi_controller_pencil_ms": 125})).unwrap();
    h.run_steps(3);
    h.get_by_role_and_label(Role::ComboBox, "Piano roll grid").click();
    h.run_steps(3);
    h.get_by_label("1/16 note").click();
    h.run_steps(3);
    h.get_by_label("Piano roll view").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::CheckBox, "Show MIDI controller lane").click();
    h.run_steps(2);
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    let plot = h.get_by_role_and_label(Role::Canvas, "MIDI controller points").rect();
    let point = |tick, value| pos2(plot.left() + plot.width() * tick as f32 / 3840.0, plot.bottom() - plot.height() * value as f32 / 127.0);
    let drag = |h: &mut Harness<'_, SoundApp>, from, to| {
        for event in [Event::PointerMoved(from), button(from, true), Event::PointerMoved(to), button(to, false)] {
            h.event(event);
            h.step();
        }
        h.run_steps(3);
    };
    let read = |h: &Harness<'_, SoundApp>| {
        let (_, clip) = h.state().engine.session().find_clip(id).unwrap();
        let ClipContent::Midi { sequence } = &clip.content else { panic!("MIDI clip required") };
        sequence.clone()
    };
    drag(&mut h, point(240, 30), point(720, 90));
    let mut drawn = original.clone();
    drawn.ctrls = vec![cc(240, 0, 1, 30), cc(360, 0, 7, 77), cc(480, 1, 1, 25), cc(480, 0, 1, 60), cc(720, 0, 1, 90)];
    assert_eq!(read(&h), drawn);

    drag(&mut h, point(480, 60), point(960, 100));
    let mut moved = original.clone();
    moved.ctrls = vec![cc(240, 0, 1, 30), cc(360, 0, 7, 77), cc(480, 1, 1, 25), cc(720, 0, 1, 90), cc(960, 0, 1, 100)];
    assert_eq!(read(&h), moved);
    check_edited_controller_playback(read(&h));

    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(read(&h), drawn);
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(read(&h), original);
}

fn check_edited_controller_playback(sequence: soundcraft_midi::Sequence) {
    use soundcraft_dsp::{Plugin, PluginInfo};
    use soundcraft_mix::{INSTRUMENT_SLOT, MixEngine, PreparedInstance};
    use soundcraft_model::{ChannelFormat, Clip, Insert, Session, TrackKind};
    use std::sync::{Arc, Mutex};

    type Event = (usize, [u8; 3]);
    struct Trace {
        inner: Box<dyn Plugin>,
        events: Arc<Mutex<Vec<Event>>>,
    }

    impl Plugin for Trace {
        fn info(&self) -> &'static PluginInfo {
            self.inner.info()
        }
        fn prepare(&mut self, rate: f32, max_block: usize, channels: usize) {
            self.inner.prepare(rate, max_block, channels);
        }
        fn reset(&mut self) {
            self.inner.reset();
        }
        fn set_param(&mut self, id: &str, value: f32) -> bool {
            self.inner.set_param(id, value)
        }
        fn param(&self, id: &str) -> Option<f32> {
            self.inner.param(id)
        }
        fn process(&mut self, audio: &mut [Vec<f32>], frames: usize) {
            self.inner.process(audio, frames);
        }
        fn midi(&mut self, offset: usize, message: [u8; 3]) {
            if message[0] & 0xf0 == 0xb0 && matches!(message[1], 1 | 7) {
                self.events.lock().unwrap().push((offset, message));
            }
        }
    }

    let mut session = Session::default();
    let track = session.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Edited controller playback"));
    let clip = session.new_clip_id();
    let instrument = "clap:test.cc-trace";
    let owner = session.track_mut(track).unwrap();
    owner.instrument = Some(Insert::new(instrument));
    owner.playlist_mut().unwrap().clips.push(Clip::midi(clip, "Edited controls", 0, 96_000, sequence));
    const BLOCK: usize = 512;
    let events = Arc::new(Mutex::new(Vec::new()));
    let trace = Trace { inner: soundcraft_dsp::create("gain").unwrap(), events: Arc::clone(&events) };
    let mut mixer = MixEngine::new(48_000.0, BLOCK);
    mixer.set_external_instances(true);
    mixer.adopt(vec![PreparedInstance { track, slot: INSTRUMENT_SLOT, id: instrument.into(), ch: 2, plugin: Box::new(trace) }]);
    let mut audio = vec![vec![0.0; BLOCK]; 2];
    let mut heard = Vec::new();
    for start in (0..25_000).step_by(BLOCK) {
        mixer.render(&session, start, BLOCK, &mut audio);
        heard.extend(events.lock().unwrap().drain(..).map(|(offset, message)| (start + offset as i64, message[1], message[2])));
    }
    assert_eq!(heard, [(6_000, 1, 30), (9_000, 7, 77), (12_000, 1, 25), (18_000, 1, 90), (24_000, 1, 100)]);
}

#[test]
fn controller_pencil_preference_changes_density_of_the_same_half_second_gesture() {
    use soundcraft_midi::{CtrlEvent, CtrlKind};
    use soundcraft_model::{ClipContent, ClipId};
    use soundcraft_ui_egui::preferences::PreferencesPage;

    let (mut h, clip) = roll_harness(&[60, 64]);
    let id = ClipId(clip.as_u64().unwrap());
    let read = |h: &Harness<'_, SoundApp>| {
        let (_, clip) = h.state().engine.session().find_clip(id).unwrap();
        let ClipContent::Midi { sequence } = &clip.content else { panic!("MIDI clip required") };
        sequence.clone()
    };
    // Authored fixture with two notes plus unrelated volume and second-channel modulation events.
    let mut original = read(&h);
    original.ctrls = vec![
        CtrlEvent { tick: 360, channel: 0, kind: CtrlKind::Cc(7), value: 77 },
        CtrlEvent { tick: 480, channel: 1, kind: CtrlKind::Cc(1), value: 25 },
    ];
    h.state_mut().engine.session_mut().find_clip_mut(id).unwrap().content = ClipContent::Midi { sequence: original.clone() };
    h.state_mut().run("edit.tool", json!({"tool": "pencil"})).unwrap();
    h.run_steps(3);
    h.get_by_label("Piano roll view").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::CheckBox, "Show MIDI controller lane").click();
    h.run_steps(2);
    h.key_press(egui::Key::Escape);
    h.run_steps(3);

    let mut expected_live_resolution = 30;
    let mut densities = Vec::new();
    for interval in [10, 50] {
        h.state_mut().ui.preferences_page = PreferencesPage::Midi;
        h.state_mut().run("setup.preferences", json!({"value": true})).unwrap();
        h.run_steps(5);
        h.get_by_role_and_label(Role::SpinButton, "Pencil Resolution for Controller Data").set_value_accesskit(f64::from(interval));
        h.run_steps(2);
        assert_eq!(h.state().ui.midi_controller_pencil_ms, expected_live_resolution, "the draft has not been applied");
        h.get_by_label("OK").click();
        h.run_steps(4);
        assert_eq!(h.state().ui.midi_controller_pencil_ms, interval);
        expected_live_resolution = interval;

        let plot = h.get_by_role_and_label(Role::Canvas, "MIDI controller points").rect();
        let at = |tick, value| pos2(plot.left() + plot.width() * tick as f32 / 3840.0, plot.bottom() - plot.height() * value as f32 / 127.0);
        let first = at(240, 20);
        let end = at(1200, 110);
        for event in [
            Event::PointerMoved(first),
            button(first, true),
            Event::PointerMoved(at(560, 50)),
            Event::PointerMoved(at(880, 80)),
            Event::PointerMoved(end),
            button(end, false),
        ] {
            h.event(event);
            h.step();
        }
        h.run_steps(3);
        let mut actual = read(&h);
        let drawn: Vec<_> = actual.ctrls.iter().filter(|event| event.channel == 0 && event.kind == CtrlKind::Cc(1)).copied().collect();
        actual.ctrls.retain(|event| event.channel != 0 || event.kind != CtrlKind::Cc(1));
        assert_eq!(actual, original);
        let first = drawn.first().unwrap();
        let last = drawn.last().unwrap();
        assert_eq!(((first.tick, first.value), (last.tick, last.value)), ((240, 20), (1200, 110)));

        let s = h.state().engine.session();
        let to_sample = |tick| s.tempo.tick_to_samples(tick, s.sample_rate);
        let start = to_sample(first.tick);
        let duration = to_sample(last.tick) - start;
        assert_eq!(duration, s.sample_rate.samples(0.5));
        let step = s.sample_rate.samples(f64::from(interval) / 1000.0);
        let expected: Vec<_> = (0..=duration / step).map(|index| s.tempo.samples_to_ticks(start + index * step, s.sample_rate)).collect();
        assert_eq!(drawn.iter().map(|event| event.tick).collect::<Vec<_>>(), expected);
        densities.push(drawn.len());

        h.state_mut().run("edit.undo", json!({})).unwrap();
        assert_eq!(read(&h), original);
        h.run_steps(3);
    }
    assert_eq!(densities, [51, 11]);
}

#[test]
fn tab_to_transients_visits_visible_sustain_and_notes_in_both_directions() {
    use soundcraft_midi::{CtrlEvent, CtrlKind};
    use soundcraft_model::{ClipContent, ClipId};

    let (mut h, clip) = roll_harness(&[60, 64]);
    let id = ClipId(clip.as_u64().unwrap());
    let (track, source) = h.state().engine.session().find_clip(id).unwrap();
    let ClipContent::Midi { sequence } = &source.content else { panic!("MIDI clip required") };
    // Original fixture: two notes, sustain on two channels and modulation between note stops.
    let mut original = sequence.clone();
    original.notes[0].start = 240;
    original.notes[1].start = 720;
    let cc = |tick, channel, number, value| CtrlEvent { tick, channel, kind: CtrlKind::Cc(number), value };
    original.ctrls = vec![cc(300, 0, 1, 64), cc(480, 0, 64, 127), cc(600, 1, 64, 127), cc(660, 0, 64, 0)];
    h.state_mut().engine.session_mut().find_clip_mut(id).unwrap().content = ClipContent::Midi { sequence: original.clone() };
    h.state_mut().run("options.tab_to_transient", json!({"value": true})).unwrap();
    h.state_mut().run("edit.select", json!({"tracks": [track.0], "start": 0})).unwrap();
    h.run_steps(3);

    let toggle_lane = |h: &mut Harness<'_, SoundApp>| {
        h.get_by_label("Piano roll view").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::CheckBox, "Show MIDI controller lane").click();
        h.run_steps(2);
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
    };
    toggle_lane(&mut h);
    h.get_by_role_and_label(Role::SpinButton, "Controller number").set_value_accesskit(64.0);
    h.run_steps(3);
    h.get_by_role_and_label(Role::Canvas, "Session").focus();
    h.run_steps(2);
    let history = h.state().engine.undo_history().len();
    let move_to = |h: &mut Harness<'_, SoundApp>, tick, back| {
        h.key_press_modifiers(if back { egui::Modifiers::ALT } else { egui::Modifiers::NONE }, egui::Key::Tab);
        h.run_steps(2);
        let session = h.state().engine.session();
        let position = session.tempo.tick_to_samples(tick, session.sample_rate);
        assert_eq!(session.edit.selection.start, position, "expected tick {tick}");
        assert_eq!(session.edit.playhead, position);
    };
    for tick in [240, 360, 480, 660, 720, 840] {
        move_to(&mut h, tick, false);
    }
    for tick in [720, 660, 480, 360, 240] {
        move_to(&mut h, tick, true);
    }
    toggle_lane(&mut h);
    h.get_by_role_and_label(Role::Canvas, "Session").focus();
    h.run_steps(2);
    for tick in [360, 720] {
        move_to(&mut h, tick, false);
    }
    let (_, clip) = h.state().engine.session().find_clip(id).unwrap();
    assert_eq!(clip.content, ClipContent::Midi { sequence: original });
    assert_eq!(h.state().engine.undo_history().len(), history);
}

#[test]
fn piano_roll_key_names_are_independent_per_track_and_survive_session_reopen() {
    use soundcraft_engine::Engine;

    let (mut h, first) = roll_harness(&[60]);
    h.state_mut().run("track.new", json!({"name": "Layer", "kind": "instrument"})).unwrap();
    let layer = h.state_mut().run("midi.new_clip", json!({"track": "Layer", "start": 0, "end": 48_000})).unwrap()["clip"].clone();
    h.state_mut()
        .run("midi.note_add", json!({"clip": layer, "pitch": 60, "start_ticks": 240, "length_ticks": 360, "velocity": 75, "channel": 4}))
        .unwrap();
    let read = |h: &mut Harness<'_, SoundApp>| -> [serde_json::Value; 2] {
        [&first, &layer].map(|clip| h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap())
    };
    let original_notes = read(&mut h);
    let selected = |h: &mut Harness<'_, SoundApp>, clip: &serde_json::Value| {
        h.state_mut().run("edit.select", json!({"clips": [clip]})).unwrap();
        h.run_steps(4);
    };
    let name = |h: &mut Harness<'_, SoundApp>, value: &str| {
        h.get_by_role_and_label(Role::TextInput, "Piano key name").click();
        h.step();
        h.event(Event::Text(value.to_owned()));
        h.run_steps(2);
        h.get_by_label("Apply Key Name").click();
        h.run_steps(4);
        h.get_by_role_and_label(Role::Button, value);
    };
    let open_from_key = |h: &mut Harness<'_, SoundApp>, label: &str| {
        let at = h.get_by_role_and_label(Role::Button, label).rect().center();
        h.event(Event::PointerMoved(at));
        h.step();
        for pressed in [true, false] {
            h.event(Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE });
            h.step();
        }
        h.run_steps(4);
    };
    selected(&mut h, &first);
    open_from_key(&mut h, "C3");
    name(&mut h, "Kick A");
    selected(&mut h, &layer);
    h.get_by_role_and_label(Role::Button, "C3").click();
    h.run_steps(2);
    h.get_by_label("Piano roll view").click();
    h.run_steps(3);
    h.get_by_label("Name Piano Key…").click();
    h.run_steps(4);
    name(&mut h, "Tom B");
    assert_eq!(read(&mut h), original_notes);

    let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-MIDI-key-names").unwrap();
    let path = folder.join("Named keys.scraft");
    h.state_mut().run("session.save_as", json!({"path": path})).unwrap();
    let mut engine = Engine::default();
    engine.execute("session.open", &json!({"path": path})).unwrap();
    let mut reopened = SoundApp::new(engine, None, Services::default());
    reopened.ui.show_midi_editor = true;
    *h.state_mut() = reopened;
    for (clip, label) in [(&first, "Kick A"), (&layer, "Tom B")] {
        selected(&mut h, clip);
        h.get_by_role_and_label(Role::Button, label);
    }
    assert_eq!(read(&mut h), original_notes);

    open_from_key(&mut h, "Tom B");
    h.get_by_label("Restore Standard Name").click();
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "C3");
    selected(&mut h, &first);
    h.get_by_role_and_label(Role::Button, "Kick A");
    assert_eq!(read(&mut h), original_notes);
    std::fs::remove_dir_all(folder).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn independent_dynamic_start_enters_the_native_loop_without_moving_either_selection() {
    use soundcraft_playback::{Player, midi::MidiInputs};
    use soundcraft_time::Range;
    use std::time::Duration;

    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    app.advance_test_clock(Duration::ZERO);
    app.run("options.link_timeline_edit", json!({"value": false})).unwrap();
    app.run("edit.select", json!({"start": 8_000, "end": 10_000})).unwrap();
    let looped = Range::new(1_200, 3_600);
    app.run("edit.select_timeline", json!({"start": looped.start, "end": looped.end})).unwrap();
    app.run("options.loop_playback", json!({"value": true})).unwrap();
    app.run("options.dynamic_transport", json!({"value": true})).unwrap();
    app.run("window.transport", json!({"value": true})).unwrap();
    let (player, mut callback) = Player::callback_fixture(app.engine.session_arc());
    let inputs = MidiInputs::with_port_names(Vec::new(), Vec::new());
    player.set_midi(std::sync::Arc::clone(inputs.feed()));
    app.player = Some(player);
    app.midi_inputs = Some(inputs);
    let mut h = Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1024.0, 768.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    h.run_steps(4);
    h.get_by_role_and_label(Role::SpinButton, "Playback Start (Samples)").set_value_accesskit(240.0);
    h.run_steps(2);
    assert_eq!(h.state_mut().run("transport.dynamic_start", json!({})).unwrap()["at"], 240);
    h.state_mut().run("transport.play", json!({})).unwrap();
    h.run_steps(1);
    let mut output = vec![0.0; 256];
    callback(&mut output);
    let position = |h: &Harness<'_, SoundApp>| h.state().player.as_ref().unwrap().position();
    let first = position(&h);
    assert!((240..looped.start).contains(&first), "the first rendered block starts ahead of the loop");

    let mut entered = false;
    let mut wrapped = false;
    let mut previous = first;
    for _ in 0..48 {
        callback(&mut output);
        let at = position(&h);
        entered |= at >= looped.start;
        if at < previous {
            wrapped = true;
            assert!((looped.start..looped.end).contains(&at));
            break;
        }
        previous = at;
    }
    assert!(entered && wrapped);
    h.run_steps(2);
    assert!(h.state().player.as_ref().unwrap().is_playing());
    let edit = &h.state().engine.session().edit;
    assert_eq!(edit.selection, Range::new(8_000, 10_000));
    assert_eq!(edit.timeline_selection, looped);
    assert_eq!(h.state_mut().run("transport.dynamic_start", json!({})).unwrap()["at"], 240);
}

#[test]
fn beat_analysis_chooses_the_first_or_loudest_attack_of_each_midi_chord() {
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    app.run("track.new", json!({"name": "Trigger fixture", "kind": "midi"})).unwrap();
    let clip = app.run("midi.new_clip", json!({"track": "Trigger fixture", "start": 4_800, "end": 48_000})).unwrap()["clip"].clone();
    for (at, pitch, velocity) in [(120, 60, 42), (128, 64, 66), (144, 67, 112), (1_200, 69, 95), (1_218, 72, 72)] {
        app.run("midi.note_add", json!({"clip": clip, "pitch": pitch, "start_ticks": at, "length_ticks": 240, "velocity": velocity})).unwrap();
    }
    app.run("edit.select", json!({"tracks": ["Trigger fixture"], "start": 4_800, "end": 48_000})).unwrap();
    app.run("window.beat_detective", json!({"value": true})).unwrap();
    let original = app.engine.session_arc();
    let stamp = |tick| {
        let at = original.tempo.samples_to_ticks(4_800, original.sample_rate);
        original.tempo.tick_to_samples(at + tick, original.sample_rate)
    };
    let mut h = Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1024.0, 768.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    h.run_steps(4);
    h.get_by_label("Analyze").click();
    h.run_steps(2);
    let report = |h: &Harness<'_, SoundApp>| serde_json::from_str::<serde_json::Value>(&h.state().ops.beat_result).unwrap();
    assert_eq!(report(&h)["beats"], json!([stamp(120), stamp(1_200)]));
    h.get_by_role_and_label(Role::ComboBox, "MIDI Chord Trigger").click();
    h.run_steps(2);
    h.get_by_label("Loudest Note").click();
    h.run_steps(2);
    h.get_by_label("Analyze").click();
    h.run_steps(2);
    assert_eq!(report(&h)["beats"], json!([stamp(144), stamp(1_200)]));
    assert_eq!(report(&h)["count"], 2);
    assert!(std::sync::Arc::ptr_eq(&h.state().engine.session_arc(), &original));
}
