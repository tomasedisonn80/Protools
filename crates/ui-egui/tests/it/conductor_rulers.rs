use egui::{Event, Key, Modifiers, PointerButton, Pos2, Shape, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_ui_egui::{Services, SoundApp};

fn harness(args: &[(&str, serde_json::Value)]) -> Harness<'static, SoundApp> {
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    for (command, params) in args {
        app.run(command, params.clone()).unwrap();
    }
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    h
}

fn tempo_harness() -> Harness<'static, SoundApp> {
    harness(&[
        ("view.zoom_set", json!({"samples_per_px": 100.0})),
        ("view.ruler", json!({"ruler": "tempo", "visible": true})),
        ("view.ruler_tempo_editor", json!({"value": true})),
        ("event.tempo", json!({"at": 24_000, "bpm": 120.0})),
        ("event.tempo", json!({"at": 48_000, "bpm": 122.0})),
        ("event.tempo", json!({"at": 72_000, "bpm": 118.0})),
        ("event.tempo", json!({"at": 96_000, "bpm": 190.0})),
        ("view.nudge", json!({"value": "1/16"})),
    ])
}

fn press(h: &mut Harness<'_, SoundApp>, key: Key, modifiers: Modifiers) {
    for pressed in [true, false] {
        h.event(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers });
        h.run_steps(1);
    }
}

