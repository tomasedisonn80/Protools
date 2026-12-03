use egui::{Event, Id, PointerButton, Pos2, RawInput, Rect, accesskit::Role, pos2, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_ui_egui::{Services, SoundApp, midi_editor};

fn frame(ctx: &egui::Context, app: &mut SoundApp, events: Vec<Event>) {
    let raw = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0))), events, ..Default::default() };
    ctx.run_ui(raw, |ui| {
        app.logic(ui.ctx());
        app.ui(ui);
    })
    .textures_delta
    .clear();
}

/// The MIDI editor's last laid-out body rectangle, stored by the dock.
fn panel(ctx: &egui::Context) -> Rect {
    ctx.data(|data| data.get_temp::<Rect>(Id::unique("soundcraft-midi-body"))).unwrap()
}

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
    use soundcraft_model::{ClipContent, Tool};

    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    app.ui.show_midi_editor = true;
    let created = app.run("midi.new_clip", json!({"track": "Keys", "start": 0, "length": 96000})).unwrap();
    let clip = created["clip"].as_u64().unwrap();
    app.run("edit.select", json!({"clips": [clip]})).unwrap();
    let ctx = egui::Context::default();
    soundcraft_ui_egui::framework::install_headless(&ctx);
    for _ in 0..6 {
        frame(&ctx, &mut app, vec![]);
    }
    let body = panel(&ctx);
    let point = pos2(body.left() + 200.0, body.top() + 60.0);
    for tool in Tool::ALL.into_iter().filter(|tool| *tool != Tool::Pencil).chain([Tool::Pencil]) {
        app.run("edit.tool", json!({"tool": tool.id()})).unwrap();
        let before = app.engine.session().clone();
        frame(&ctx, &mut app, vec![Event::PointerMoved(point)]);
        frame(&ctx, &mut app, vec![button(point, true)]);
        frame(&ctx, &mut app, vec![button(point, false)]);
        let (_, edited) = app.engine.session().find_clip(soundcraft_model::ClipId(clip)).unwrap();
        let ClipContent::Midi { sequence } = &edited.content else { panic!("MIDI clip required") };
        if tool == Tool::Pencil {
            assert_eq!(sequence.notes.len(), 1);
            app.run("edit.undo", json!({})).unwrap();
        }
        assert!(*app.engine.session() == before, "{tool:?} click must not change the session");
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
fn spelling_switch_renames_black_keys_without_editing_midi() {
    let (mut h, clip) = roll_harness(&[61]);
    let original_notes = h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let sharp = h.get_by_value("C#3").rect();
    h.get_by_label("Piano roll view").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::CheckBox, "Spell notes with flats").click();
    h.run_steps(3);
    let flat = h.get_by_value("D♭3").rect();
    assert!(sharp.intersects(flat));
    assert!(h.query_by_value("C#3").is_none());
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
    let start_height = h.get_by_value("G#3").rect().height();
    let before = h.state().engine.session().edit.zoom;
    h.get_by_label("Piano roll view").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Slider, "Pitch row height").set_value_accesskit(30.0);
    h.run_steps(3);
    assert!(h.get_by_value("G#3").rect().height() > start_height);
    h.get_by_label("Fit pitches").click();
    h.run_steps(3);
    let low = h.get_by_value("C3").rect();
    let high = h.get_by_value("E4").rect();
    assert!(high.bottom() < low.top());
    assert_eq!(h.state().engine.session().edit.zoom, before);

    pencil_note(&mut h, low);
    let notes = h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    assert_eq!(notes["notes"].as_array().unwrap().iter().filter(|note| note["pitch"] == 60).count(), 2);
}

#[test]
fn used_pitch_mode_removes_unused_rows_and_accepts_notes_in_a_new_row() {
    let (mut h, clip) = roll_harness(&[60, 64, 67]);
    h.get_by_value("F3");
    h.get_by_label("Piano roll view").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::CheckBox, "Show used pitches only").click();
    h.run_steps(2);
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(h.query_by_value("F3").is_none());
    let c = h.get_by_value("C3").rect();
    let e = h.get_by_value("E3").rect();
    let g = h.get_by_value("G3").rect();
    assert!(g.bottom() <= e.top() && e.bottom() <= c.top());
    h.state_mut().run("midi.note_add", json!({"clip": clip, "pitch": 65, "start_ticks": 960, "length_ticks": 120})).unwrap();
    h.run_steps(3);
    let f = h.get_by_value("F3").rect();
    assert!(g.bottom() <= f.top() && f.bottom() <= c.top());
    pencil_note(&mut h, f);
    let notes = h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    assert_eq!(notes["notes"].as_array().unwrap().iter().filter(|note| note["pitch"] == 65).count(), 2);
}

fn note_colors(h: &Harness<'_, SoundApp>, pitches: &[&str]) -> Vec<egui::Color32> {
    pitches
        .iter()
        .map(|name| {
            let key = h.get_by_value(name).rect();
            h.output()
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) => Some(rect),
                    _ => None,
                })
                .find(|rect| rect.rect.left() > key.right() && rect.rect.bottom() < key.bottom() && rect.rect.top() > key.top())
                .unwrap()
                .fill
        })
        .collect()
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
fn each_pencil_note_uses_the_current_insertion_velocity() {
    let (mut h, clip) = roll_harness(&[61]);
    for (pitch, velocity) in [("C3", 30.0), ("D3", 90.0)] {
        h.get_by_role_and_label(Role::SpinButton, "New note velocity").set_value_accesskit(velocity);
        h.run_steps(2);
        let row = h.get_by_value(pitch).rect();
        pencil_note(&mut h, row);
    }
    let notes = h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    let note_velocity =
        |pitch: u8| notes["notes"].as_array().unwrap().iter().find(|note| note["pitch"] == pitch).unwrap()["velocity"].as_u64().unwrap();
    assert_eq!((note_velocity(60), note_velocity(61), note_velocity(62)), (30, 20, 90));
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