fn mouse(h: &mut Harness<'_, SoundApp>, at: Pos2, pressed: bool) {
    h.event(Event::PointerMoved(at));
    h.event(Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
    h.run_steps(1);
}

#[test]
fn zooming_and_panning_bpm_changes_only_vertical_graph_coordinates() {
    let mut h = tempo_harness();
    let original = h.state().engine.session_arc();
    let before = h.get_by_label("Tempo Editor, 0 events selected").rect();
    let event = |h: &Harness<'_, SoundApp>, bpm: &str| h.get_by_label_contains(bpm).rect().center();
    let close_a = event(&h, "120.0 BPM at 1| 2");
    let close_b = event(&h, "122.0 BPM at 1| 3");
    // Zoom around the two BPM values with the graph's pointer anchor.
    h.event(Event::PointerMoved(close_a));
    h.run_steps(1);
    h.event(Event::Zoom(2.0));
    h.run_steps(2);
    let zoomed_a = event(&h, "120.0 BPM at 1| 2");
    let zoomed_b = event(&h, "122.0 BPM at 1| 3");
    assert!((zoomed_a.y - zoomed_b.y).abs() > (close_a.y - close_b.y).abs());
    assert_eq!((zoomed_a.x, zoomed_b.x), (close_a.x, close_b.x));

    for _ in 0..4 {
        h.get_by_label("Scroll BPM Up").click();
        h.run_steps(2);
    }
    let distant = event(&h, "190.0 BPM at");
    assert!(before.contains(distant));
    assert_eq!(h.state().engine.session().edit.zoom, original.edit.zoom);
    assert_eq!(h.state().engine.session().tempo, original.tempo);
}

#[test]
fn drawing_a_tempo_selection_then_dragging_scales_only_that_group_and_undo_restores_it() {
    let mut h = tempo_harness();
    let originals = h.state().engine.session().tempo.tempos().to_vec();
    let a = h.get_by_label_contains("120.0 BPM at 1| 2").rect().center();
    let b = h.get_by_label_contains("118.0 BPM at").rect().center();
    let start = a - vec2(20.0, 15.0);
    let end = b + vec2(20.0, 12.0);
    mouse(&mut h, start, true);
    h.event(Event::PointerMoved(end));
    h.run_steps(1);
    mouse(&mut h, end, false);
    h.run_steps(2);
    assert_eq!(h.state().edit_layout.tempo_editor.selected.len(), 3);

    mouse(&mut h, a, true);
    let end = a - vec2(0.0, 8.0);
    h.event(Event::PointerMoved(end));
    h.run_steps(1);
    assert_eq!(h.state().engine.session().tempo.tempos(), originals.as_slice());
    mouse(&mut h, end, false);
    let edited = h.state().engine.session().tempo.tempos();
    let factor = edited[1].bpm / originals[1].bpm;
    assert!(factor > 1.0);
    assert_eq!((edited[0], edited[4]), (originals[0], originals[4]));
    for (old, new) in originals[1..4].iter().zip(&edited[1..4]) {
        assert_eq!(old.tick, new.tick);
        assert!((new.bpm / old.bpm - factor).abs() < 1e-9);
    }
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(h.state().engine.session().tempo.tempos(), originals.as_slice());
}

fn select_three_tempos(h: &mut Harness<'_, SoundApp>) {
    h.get_by_label("Tempo Editor, 0 events selected").focus();
    h.run_steps(2);
    press(h, Key::ArrowRight, Modifiers::NONE);
    press(h, Key::ArrowRight, Modifiers::NONE);
    press(h, Key::ArrowRight, Modifiers::SHIFT);
    press(h, Key::ArrowRight, Modifiers::SHIFT);
    assert_eq!(h.state().edit_layout.tempo_editor.selected.len(), 3);
}

#[test]
fn tempo_editor_focus_routes_nudge_to_selected_tempos() {
    let mut h = tempo_harness();
    let originals = h.state().engine.session().tempo.tempos().to_vec();
    select_three_tempos(&mut h);
    let selection = h.state().engine.session().edit.selection;
    press(&mut h, Key::Equals, Modifiers::NONE);
    let edited = h.state().engine.session().tempo.tempos();
    assert_eq!(edited[1].tick - originals[1].tick, 240);
    assert_eq!(h.state().engine.session().edit.selection, selection);
    press(&mut h, Key::Minus, Modifiers::NONE);
    assert_eq!(h.state().engine.session().tempo.tempos(), originals.as_slice());
}

#[test]
fn the_meter_ruler_marks_a_partial_measure_and_only_that_measure() {
    let h = harness(&[
        ("view.zoom_set", json!({"samples_per_px": 100.0})),
        ("view.ruler", json!({"ruler": "meter", "visible": true})),
        ("event.meter", json!({"at": 48_000, "numerator": 3, "denominator": 4, "exact": true})),
        ("event.meter", json!({"at": 120_000, "numerator": 5, "denominator": 4, "exact": true})),
    ]);
    let visible = |expected| h.output().shapes.iter().any(|item| matches!(&item.shape, Shape::Text(text) if text.galley.text() == expected));
    assert!(visible("3/4 *"));
    assert!(!visible("4/4 *"));
    assert!(visible("5/4"));
    assert!(!visible("5/4 *"));
}

#[test]
fn reopened_tempo_shows_its_authored_dotted_quarter_rate() {
    let mut h = harness(&[
        ("view.zoom_set", json!({"samples_per_px": 100.0})),
        ("view.ruler", json!({"ruler": "tempo", "visible": true})),
        ("event.meter", json!({"numerator": 6, "denominator": 8})),
        ("event.tempo", json!({"at": "bars_beats:2|1|0", "bpm": 80, "beat_unit": "1/4."})),
    ]);
    let json = h.state().engine.session().to_json().unwrap();
    h.state_mut().engine.replace_session(soundcraft_model::Session::from_json(&json).unwrap());
    h.run_steps(3);
    assert!(h.output().shapes.iter().any(|item| { matches!(&item.shape, Shape::Text(text) if text.galley.text() == "Dotted 1/4 note = 80") }));
}

#[test]
fn a_pencil_curve_and_its_midpoint_remain_a_preview_until_the_handle_is_released() {
    let mut h = tempo_harness();
    h.state_mut().run("edit.tool", json!({"tool": "pencil"})).unwrap();
    h.run_steps(2);
    let before = h.state().engine.session().tempo.clone();
    let graph = h.get_by_label("Tempo Editor, 0 events selected").rect();
    let start = graph.left_top() + vec2(110.0, graph.height() * 0.75);
    let points = [start + vec2(75.0, -10.0), start + vec2(145.0, -24.0), start + vec2(260.0, -8.0), start + vec2(400.0, -14.0)];
    mouse(&mut h, start, true);
    for point in points {
        h.event(Event::PointerMoved(point));
        h.run_steps(1);
    }
    mouse(&mut h, points[3], false);
    h.run_steps(2);
    assert_eq!(h.state().engine.session().tempo, before);
    let pivot = h.get_by_label("Midpoint tempo handle").rect().center();
    mouse(&mut h, pivot, true);
    let moved = pivot - vec2(0.0, 12.0);
    h.event(Event::PointerMoved(moved));
    h.run_steps(1);
    assert_eq!(h.state().engine.session().tempo, before);
    mouse(&mut h, moved, false);
    h.run_steps(2);
    assert_ne!(h.state().engine.session().tempo, before);
    assert!(h.state().engine.session().tempo.tempos().len() > before.tempos().len());
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(h.state().engine.session().tempo, before);
}

#[test]
fn musical_spacing_keeps_equal_bars_equal_across_tempo_changes_and_selects_the_same_clip() {
    let mut h = harness(&[
        ("view.zoom_set", json!({"samples_per_px": 300.0})),
        ("view.main_counter", json!({"format": "bars_beats"})),
        ("view.ruler_minimal", json!({})),
        ("event.tempo", json!({"at": 96_000, "bpm": 60})),
        ("track.new", json!({"kind": "instrument", "name": "Keys"})),
        ("midi.new_clip", json!({"track": "Keys", "start": 0, "end": 96_000})),
        ("midi.new_clip", json!({"track": "Keys", "start": 96_000, "end": 288_000})),
        ("edit.tool", json!({"tool": "grabber"})),
    ]);
    let bar_x = |h: &Harness<'_, SoundApp>, bar: &str| {
        let [left, top, _, _] = h.state().edit_layout.timeline;
        h.output()
            .shapes
            .iter()
            .find_map(|entry| match &entry.shape {
                Shape::Text(text) if text.galley.text() == bar && text.pos.x >= left && (top - 38.0..top).contains(&text.pos.y) => Some(text.pos.x),
                _ => None,
            })
            .expect("visible musical bar label")
    };
    let widths = |h: &Harness<'_, SoundApp>| {
        let second = bar_x(h, "2");
        (second - bar_x(h, "1"), bar_x(h, "3") - second)
    };
    let original = h.state().engine.session_arc();
    let clip = original.track_by_name("Keys").unwrap().clips()[1].id;
    let (first, second) = widths(&h);
    assert!((second - first * 2.0).abs() < 0.1);
    h.state_mut().run("view.timeline_scale", json!({"scale": "musical"})).unwrap();
    h.run_steps(3);
    let (first, second) = widths(&h);
    assert!((first - second).abs() < 0.1);
    let row = h.state().edit_layout.rows[0].1;
    let point = Pos2::new((bar_x(&h, "2") + bar_x(&h, "3")) / 2.0, (row[1] + row[3]) / 2.0);
    mouse(&mut h, point, true);
    mouse(&mut h, point, false);
    let s = h.state().engine.session();
    assert!(s.edit.selected_clips.contains(&clip));
    assert!(s.all_clips().eq(original.all_clips()));
    assert_eq!(s.tempo, original.tempo);
}

#[test]
fn dragging_one_point_moves_its_tick_and_bpm_as_one_undoable_edit() {
    let mut h = tempo_harness();
    let before = h.state().engine.session_arc();
    let point = h.get_by_label_contains("122.0 BPM at 1| 3").rect().center();
    let release = point + vec2(85.0, -9.0);
    mouse(&mut h, point, true);
    h.event(Event::PointerMoved(release));
    h.run_steps(1);
    assert_eq!(h.state().engine.session().tempo, before.tempo);
    mouse(&mut h, release, false);
    h.run_steps(2);
    let old = before.tempo.tempos();
    let edited = h.state().engine.session().tempo.tempos();
    assert_eq!((&edited[..2], &edited[3..]), (&old[..2], &old[3..]));
    assert!(edited[2].tick > old[2].tick);
    assert!(edited[2].bpm > old[2].bpm);
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(h.state().engine.session().tempo, before.tempo);
}

#[test]
fn focused_tempo_graph_copies_and_pastes_at_the_edit_cursor() {
    let mut h = tempo_harness();
    select_three_tempos(&mut h);
    let original = h.state().engine.session_arc();
    let selected: Vec<_> = h.state().edit_layout.tempo_editor.selected.iter().copied().collect();
    let at = original.tempo.bar_start_tick(3);
    h.state_mut().run("transport.locate", json!({"at": "bars_beats:3|1|0"})).unwrap();
    press(&mut h, Key::C, Modifiers::COMMAND);
    assert_eq!(h.state().engine.session().tempo, original.tempo);
    press(&mut h, Key::V, Modifiers::COMMAND);
    let expected: Vec<_> = selected.iter().map(|tick| at + tick - selected[0]).collect();
    let events = h.state().engine.session().tempo.tempos();
    assert_eq!(events.iter().rev().take(3).rev().map(|ev| ev.tick).collect::<Vec<_>>(), expected);
    assert_eq!(&events[..original.tempo.tempos().len()], original.tempo.tempos());
}

#[test]
fn dragging_a_beat_anchor_snaps_to_the_grid_and_preserves_its_neighbors() {
    use soundcraft_model::BeatAnchors;

    let mut h = harness(&[
        ("view.zoom_set", json!({"samples_per_px": 300.0})),
        ("view.main_counter", json!({"format": "bars_beats"})),
        ("view.ruler_minimal", json!({})),
        ("event.identify_beat", json!({"at": 90_000, "bar": 2})),
        ("event.identify_beat", json!({"at": 210_000, "bar": 3})),
        ("event.identify_beat", json!({"at": 310_000, "bar": 4})),
        ("edit.mode", json!({"mode": "grid"})),
        ("view.grid", json!({"value": "1/4"})),
    ]);
    let before = h.state().engine.session_arc();
    let original = before.beat_anchors();
    let proposed = 240_000;
    let expected = before.snap_to_grid(proposed);
    assert_ne!(proposed, expected, "fixture must land off the grid without snapping");
    let marker = h.get_by_label_contains("Beat anchor 3| 1| 000").rect().center();
    let target = marker + vec2((proposed - original[1].sample) as f32 / 300.0, 0.0);
    mouse(&mut h, marker, true);
    h.event(Event::PointerMoved(target));
    h.run_steps(2);
    assert_eq!(h.state().engine.session().beat_anchors(), original);
    assert_eq!(h.state().engine.session().tempo, before.tempo);

    mouse(&mut h, target, false);
    h.run_steps(2);
    let session = h.state().engine.session();
    let moved = session.beat_anchors();
    assert_eq!((moved[0], moved[2]), (original[0], original[2]));
    assert_eq!((moved[1].tick, moved[1].sample), (original[1].tick, expected));
    assert!(moved.iter().all(|a| session.tempo.tick_to_samples(a.tick, session.sample_rate) == a.sample));
    assert_ne!(session.tempo.tempo_at_tick(moved[1].tick), before.tempo.tempo_at_tick(moved[1].tick));
    press(&mut h, Key::Z, Modifiers::COMMAND);
    assert_eq!(h.state().engine.session().beat_anchors(), original);
    assert_eq!(h.state().engine.session().tempo, before.tempo);
}
