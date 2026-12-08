use super::*;
use egui::accesskit::Role;
use egui_kittest::{Harness, kittest::Queryable};

/// A trim cannot snap to the clip's own old boundary in Clips/Markers mode.
#[test]
fn clips_markers_trim_ignores_the_trimmed_clip() {
    let mut s = Session::default();
    let track = s.add_track(TrackKind::Midi, soundcraft_model::ChannelFormat::Mono, None);
    let clip = Clip::midi(s.new_clip_id(), "Notes", 1_000, 1_000, soundcraft_midi::Sequence::default());
    let clip_id = clip.id;
    s.track_mut(track).and_then(Track::playlist_mut).unwrap().clips.push(clip);
    s.add_marker("Inside", soundcraft_model::MarkerKind::Marker, 1_500, 1_500);
    s.add_marker("Target", soundcraft_model::MarkerKind::Marker, 2_500, 2_500);
    s.edit.edit_mode = soundcraft_model::EditMode::Grid;
    s.edit.grid_clips_markers = true;

    assert_eq!(super::drag::drag_snap(&s, 2_100, false), 2_000);
    assert_eq!(super::drag::drag_snap_excluding(&s, 2_100, false, &[clip_id]), 2_500);
    assert_eq!(super::drag::trim_drag_snap(&s, clip_id, 1_000, true, false), 1_000);
    assert_eq!(super::drag::trim_drag_snap(&s, clip_id, 2_000, false, false), 2_000);
}

/// The painted header selectors are interactive controls; their accessible name is the field
/// they edit, not the short value text ("Read", "Waveform") painted inside them.
#[test]
fn track_header_selectors_have_accessible_names() {
    let mut h = Harness::builder().with_context_setup(|ctx| crate::fonts::install(ctx, true)).build_ui(|ui| {
        let view = Rect::from_min_size(Pos2::ZERO, vec2(60.0, 17.0));
        super::header_selector(ui, view, egui::Id::unique("test-view"), "Waveform", Color32::WHITE, true, "Track view");
        let mode = Rect::from_min_size(pos2(0.0, 20.0), vec2(60.0, 17.0));
        super::header_selector(ui, mode, egui::Id::unique("test-mode"), "Read", Color32::WHITE, true, "Automation mode");
    });
    h.run();
    assert!(h.query_by_role_and_label(Role::ComboBox, "Track view").is_some());
    assert!(h.query_by_role_and_label(Role::ComboBox, "Automation mode").is_some());
}

/// Repeated per-track selectors and toggles must name their track and publish their current
/// value; a screen reader otherwise sees several identical "Solo" or "Track view" controls.
#[test]
fn repeated_track_controls_are_named_and_valued_per_track() {
    let mut h = harness_with(soundcraft_engine::demo::demo_engine());
    for name in ["Kick", "Snare"] {
        let view_label = format!("Track view for {name}");
        let view = h.query_by_role_and_label(Role::ComboBox, &view_label).unwrap_or_else(|| panic!("missing track view for {name}"));
        assert_eq!(view.value().as_deref(), Some("waveform"), "track view value for {name}");
        let voice_label = format!("Voice for {name}");
        let voice = h.query_by_role_and_label(Role::ComboBox, &voice_label).unwrap_or_else(|| panic!("missing voice for {name}"));
        assert_eq!(voice.value().as_deref(), Some("dyn"), "voice value for {name}");
        let mode_label = format!("Automation mode for {name}");
        let mode = h.query_by_role_and_label(Role::ComboBox, &mode_label).unwrap_or_else(|| panic!("missing automation mode for {name}"));
        assert_eq!(mode.value().as_deref(), Some("read"), "automation value for {name}");
        for label in ["Record enable", "Input monitoring", "Solo", "Mute"] {
            assert!(h.query_by_label(&format!("{label} for {name}")).is_some(), "missing {label} for {name}");
        }
    }
    assert!(h.query_all_by_label_contains("Track view for").count() >= 2, "both visible tracks expose their own control");

    // The Mix window repeats the same controls per strip; those names must be track-qualified
    // too, and the automation selector must publish its value rather than only a tooltip.
    h.state_mut().ui.window = crate::MainWindow::Mix;
    h.run_steps(5);
    for name in ["Kick", "Snare"] {
        let mode_label = format!("Automation mode for {name}");
        let mode = h.query_by_role_and_label(Role::ComboBox, &mode_label).unwrap_or_else(|| panic!("missing mix automation mode for {name}"));
        assert_eq!(mode.value().as_deref(), Some("auto read"), "mix automation value for {name}");
        for label in ["Input", "Output", "Group", "Record enable", "Input monitoring", "Solo", "Mute", "Insert A", "Send A"] {
            assert!(h.query_by_label(&format!("{label} for {name}")).is_some(), "missing mix {label} for {name}");
        }
    }
    // A used send's level is another per-track control; it must name its track too.
    assert!(h.query_by_label("Send A level for Snare").is_some(), "missing mix send A level for Snare");
}

/// Every track's comments editor carries its own name, so label queries and screen readers can
/// tell two tracks apart instead of seeing several identical "Comments" fields.
#[test]
fn every_track_comments_field_is_named_for_its_track() {
    let engine = soundcraft_engine::demo::demo_engine();
    let tracks: Vec<Track> = engine.session().tracks.iter().take(2).cloned().collect();
    assert_eq!(tracks.len(), 2);
    let names: Vec<String> = tracks.iter().map(|t| format!("Comments for {}", t.name)).collect();
    let app = SoundApp::new(engine, None, crate::Services::default());
    let mut h = Harness::new_ui_state(
        move |ui, app: &mut SoundApp| {
            for (i, track) in tracks.iter().enumerate() {
                let r = Rect::from_min_size(pos2(i as f32 * 200.0, 0.0), vec2(180.0, 80.0));
                header_column(app, ui, track, "comments", r, Color32::BLACK);
            }
        },
        app,
    );
    h.run();
    for name in &names {
        assert!(h.query_by_label(name).is_some(), "missing comments field {name}");
    }
}

#[test]
fn automation_id_round_trips_for_high_slots() {
    for slot in [0u8, 25, 26, 155, 156, 255] {
        for p in [AutoParam::SendLevel(slot), AutoParam::SendPan(slot), AutoParam::SendMute(slot), AutoParam::Plugin { slot, param: "trim".into() }] {
            assert_eq!(AutoParam::parse(&automation_id(&p)), Some(p));
        }
    }
}

#[test]
fn follow_jumps_to_offscreen_playhead_while_playing() {
    // Steady view, follow mode, playhead left the screen: jump to it.
    assert_eq!(
        follow_update(FollowFrame {
            playing: true,
            mode_follow: true,
            playhead_visible: false,
            cur: 1_000,
            last_scroll: 1_000,
            last_follow_to: None,
            hold: false,
            pos: 96_000
        }),
        (false, Some(96_000))
    );
}

#[test]
fn follow_leaves_onscreen_playhead_alone() {
    assert_eq!(
        follow_update(FollowFrame {
            playing: true,
            mode_follow: true,
            playhead_visible: true,
            cur: 1_000,
            last_scroll: 1_000,
            last_follow_to: None,
            hold: false,
            pos: 96_000
        }),
        (false, None)
    );
}

#[test]
fn follow_never_scrolls_when_stopped_nor_in_free_modes() {
    assert_eq!(
        follow_update(FollowFrame {
            playing: false,
            mode_follow: true,
            playhead_visible: false,
            cur: 1_000,
            last_scroll: 1_000,
            last_follow_to: None,
            hold: false,
            pos: 96_000
        }),
        (false, None)
    );
    // `none`/`after_playback` never follow, even with a steady view.
    assert_eq!(
        follow_update(FollowFrame {
            playing: true,
            mode_follow: false,
            playhead_visible: false,
            cur: 1_000,
            last_scroll: 1_000,
            last_follow_to: None,
            hold: false,
            pos: 96_000
        }),
        (false, None)
    );
    assert_eq!(
        follow_update(FollowFrame {
            playing: true,
            mode_follow: false,
            playhead_visible: false,
            cur: 9_000,
            last_scroll: 1_000,
            last_follow_to: None,
            hold: false,
            pos: 96_000
        }),
        (false, None)
    );
}

#[test]
fn outside_view_move_pauses_the_follow() {
    // The view moved and it was not our own jump: pause, no jump.
    assert_eq!(
        follow_update(FollowFrame {
            playing: true,
            mode_follow: true,
            playhead_visible: false,
            cur: 9_000,
            last_scroll: 1_000,
            last_follow_to: None,
            hold: false,
            pos: 96_000
        }),
        (true, None)
    );
    // A held view stays held while it sits still elsewhere.
    assert_eq!(
        follow_update(FollowFrame {
            playing: true,
            mode_follow: true,
            playhead_visible: false,
            cur: 9_000,
            last_scroll: 9_000,
            last_follow_to: None,
            hold: true,
            pos: 96_000
        }),
        (true, None)
    );
}

#[test]
fn own_follow_jump_is_not_mistaken_for_a_takeover() {
    // The scroll equals the target we issued last frame: keep following.
    assert_eq!(
        follow_update(FollowFrame {
            playing: true,
            mode_follow: true,
            playhead_visible: false,
            cur: 96_000,
            last_scroll: 1_000,
            last_follow_to: Some(96_000),
            hold: false,
            pos: 97_000
        }),
        (false, Some(97_000))
    );
}

#[test]
fn hold_clears_when_playhead_returns_or_transport_stops() {
    assert_eq!(
        follow_update(FollowFrame {
            playing: true,
            mode_follow: true,
            playhead_visible: true,
            cur: 9_000,
            last_scroll: 9_000,
            last_follow_to: None,
            hold: true,
            pos: 96_000
        }),
        (false, None)
    );
    assert_eq!(
        follow_update(FollowFrame {
            playing: false,
            mode_follow: true,
            playhead_visible: false,
            cur: 9_000,
            last_scroll: 9_000,
            last_follow_to: None,
            hold: true,
            pos: 96_000
        }),
        (false, None)
    );
}

/// Cancel Zoom Toggle with Zoom Toggle already off keeps the scroll position a pending toggle-off restores.
#[test]
fn a_cancel_with_zoom_toggle_off_keeps_the_scroll_to_restore() {
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
    app.edit_layout.zoom_back = Some(120.0);
    let v = app.run("view.zoom_toggle_cancel", json!({})).unwrap();
    assert_eq!(v["canceled"], json!(false));
    assert_eq!(app.edit_layout.zoom_back, Some(120.0));
}

#[test]
fn zoom_toggle_scrolls_a_newly_fitted_track_into_view() {
    let mut h = harness(12);
    let tracks = row_ids(&h);
    let app = h.state_mut();
    app.run("ui.zoom_toggle_settings", json!({"follow_selection": true})).unwrap();
    app.run("edit.select", json!({"tracks": [tracks[0]], "start": 48_000, "end": 96_000})).unwrap();
    super::zoom_toggle(app);
    h.run_steps(2);
    assert_eq!(h.state().edit_layout.scroll_y, 0.0);

    h.state_mut().run("edit.select", json!({"tracks": [tracks[11]]})).unwrap();
    h.run_steps(2);
    let tl = timeline(&h);
    let focused = row(&h, 11);
    assert!((focused.min.y - tl.min.y).abs() <= 1.0);
    assert!(focused.height() > row(&h, 0).height());

    super::zoom_toggle(h.state_mut());
    h.run_steps(2);
    assert_eq!(h.state().edit_layout.scroll_y, 0.0);
}

#[test]
fn zoom_toggle_distinguishes_notes_view_and_restores_the_midi_clip_thumbnail() {
    let mut s = Session::default();
    let track = s.add_track(TrackKind::Midi, soundcraft_model::ChannelFormat::Mono, Some("Phrase"));
    let mut sequence = soundcraft_midi::Sequence::default();
    sequence.notes.push(soundcraft_midi::Note { channel: 0, pitch: 60, velocity: 88, release_velocity: 0, muted: false, start: 480, length: 960 });
    let clip = Clip::midi(s.new_clip_id(), "Phrase", 0, 48_000, sequence);
    ops::place_clip(&mut s, track, clip);
    let mut engine = soundcraft_engine::Engine::new(s);
    engine.execute("track.view", &json!({"track": track, "view": "regions"})).unwrap();
    engine.execute("edit.select", &json!({"tracks": [track], "start": 0, "end": 48_000})).unwrap();
    let mut h = harness_with(engine);
    let note_height = |h: &Harness<SoundApp>| {
        let s = h.state().engine.session();
        let t = s.track(track).unwrap();
        let tl = timeline(h);
        let lane = lane_rect(t, row(h, 0), tl);
        let clip = super::clips::clip_rect(s, tl, lane, &t.clips()[0]);
        h.output()
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Rect(note)
                    if clip.contains_rect(note.rect)
                        && note.fill == Color32::from_rgb(16, 16, 16)
                        && note.rect.width() > 3.0
                        && note.rect.height() <= 10.0 =>
                {
                    Some(note.rect.height())
                }
                _ => None,
            })
            .fold(0.0, f32::max)
    };
    let thumbnail = note_height(&h);
    assert!(thumbnail > 0.0);
    h.state_mut().run("ui.zoom_toggle_settings", json!({"waveforms_and_notes": true})).unwrap();
    super::zoom_toggle(h.state_mut());
    h.run_steps(2);
    assert!(note_height(&h) > thumbnail);
    super::zoom_toggle(h.state_mut());
    h.run_steps(2);
    assert_eq!(note_height(&h), thumbnail);
}

fn harness(n: usize) -> Harness<'static, SoundApp> {
    let mut engine = soundcraft_engine::Engine::default();
    engine.execute("track.new", &json!({"count": n})).unwrap();
    harness_with(engine)
}

fn harness_with(engine: soundcraft_engine::Engine) -> Harness<'static, SoundApp> {
    let app = SoundApp::new(engine, None, crate::Services::default());
    let builder = Harness::builder().with_size(vec2(1400.0, 900.0)).with_step_dt(1.0 / 60.0).with_context_setup(crate::framework::install_headless);
    let builder = if std::env::var_os("SOUNDCRAFT_FADE_SHOTS").is_some() { builder.wgpu() } else { builder };
    let mut h = builder.build_ui_state(
        |ui, app: &mut SoundApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        app,
    );
    h.input_mut().max_texture_side = Some(8192);
    h.run_steps(4);
    h
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn dragging_a_picture_file_from_the_clip_list_places_the_same_movie_on_a_video_track() {
    struct Fixture(std::path::PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let file = Fixture(std::env::temp_dir().join(format!("sc-reusable-picture-drop-{}.mov", std::process::id())));
    std::fs::write(&file.0, soundcraft_video::synth::mjpeg_pcm_mov(5).unwrap()).unwrap();
    let mut engine = soundcraft_engine::Engine::default();
    let imported = engine.execute("file.import_video", &json!({"path":file.0})).unwrap();
    let source = soundcraft_model::SourceId(imported["video"]["source"].as_u64().unwrap());
    let track = engine.session_mut().add_track(TrackKind::Video, soundcraft_model::ChannelFormat::Mono, Some("Destination picture"));
    engine.execute("edit.mode", &json!({"mode":"slip"})).unwrap();
    let source_name = engine.session().videos[0].name.clone();
    let sources = engine.session().sources.len();
    let mut h = harness_with(engine);
    h.state_mut().ui.show_clip_list = true;
    h.run_steps(3);
    let from = h.get_by_role_and_label(egui::Role::Button, &format!("{source_name} (picture)")).rect().center();
    let index = row_ids(&h).iter().position(|&id| id == track).unwrap();
    let tl = timeline(&h);
    let session = h.state().engine.session();
    let lane = lane_rect(session.track(track).unwrap(), row(&h, index), tl);
    let destination = pos2(tl.min.x + 230.0, lane.center().y);
    let at = super::layout::sample_at(session, tl, destination.x);
    drag(&mut h, from, destination);
    h.run_steps(3);
    let s = h.state().engine.session();
    let [placed] = s.track(track).unwrap().clips() else { panic!("expected the dropped picture file in the destination lane") };
    assert_eq!(placed.start, at);
    assert_eq!(placed.video_source(), Some(source));
    assert_eq!(s.sources.len(), sources);
    assert_eq!(s.videos.len(), 1);
}

#[test]
fn a_file_time_stamp_at_the_end_of_the_range_draws() {
    let mut engine = soundcraft_engine::demo::demo_engine();
    let s = engine.session_mut();
    s.edit.flags.insert("view.clip.time.original".into());
    s.sources.iter_mut().for_each(|src| src.time_reference = i64::MAX as u64);
    harness_with(engine).run_steps(2);
}

fn smart_demo() -> Harness<'static, SoundApp> {
    let mut engine = soundcraft_engine::demo::demo_engine();
    engine.execute("edit.tool", &json!({"tool": "smart"})).unwrap();
    engine.execute("edit.mode", &json!({"mode": "slip"})).unwrap();
    harness_with(engine)
}

fn row(h: &Harness<SoundApp>, i: usize) -> Rect {
    rect(h.state().edit_layout.rows[i].1)
}

fn row_ids(h: &Harness<SoundApp>) -> Vec<TrackId> {
    h.state().edit_layout.rows.iter().map(|(i, _)| TrackId(*i)).collect()
}

fn timeline(h: &Harness<SoundApp>) -> Rect {
    rect(h.state().edit_layout.timeline)
}

fn lane_point(h: &Harness<SoundApp>, i: usize) -> Pos2 {
    pos2(timeline(h).min.x + 100.0, row(h, i).min.y + 10.0)
}

fn clip_on_screen(h: &Harness<SoundApp>, ok: impl Fn(f32, f32) -> bool) -> (Clip, Rect) {
    let (s, tl) = (h.state().engine.session(), timeline(h));
    h.state()
        .edit_layout
        .rows
        .iter()
        .filter_map(|(id, r)| s.track(TrackId(*id)).map(|t| (t, r)))
        .find_map(|(t, r)| {
            let c = t.clips().iter().find(|c| ok(x_of(s, tl, c.start), x_of(s, tl, c.end())))?;
            Some((c.clone(), lane_rect(t, rect(*r), tl)))
        })
        .expect("no such clip on screen")
}

fn start_drag(h: &mut Harness<SoundApp>, at: Pos2) {
    h.hover_at(at);
    h.drag_at(at);
    h.hover_at(at + vec2(20.0, 0.0));
    h.step();
}

fn drag(h: &mut Harness<SoundApp>, from: Pos2, to: Pos2) {
    h.hover_at(from);
    h.drag_at(from);
    for k in 1..=8 {
        h.hover_at(from + (to - from) * (k as f32 / 8.0));
    }
    h.drop_at(to);
    h.step();
}

fn quick_drag(h: &mut Harness<SoundApp>, at: Pos2, to: Pos2) {
    h.hover_at(at);
    h.drag_at(at);
    h.hover_at(at + (to - at) * 0.75);
    h.hover_at(to);
    h.drop_at(to);
    h.step();
}

fn click(h: &mut Harness<SoundApp>, at: Pos2) {
    h.hover_at(at);
    h.drag_at(at);
    h.drop_at(at);
    h.step();
}

fn click_with(h: &mut Harness<SoundApp>, at: Pos2, mods: egui::Modifiers) {
    h.event(egui::Event::ModifiersChanged(mods));
    click(h, at);
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
}

fn painted_rows(h: &Harness<SoundApp>, y_of: impl Fn(&Shape) -> Option<f32>) -> Vec<usize> {
    let rows = &h.state().edit_layout.rows;
    let mut out: Vec<usize> =
        h.output().shapes.iter().filter_map(|c| y_of(&c.shape)).filter_map(|y| rows.iter().position(|(_, r)| (r[1]..=r[3]).contains(&y))).collect();
    out.sort_unstable();
    out.dedup();
    out
}

fn highlighted_rows(h: &Harness<SoundApp>) -> Vec<usize> {
    painted_rows(h, |shape| match shape {
        Shape::Rect(r) if r.fill == Tokens::current().selection => Some(r.rect.center().y),
        _ => None,
    })
}

fn insertion_rows(h: &Harness<SoundApp>) -> Vec<usize> {
    painted_rows(h, |shape| match shape {
        Shape::LineSegment { points, stroke } if stroke.color == Tokens::current().insertion => Some((points[0].y + points[1].y) / 2.0),
        _ => None,
    })
}

#[test]
fn drag_selection_spans_the_rows_from_anchor_to_pointer() {
    let mut h = harness(4);
    let ids = row_ids(&h);
    for (from, to) in [(3, 2), (0, 1), (2, 0), (1, 3)] {
        let (a, b) = (lane_point(&h, from), lane_point(&h, to) + vec2(80.0, 0.0));
        drag(&mut h, a, b);
        let want = ids.get(from.min(to)..=from.max(to)).unwrap();
        assert_eq!(h.state().engine.session().edit.selected_tracks, want, "drag from row {from} to row {to}");
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_picture_lane_drag_and_the_regular_paste_menu_align_to_frames() {
    struct Fixture(std::path::PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let file = Fixture(std::env::temp_dir().join(format!("sc-picture-edit-ui-{}.mp4", std::process::id())));
    std::fs::write(&file.0, soundcraft_video::synth::h264_mp4(12, 2).unwrap()).unwrap();
    let mut engine = soundcraft_engine::Engine::default();
    engine.execute("file.import_video", &json!({"path":file.0,"import_audio":false})).unwrap();
    engine.execute("edit.tool", &json!({"tool":"selector"})).unwrap();
    engine.session_mut().edit.zoom.samples_per_px = 64.0;
    let track = engine.session().tracks[0].id;
    let mut h = harness_with(engine);
    let y = row(&h, 0).center().y;
    let sample = |h: &Harness<SoundApp>, at| pos2(x_of(h.state().engine.session(), timeline(h), at), y);
    let from = sample(&h, 2_700);
    let to = sample(&h, 7_400);
    drag(&mut h, from, to);
    assert_eq!(h.state().engine.session().edit.selection, Range::new(2_000, 8_000));
    crate::menus::invoke_menu(h.state_mut(), "edit.copy", "Edit > Copy");
    let insertion = sample(&h, 30_700);
    click(&mut h, insertion);
    crate::menus::invoke_menu(h.state_mut(), "edit.paste", "Edit > Paste");
    let pasted = &h.state().engine.session().track(track).unwrap().clips()[1];
    assert_eq!((pasted.start, pasted.source_offset(), pasted.length), (30_000, 2_000, 6_000));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_spot_gesture_uses_the_selected_stopped_deck_and_falls_back_when_it_moves() {
    use soundcraft_playback::midi::MidiInputs;
    let mut engine = soundcraft_engine::Engine::default();
    engine.execute("edit.tool", &json!({"tool":"grabber"})).unwrap();
    engine.execute("edit.mode", &json!({"mode":"spot"})).unwrap();
    engine.execute("options.auto_spot_clips", &json!({"value":true})).unwrap();
    engine.execute("setup.midi_timecode_input", &json!({"source":"Fixture deck"})).unwrap();
    let session = engine.session_mut();
    session.edit.zoom.samples_per_px = 64.0;
    session.timecode_start = 48_000;
    let track = session.add_track(TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some("Deck edit"));
    // Original silent test clip and independently encoded full-frame and quarter-frame MIDI.
    let buffer = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.0; 4_096]] };
    let source = soundcraft_engine::io::add_source(session, "Deck edit", buffer, None, soundcraft_model::FileFormat::Wav);
    let clip = session.new_clip_id();
    soundcraft_engine::edit::place_clip(session, track, Clip::audio(clip, "Edit reference", source, 0, 4_000, 4_096));
    let mut h = harness_with(engine);
    let inputs = MidiInputs::with_port_names(Vec::new(), vec!["Fixture deck".into(), "Other deck".into()]);
    let feed = inputs.feed().clone();
    let chosen = feed.ports().assign("Fixture deck");
    let other = feed.ports().assign("Other deck");
    h.state_mut().midi_inputs = Some(inputs);
    h.run_steps(2);
    let locate = |port, frame| feed.receive(port, &[0xF0, 0x7E, 0x7F, 0x01, 0x01, 0, 0, 1, frame, 0xF7]);
    locate(chosen, 8);
    locate(other, 10);
    h.run_steps(2);
    let point = |h: &Harness<SoundApp>| {
        let s = h.state().engine.session();
        let (_, clip) = s.find_clip(clip).unwrap();
        pos2(x_of(s, timeline(h), clip.start + 2_048), row(h, 0).center().y)
    };
    let at = |h: &Harness<SoundApp>| h.state().engine.session().find_clip(clip).unwrap().1.start;
    let target = point(&h);
    click(&mut h, target);
    h.run_steps(2);
    assert_eq!(at(&h), 16_000);
    assert_eq!(h.state().engine.transport.position, 0);
    assert!(h.state().dialogs.open_name().is_none());

    feed.receive(chosen, &[0xF1, 0x00]);
    h.run_steps(2);
    let target = point(&h);
    click(&mut h, target);
    assert_eq!(h.state().dialogs.open_name(), Some("spot"));
    assert_eq!(at(&h), 16_000);
    h.key_press(egui::Key::Escape);
    h.run_steps(2);

    locate(chosen, 12);
    h.run_steps(2);
    h.state_mut().run("options.auto_spot_clips", json!({"value":false})).unwrap();
    let target = point(&h);
    click(&mut h, target);
    assert_eq!(h.state().dialogs.open_name(), Some("spot"));
    assert_eq!(at(&h), 16_000);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn mixed_picture_and_audio_drag_selection_pastes_with_an_accessible_shift_notice() {
    use egui_kittest::kittest::NodeT;

    struct Fixture(std::path::PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let movie = Fixture(std::env::temp_dir().join(format!("sc-mixed-picture-paste-ui-{}.mov", std::process::id())));
    std::fs::write(&movie.0, soundcraft_video::synth::mjpeg_pcm_mov(6).unwrap()).unwrap();
    let mut engine = soundcraft_engine::Engine::default();
    let imported = engine.execute("file.import_video", &json!({"path":movie.0,"at":4_800})).unwrap();
    let picture = TrackId(imported["video"]["track"].as_u64().unwrap());
    let audio = TrackId(imported["audio"]["track"].as_u64().unwrap());
    let audio_clip = imported["audio"]["clip"].as_u64().unwrap();
    engine.execute("edit.move_clips", &json!({"clip":audio_clip,"by":137})).unwrap();
    engine.execute("edit.tool", &json!({"tool":"selector"})).unwrap();
    engine.session_mut().edit.zoom.samples_per_px = 64.0;
    let mut h = harness_with(engine);
    let point = |h: &Harness<SoundApp>, lane, at| pos2(x_of(h.state().engine.session(), timeline(h), at), row(h, lane).center().y);
    let from = point(&h, 0, 4_800);
    let to = point(&h, 1, 24_000);
    drag(&mut h, from, to);
    assert_eq!(h.state().engine.session().edit.selected_tracks, [picture, audio]);
    crate::menus::invoke_menu(h.state_mut(), "edit.copy", "Edit > Copy");

    let from = point(&h, 0, 39_337);
    let to = point(&h, 1, 39_337);
    drag(&mut h, from, to);
    let requested = h.state().engine.session().edit.selection;
    assert!(requested.is_empty());
    crate::menus::invoke_menu(h.state_mut(), "edit.paste", "Edit > Paste");
    h.run_steps(2);
    let s = h.state().engine.session();
    let pasted_picture = &s.track(picture).unwrap().clips()[1];
    let pasted_audio = &s.track(audio).unwrap().clips()[1];
    assert_eq!(pasted_picture.start, 38_400);
    assert_eq!(pasted_audio.start - pasted_picture.start, 137);
    let notice = format!("Pasted audio and picture {} samples earlier to align to a video frame.", requested.start - 38_400);
    let status = h.get_by_role_and_label(Role::Status, &notice);
    assert_eq!(status.accesskit_node().live(), egui::accesskit::Live::Polite);
}

#[test]
fn the_frame_a_drag_reaches_a_row_paints_it_selected() {
    let mut h = harness(4);
    let (a, b) = (lane_point(&h, 3), lane_point(&h, 2) + vec2(60.0, 0.0));
    start_drag(&mut h, a);
    h.hover_at(b);
    h.step();
    assert_eq!(highlighted_rows(&h), [2, 3]);
    h.drop_at(b);
    h.step();
}

#[test]
fn a_drag_paints_each_frame_once() {
    let mut h = harness(4);
    let (a, b) = (lane_point(&h, 3), lane_point(&h, 0) + vec2(300.0, 0.0));
    start_drag(&mut h, a);
    for k in 1..=10 {
        h.hover_at(a + (b - a) * (k as f32 / 10.0));
        h.step();
        assert_eq!(h.output().platform_output.num_completed_passes, 1, "move {k}");
    }
    h.drop_at(b);
    h.step();
}

#[test]
fn a_drag_frame_changes_the_document_once() {
    let mut h = harness(4);
    let (a, b) = (lane_point(&h, 3), lane_point(&h, 2) + vec2(60.0, 0.0));
    start_drag(&mut h, a);
    let rev = h.state().engine.revision;
    h.hover_at(b);
    h.step();
    assert_eq!(h.state().engine.revision, rev + 1);
    h.drop_at(b);
    h.step();
}

#[test]
fn a_drag_selection_starts_where_the_button_went_down() {
    let mut h = harness(4);
    let a = lane_point(&h, 1);
    drag(&mut h, a, a + vec2(200.0, 0.0));
    let s = h.state().engine.session();
    assert_eq!(s.edit.selection.start, sample_at(s, timeline(&h), a.x));
}

#[test]
fn pressing_in_a_lane_places_the_insertion_point_before_release() {
    let mut h = harness(4);
    let a = lane_point(&h, 2);
    h.hover_at(a);
    h.drag_at(a);
    h.step();
    let s = h.state().engine.session();
    assert_eq!(s.edit.selection, Range::point(sample_at(s, timeline(&h), a.x)));
    assert_eq!(s.edit.selected_tracks, row_ids(&h)[2..3]);
    h.drop_at(a);
    h.step();
}

#[test]
fn a_moved_insertion_point_shows_at_once_even_mid_blink() {
    let mut h = harness(4);
    let (a, b) = (lane_point(&h, 0), lane_point(&h, 2) + vec2(150.0, 0.0));
    click(&mut h, a);
    for _ in 0..90 {
        if insertion_rows(&h).is_empty() {
            break;
        }
        h.step();
    }
    assert!(insertion_rows(&h).is_empty(), "the insertion point never blinked off");
    click(&mut h, b);
    assert!(!insertion_rows(&h).is_empty());
}

#[test]
fn the_insertion_point_shows_only_on_selected_tracks() {
    let mut h = harness(4);
    let a = lane_point(&h, 2);
    click(&mut h, a);
    assert_eq!(insertion_rows(&h), [2]);
}

#[test]
fn shift_click_adds_another_track_to_the_selection() {
    let mut h = harness(4);
    let ids = row_ids(&h);
    let (a, b, c) = (lane_point(&h, 0), lane_point(&h, 2) + vec2(100.0, 0.0), lane_point(&h, 3) + vec2(300.0, 0.0));
    drag(&mut h, a, a + vec2(200.0, 0.0));
    let sel = h.state().engine.session().edit.selection;
    click_with(&mut h, b, egui::Modifiers::SHIFT);
    assert_eq!(h.state().engine.session().edit.selected_tracks, [ids[0], ids[2]]);
    assert_eq!(h.state().engine.session().edit.selection, sel);
    click_with(&mut h, c, egui::Modifiers::SHIFT);
    let s = h.state().engine.session();
    assert_eq!(s.edit.selected_tracks, [ids[0], ids[2], ids[3]]);
    assert_eq!(s.edit.selection, Range::new(sel.start, sample_at(s, timeline(&h), c.x)));
    assert_eq!(highlighted_rows(&h), [0, 2, 3]);
}

#[test]
fn shift_and_cmd_click_on_track_names_extend_the_selection() {
    let mut h = harness(5);
    let ids = row_ids(&h);
    let (none, shift, cmd) = (egui::Modifiers::NONE, egui::Modifiers::SHIFT, egui::Modifiers::COMMAND);
    for (i, mods, want) in [(1, none, vec![1]), (3, shift, vec![1, 2, 3]), (2, cmd, vec![1, 3]), (0, cmd, vec![0, 1, 3]), (4, none, vec![4])] {
        let at = row(&h, i).min + vec2(60.0, 10.0);
        click_with(&mut h, at, mods);
        let want: Vec<TrackId> = want.into_iter().map(|k| ids[k]).collect();
        assert_eq!(h.state().engine.session().edit.selected_tracks, want, "row {i} clicked with {mods:?}");
    }
}

#[test]
fn selector_drag_groups_matching_automation_views_from_its_origin_track() {
    let mut engine = soundcraft_engine::Engine::default();
    let id_values = engine.execute("track.new", &json!({"count": 3, "format": "mono"})).unwrap()["tracks"].clone();
    let ids: Vec<TrackId> = serde_json::from_value(id_values.clone()).unwrap();
    engine.execute("track.view", &json!({"track": ids[0], "view": "volume"})).unwrap();
    engine.execute("track.view", &json!({"track": ids[1], "view": "pan"})).unwrap();
    engine.execute("track.group", &json!({"tracks": id_values})).unwrap();
    engine.execute("edit.tool", &json!({"tool": "selector"})).unwrap();
    engine.execute("edit.mode", &json!({"mode": "slip"})).unwrap();
    let mut h = harness_with(engine);
    let history = h.state().engine.undo_history();
    for (track, expected) in [(ids[0], &ids[..2]), (ids[2], ids.as_slice())] {
        let i = row_ids(&h).iter().position(|id| *id == track).unwrap();
        let from = pos2(timeline(&h).min.x + 100.0, row(&h, i).center().y);
        let to = from + vec2(120.0, 0.0);
        drag(&mut h, from, to);
        let edit = &h.state().engine.session().edit;
        assert_eq!(edit.selected_tracks, expected);
        assert!(!edit.selection.is_empty());
        assert_eq!(h.state().engine.undo_history(), history);
    }
}

/// #1254: double-clicking a track's colour strip selects the track and opens the Color Palette;
/// a single click only selects it.
#[test]
fn double_clicking_the_color_strip_opens_the_color_palette() {
    let mut h = harness(3);
    let ids = row_ids(&h);
    let strip = |h: &Harness<SoundApp>, i: usize| pos2(row(h, i).min.x + layout::STRIP_W / 2.0, row(h, i).center().y);
    h.state_mut().engine.execute("edit.select", &json!({"tracks": [ids[0].0]})).unwrap();
    h.run_steps(2);
    let at = strip(&h, 1);
    click(&mut h, at);
    assert_eq!(h.state().engine.session().edit.selected_tracks, [ids[1]]);
    assert!(!h.state().ui.show_color_palette, "a single click on the strip doesn't open the palette");
    h.run_steps(30);
    let at = strip(&h, 2);
    click(&mut h, at);
    click(&mut h, at);
    assert_eq!(h.state().engine.session().edit.selected_tracks, [ids[2]]);
    assert!(h.state().ui.show_color_palette, "a double click on the strip opens the palette");
}

/// #1254: a double click on the strip of one of several selected tracks keeps them all selected,
/// so the palette colours every one; with Cmd held the double-clicked track ends selected too.
#[test]
fn double_clicking_a_selected_tracks_strip_keeps_the_selection() {
    let mut h = harness(3);
    let ids = row_ids(&h);
    let strip = |h: &Harness<SoundApp>, i: usize| pos2(row(h, i).min.x + layout::STRIP_W / 2.0, row(h, i).center().y);
    h.state_mut().engine.execute("edit.select", &json!({"tracks": [ids[0].0, ids[2].0]})).unwrap();
    h.run_steps(2);
    let at = strip(&h, 2);
    click(&mut h, at);
    assert_eq!(h.state().engine.session().edit.selected_tracks, [ids[0], ids[2]], "a plain click on a selected strip keeps the selection");
    assert!(!h.state().ui.show_color_palette);
    click(&mut h, at);
    assert_eq!(h.state().engine.session().edit.selected_tracks, [ids[0], ids[2]], "both tracks stay selected");
    assert!(h.state().ui.show_color_palette, "a double click on the strip opens the palette");

    h.state_mut().ui.show_color_palette = false;
    h.run_steps(30);
    let at = strip(&h, 0);
    click_with(&mut h, at, egui::Modifiers::COMMAND);
    click_with(&mut h, at, egui::Modifiers::COMMAND);
    assert!(h.state().engine.session().edit.selected_tracks.contains(&ids[0]), "a Cmd double click leaves its track selected");
    assert!(h.state().ui.show_color_palette, "a Cmd double click on the strip opens the palette");
}

#[test]
fn a_quick_drag_from_a_clip_edge_trims_it() {
    let mut h = smart_demo();
    let tl = timeline(&h);
    let (clip, lane) = clip_on_screen(&h, |xs, xe| xe > tl.min.x + 100.0 && xe < tl.max.x - 20.0 && xe - xs > 100.0);
    let press = pos2(x_of(h.state().engine.session(), tl, clip.end()) - 2.0, lane.min.y + lane.height() * 0.75);
    quick_drag(&mut h, press, press - vec2(40.0, 0.0));
    let after = h.state().engine.session().find_clip(clip.id).unwrap().1.clone();
    assert_eq!(after.start, clip.start, "the clip moved instead of being trimmed");
    assert!(after.end() < clip.end(), "the clip end did not move");
}

#[test]
fn a_quick_clip_drag_keeps_the_clip_under_the_pointer() {
    let mut h = smart_demo();
    let tl = timeline(&h);
    let (clip, lane) = clip_on_screen(&h, |xs, xe| xe - xs > 120.0 && (xs + xe) / 2.0 > tl.min.x + 60.0 && (xs + xe) / 2.0 < tl.max.x - 60.0);
    let s = h.state().engine.session();
    let grab = pos2((x_of(s, tl, clip.start) + x_of(s, tl, clip.end())) / 2.0, lane.min.y + lane.height() * 0.75);
    let by = sample_at(s, tl, grab.x + 40.0) - sample_at(s, tl, grab.x);
    quick_drag(&mut h, grab, grab + vec2(40.0, 0.0));
    let after = h.state().engine.session().find_clip(clip.id).unwrap().1.clone();
    assert_eq!(after.start - clip.start, by, "the clip trails the pointer");
}

#[test]
fn fade_drag_ranges_handle_empty_short_and_saturated_clips() {
    let mut c = Clip::audio(ClipId(1), "test", soundcraft_model::SourceId(1), 0, 100, 1);
    for side in [true, false] {
        for to in [i64::MIN, 100, 101, i64::MAX] {
            assert_eq!(fade_drag_range(&c, side, to), Some(Range::new(100, 101)));
        }
        c.length = 0;
        assert_eq!(fade_drag_range(&c, side, 100), None);
        c.length = -1;
        assert_eq!(fade_drag_range(&c, side, 100), None);
        c.length = 1;
    }
    c.start = i64::MAX - 1;
    c.length = 10;
    for side in [true, false] {
        assert_eq!(fade_drag_range(&c, side, i64::MAX), Some(Range::new(i64::MAX - 1, i64::MAX)));
        c.start = i64::MAX;
        assert_eq!(fade_drag_range(&c, side, i64::MAX), None);
        c.start = i64::MAX - 1;
    }
}

fn fade_shot(h: &mut Harness<SoundApp>, name: &str) {
    if let Some(dir) = std::env::var_os("SOUNDCRAFT_FADE_SHOTS") {
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        h.render().unwrap().save(dir.join(format!("{name}.png"))).unwrap();
    }
}

fn fade_curves(h: &Harness<SoundApp>, clip_rect: Rect) -> Vec<(egui::epaint::PathShape, Rect)> {
    h.output()
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            Shape::Path(path)
                if path.stroke == egui::epaint::PathStroke::new(1.2, Color32::from_rgba_unmultiplied(255, 255, 255, 90))
                    && path.points.iter().all(|point| clip_rect.contains(*point)) =>
            {
                Some((path.clone(), shape.clip_rect))
            }
            _ => None,
        })
        .collect()
}

fn waveform_geometry(h: &Harness<SoundApp>, clip_rect: Rect) -> Vec<Vec<Pos2>> {
    h.output()
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            // The waveform's columns snap to physical pixels and fade out over half of one.
            Shape::Mesh(mesh) if !mesh.vertices.is_empty() && mesh.vertices.iter().all(|vertex| clip_rect.expand(1.0).contains(vertex.pos)) => {
                Some(mesh.vertices.iter().map(|vertex| vertex.pos).collect())
            }
            _ => None,
        })
        .collect()
}

#[test]
fn per_track_waveform_scale_changes_the_waveform_but_not_the_lane_height() {
    use soundcraft_model::{ChannelFormat, FileFormat};
    let mut s = Session::default();
    s.edit.zoom.samples_per_px = 256.0;
    let samples = (0..32_000).map(|n| if n % 2 == 0 { 0.08 } else { -0.08 }).collect();
    let audio = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![samples] };
    let source = soundcraft_engine::io::add_source(&mut s, "Tone", audio, None, FileFormat::Wav);
    let tracks = ["First", "Second"].map(|name| {
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(name));
        let clip = Clip::audio(s.new_clip_id(), "Tone", source, 0, 0, 32_000);
        ops::place_clip(&mut s, track, clip);
        track
    });
    let mut h = harness_with(soundcraft_engine::Engine::new(s));
    let geometry = |h: &Harness<SoundApp>| {
        let s = h.state().engine.session();
        let tl = timeline(h);
        tracks.map(|track| {
            let t = s.track(track).unwrap();
            let clip = &t.clips()[0];
            let r = row(h, row_ids(h).iter().position(|id| *id == track).unwrap());
            let lane = lane_rect(t, r, tl);
            let pixels = waveform_geometry(h, super::clips::clip_rect(s, tl, lane, clip));
            assert!(!pixels.is_empty());
            let (top, bottom) =
                pixels.into_iter().flatten().map(|p| p.y).fold((f32::INFINITY, f32::NEG_INFINITY), |(top, bottom), y| (top.min(y), bottom.max(y)));
            (r.height(), bottom - top)
        })
    };
    let original = geometry(&h);
    h.state_mut().run("view.waveform_track_zoom", json!({"track": tracks[0], "factor": 2.0})).unwrap();
    h.run_steps(2);
    let scaled = geometry(&h);
    assert!(scaled[0].1 > original[0].1);
    assert_eq!(scaled[1], original[1]);
    h.state_mut().run("view.waveform_zoom", json!({"factor": 2.0})).unwrap();
    h.run_steps(2);
    let global = geometry(&h);
    assert!(global[0].1 > scaled[0].1 && global[1].1 > scaled[1].1);
    assert!(global[0].1 > global[1].1);
    assert_eq!(global.map(|(height, _)| height), original.map(|(height, _)| height));
}

#[test]
fn matching_waveform_scales_uses_the_first_audio_track_in_the_scrolled_view() {
    let mut h = harness(24);
    let tracks = row_ids(&h);
    let tl = timeline(&h);
    let offset = row(&h, 2).min.y - tl.min.y + 1.0;
    h.state_mut().edit_layout.scroll_by(offset, tl.height());
    h.run_steps(2);
    assert!(row(&h, 1).max.y < tl.min.y);
    assert!(row(&h, 2).max.y > tl.min.y);
    let app = h.state_mut();
    app.run("view.waveform_track_zoom", json!({"track": tracks[0], "value": 2.0})).unwrap();
    app.run("view.waveform_track_zoom", json!({"track": tracks[2], "value": 3.5})).unwrap();
    let result = app.run("view.waveform_match", json!({})).unwrap();
    assert_eq!(result["reference"], json!(tracks[2]));
    let edit = &app.engine.session().edit;
    assert!(tracks.into_iter().all(|id| soundcraft_model::track_waveform_scale(edit, id) == 3.5));
}

/// Replace the clip's mono source with a stereo one whose right channel is half the left, and make the track stereo.
fn make_stereo(h: &mut Harness<'static, SoundApp>, tid: soundcraft_model::TrackId, source: soundcraft_model::SourceId) {
    let audio = h.state().engine.session().pool.get(source).unwrap().clone();
    let left = audio.buffer.channels[0].clone();
    let right = left.iter().map(|sample| sample * 0.5).collect();
    let audio = soundcraft_model::SourceAudio::new(craft_audio::AudioBuffer { sample_rate: audio.buffer.sample_rate, channels: vec![left, right] });
    let s = h.state_mut().engine.session_mut();
    s.pool.insert(source, std::sync::Arc::new(audio));
    s.track_mut(tid).unwrap().format = soundcraft_model::ChannelFormat::Stereo;
}

/// Where a fade drag presses and where it releases: the curve midpoint (bend) or the fade's end (length).
fn fade_drag_points(
    session: &soundcraft_model::Session,
    tl: Rect,
    lane: Rect,
    clip: soundcraft_model::ClipId,
    fade_in: bool,
    bend: bool,
) -> (Pos2, Pos2) {
    let c = session.find_clip(clip).unwrap().1;
    let (xs, xe) = (x_of(session, tl, c.start), x_of(session, tl, c.end()));
    if bend {
        let midpoint = fade_midpoint(session, tl, lane, c, fade_in).unwrap();
        (midpoint, midpoint - vec2(0.0, 16.0))
    } else {
        (pos2(if fade_in { xs + 6.0 } else { xe - 6.0 }, lane.min.y + 4.0), pos2(xs + (xe - xs) * if fade_in { 0.7 } else { 0.3 }, lane.min.y + 4.0))
    }
}

fn fade_waveform_case(channels: usize, fade_in: bool, bend: bool, mode: &str) {
    let mut h = smart_demo();
    let tl = timeline(&h);
    let (clip, lane) = clip_on_screen(&h, |xs, xe| xs > tl.min.x + 30.0 && xe < tl.max.x - 100.0 && xe - xs > 100.0);
    let (tid, _) = h.state().engine.session().find_clip(clip.id).unwrap();
    let neighbour = h.state().engine.session().track(tid).unwrap().clips().iter().find(|c| c.id != clip.id && c.start >= clip.end()).unwrap().clone();
    let source = clip.source().unwrap();
    if channels == 2 {
        make_stereo(&mut h, tid, source);
    }
    if mode == "power" {
        h.state_mut().engine.execute("view.waveform_power", &json!({})).unwrap();
    }
    h.state_mut().engine.execute("view.waveform_rectified", &json!({"value": mode == "rectified"})).unwrap();
    h.state_mut().engine.execute("view.waveform_outlines", &json!({"value": mode == "outlines"})).unwrap();
    h.state_mut().engine.execute("view.waveform_zoom", &json!({"value": 1.4})).unwrap();
    let c = h.state_mut().engine.session_mut().find_clip_mut(clip.id).unwrap();
    c.gain_db = -3.0;
    c.gain_env = vec![(0, -3.0), (c.length, 3.0)];
    let target = soundcraft_model::Fade {
        len: if bend { c.length * 2 / 3 } else { c.length / 4 },
        shape: soundcraft_model::FadeShape::SCurve,
        curvature: 0.0,
    };
    let other = soundcraft_model::Fade { len: c.length / 8, shape: soundcraft_model::FadeShape::Linear, curvature: 0.2 };
    (c.fade_in, c.fade_out) = if fade_in { (target, other) } else { (other, target) };
    h.step();
    let before = h.state().engine.session().clone();
    let undo_len = h.state().engine.undo_history().len();
    let audio = before.pool.get(source).unwrap().clone();
    let (xs, xe) = (x_of(&before, tl, clip.start), x_of(&before, tl, clip.end()));
    let clip_rect = Rect::from_min_max(pos2(xs, lane.min.y), pos2(xe, lane.max.y)).intersect(tl);
    let neighbour_rect =
        Rect::from_min_max(pos2(x_of(&before, tl, neighbour.start), lane.min.y), pos2(x_of(&before, tl, neighbour.end()), lane.max.y)).intersect(tl);
    let original = waveform_geometry(&h, clip_rect);
    let neighbour_wave = waveform_geometry(&h, neighbour_rect);
    assert_eq!(original.len(), channels);
    let side = if fade_in { "in" } else { "out" };
    let operation = if bend { "bend" } else { "length" };
    let screenshot = channels == 1 && mode == "peak";
    if screenshot {
        fade_shot(&mut h, &format!("waveform-{side}-{operation}-before"));
    }
    let (press, to) = fade_drag_points(&before, tl, lane, clip.id, fade_in, bend);
    h.hover_at(press);
    h.drag_at(press);
    h.hover_at(to);
    h.step();
    h.step();
    assert!(if bend {
        matches!(h.state().gesture, Some(Gesture::FadeCurve { .. }))
    } else {
        matches!(h.state().gesture, Some(Gesture::Fade { .. }))
    });
    let preview = waveform_geometry(&h, clip_rect);
    assert_eq!(preview.len(), channels);
    for channel in 0..channels {
        assert_ne!(
            preview[channel], original[channel],
            "the waveform must respond while the button is held: {side}, {operation}, {mode}, channel={channel}"
        );
    }
    assert_eq!(waveform_geometry(&h, neighbour_rect), neighbour_wave);
    assert_eq!(h.state().engine.session(), &before);
    assert_eq!(h.state().engine.undo_history().len(), undo_len);
    assert!(std::sync::Arc::ptr_eq(h.state().engine.session().pool.get(source).unwrap(), &audio), "preview must retain cached media and peaks");
    if screenshot {
        fade_shot(&mut h, &format!("waveform-{side}-{operation}-preview"));
    }
    h.drop_at(to);
    h.step();
    assert!(h.state().gesture.is_none());
    assert_eq!(waveform_geometry(&h, clip_rect), preview, "release must not cause a waveform jump");
    assert_eq!(waveform_geometry(&h, neighbour_rect), neighbour_wave);
    assert_eq!(h.state().engine.undo_history().len(), undo_len + 1);
    assert!(std::sync::Arc::ptr_eq(h.state().engine.session().pool.get(source).unwrap(), &audio));
    if screenshot {
        fade_shot(&mut h, &format!("waveform-{side}-{operation}-released"));
    }
    assert!(h.state_mut().engine.undo());
    assert_eq!(h.state().engine.session(), &before);
    h.step();
    assert_eq!(waveform_geometry(&h, clip_rect), original);
}

#[test]
fn waveforms_follow_fade_drags_before_release_and_match_the_committed_waveform() {
    for channels in [1, 2] {
        for fade_in in [true, false] {
            for bend in [false, true] {
                for mode in ["peak", "power", "rectified", "outlines"] {
                    fade_waveform_case(channels, fade_in, bend, mode);
                }
            }
        }
    }
}

#[test]
fn fade_drag_previews_and_commits_stay_inside_the_clip() {
    for fade_in in [true, false] {
        for release_outside in [false, true] {
            let mut h = smart_demo();
            let tl = timeline(&h);
            let (clip, lane) = clip_on_screen(&h, |xs, xe| xs > tl.min.x + 30.0 && xe < tl.max.x - 100.0 && xe - xs > 100.0);
            let s = h.state().engine.session();
            let (xs, xe) = (x_of(s, tl, clip.start), x_of(s, tl, clip.end()));
            let corner = pos2(if fade_in { xs + 6.0 } else { xe - 6.0 }, lane.min.y + 4.0);
            let before = s.clone();
            let undo_len = h.state().engine.undo_history().len();
            start_drag(&mut h, corner);
            assert!(matches!(h.state().gesture, Some(Gesture::Fade { fade_in: side, .. }) if side == fade_in));
            let name = if fade_in { "fade-in" } else { "fade-out" };
            for (label, x) in [("left", xs - 60.0), ("right", xe + 60.0), ("inside", (xs + xe) / 2.0)] {
                h.hover_at(pos2(x, corner.y));
                h.step();
                let s = h.state().engine.session();
                let range = fade_drag_range(&clip, fade_in, sample_at(s, tl, x)).unwrap();
                let curves = fade_curves(&h, Rect::from_min_max(pos2(xs, lane.min.y), pos2(xe, lane.max.y)));
                assert_eq!(curves.len(), 1, "only one fade curve should be painted");
                let (curve, clip_rect) = &curves[0];
                let points = &curve.points;
                assert_eq!(points.first().unwrap().x, x_of(s, tl, range.start));
                assert_eq!(points.last().unwrap().x, x_of(s, tl, range.end));
                assert!(points.iter().all(|p| p.x >= xs && p.x <= xe && lane.contains(*p)));
                assert!(clip_rect.min.x >= xs && clip_rect.max.x <= xe);
                assert_eq!(h.state().engine.session(), &before, "drag must only preview");
                if !release_outside {
                    fade_shot(&mut h, &format!("{name}-{label}"));
                }
            }
            // Releasing at a new point without an intervening move must use that point.
            let release = pos2(if release_outside { if fade_in { xe + 60.0 } else { xs - 60.0 } } else { xs + (xe - xs) * 0.3 }, corner.y);
            h.drop_at(release);
            h.step();
            assert!(h.state().gesture.is_none());
            let range = fade_drag_range(&clip, fade_in, sample_at(&before, tl, release.x)).unwrap();
            let mut expected = before.clone();
            let c = expected.find_clip_mut(clip.id).unwrap();
            let fade = soundcraft_model::Fade { len: range.end - range.start, shape: soundcraft_model::FadeShape::SCurve, curvature: 0.0 };
            if fade_in {
                c.fade_in = fade;
            } else {
                c.fade_out = fade;
            }
            assert_eq!(h.state().engine.session(), &expected);
            assert_eq!(h.state().engine.undo_history().len(), undo_len + 1);
            if release_outside {
                assert_eq!(fade.len, clip.length);
                fade_shot(&mut h, &format!("{name}-committed"));
            }
            assert!(h.state_mut().engine.undo());
            assert_eq!(h.state().engine.session(), &before);
            assert!(h.state_mut().engine.redo());
            assert_eq!(h.state().engine.session(), &expected);
        }
    }
}

#[test]
fn a_fade_drag_replaces_the_old_curve_and_matches_the_released_curve() {
    for fade_in in [true, false] {
        for show_name in [true, false] {
            let mut h = smart_demo();
            h.state_mut().engine.execute("view.clip_name", &json!({"value": show_name})).unwrap();
            h.step();
            let tl = timeline(&h);
            let (clip, lane) = clip_on_screen(&h, |xs, xe| xs > tl.min.x + 30.0 && xe < tl.max.x - 100.0 && xe - xs > 100.0);
            let c = h.state_mut().engine.session_mut().find_clip_mut(clip.id).unwrap();
            c.fade_in = soundcraft_model::Fade { len: c.length / 8, shape: soundcraft_model::FadeShape::Linear, curvature: 0.0 };
            c.fade_out = soundcraft_model::Fade { len: c.length / 8, shape: soundcraft_model::FadeShape::EqualPower, curvature: 0.0 };
            h.step();
            let s = h.state().engine.session();
            let (xs, xe) = (x_of(s, tl, clip.start), x_of(s, tl, clip.end()));
            let clip_rect = Rect::from_min_max(pos2(xs, lane.min.y), pos2(xe, lane.max.y));
            let original = fade_curves(&h, clip_rect);
            assert_eq!(original.len(), 2);
            let (edited, opposite) = if fade_in { (0, 1) } else { (1, 0) };
            let before = s.clone();
            let corner = pos2(if fade_in { xs + 6.0 } else { xe - 6.0 }, lane.min.y + 4.0);
            start_drag(&mut h, corner);
            let to = pos2(if fade_in { xs + (xe - xs) * 0.65 } else { xs + (xe - xs) * 0.35 }, corner.y);
            h.hover_at(to);
            h.step();
            let preview = fade_curves(&h, clip_rect);
            assert_eq!(preview.len(), 2, "one curve per side, without the old curve underneath");
            assert_ne!(preview[edited], original[edited]);
            assert_eq!(preview[opposite], original[opposite]);
            assert_eq!(h.state().engine.session(), &before);
            assert!(!h.output().shapes.iter().any(|shape| {
                matches!(&shape.shape, Shape::LineSegment { points, stroke } if stroke.width == 2.0 && stroke.color == Color32::WHITE && points.iter().all(|p| clip_rect.contains(*p)))
            }), "the straight preview must be gone");
            let side = if fade_in { "in" } else { "out" };
            if show_name {
                fade_shot(&mut h, &format!("fade-{side}-curve-dragging"));
            }
            h.drop_at(to);
            h.step();
            assert_eq!(fade_curves(&h, clip_rect), preview, "curve geometry, thickness and colour must be identical after release");
            if show_name {
                fade_shot(&mut h, &format!("fade-{side}-curve-released"));
            }
        }
    }
}

#[test]
fn fade_curve_sampling_keeps_steep_bends_below_a_quarter_pixel_error() {
    for (width, height) in [(420.0, 180.0), (75.0, 320.0), (10_000.0, 80.0)] {
        let body = Rect::from_min_size(Pos2::ZERO, vec2(width, height));
        for scale in [1.0, 2.0, 4.0] {
            for shape in soundcraft_model::FadeShape::ALL {
                for curvature in [-1.0, 1.0] {
                    for fade_in in [true, false] {
                        let fade = soundcraft_model::Fade { len: 1000, shape, curvature };
                        let points = fade_curve_points(fade, fade_in, 0.0, width, body, scale);
                        assert!(points.len() > 17 && points.len() <= 4097);
                        assert_eq!((points.len() - 1) % 2, 0);
                        let segments = (points.len() - 1) as f32;
                        for (i, pair) in points.windows(2).enumerate() {
                            let line = pair[1] - pair[0];
                            for fraction in [0.25, 0.5, 0.75] {
                                let t = (i as f32 + fraction) / segments;
                                let actual = pos2(width * t, height - height * fade.gain(if fade_in { t } else { 1.0 - t }));
                                let along = ((actual - pair[0]).dot(line) / line.length_sq()).clamp(0.0, 1.0);
                                let distance = actual.distance(pair[0] + line * along) * scale;
                                assert!(
                                    distance < 0.25,
                                    "{width}x{height}, scale={scale}, {shape:?}, curve={curvature}, side={fade_in}, error={distance}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
    let body = Rect::from_min_size(Pos2::ZERO, vec2(1e20, 1e20));
    for scale in [f32::NAN, f32::INFINITY, 1.0] {
        let points = fade_curve_points(soundcraft_model::Fade::default(), true, 0.0, 1e20, body, scale);
        assert!(points.len() <= 4097);
    }
}

#[test]
fn narrow_fades_take_few_points_and_stay_within_a_quarter_pixel() {
    for width in [0.2f32, 1.0, 3.0, 12.0] {
        for height in [40.0f32, 320.0] {
            let body = Rect::from_min_size(Pos2::ZERO, vec2(width, height));
            for scale in [1.0, 2.0] {
                for shape in soundcraft_model::FadeShape::ALL {
                    for curvature in [-1.0, 0.0, 1.0] {
                        let fade = soundcraft_model::Fade { len: 1000, shape, curvature };
                        let points = fade_curve_points(fade, true, 0.0, width, body, scale);
                        assert!(points.len() <= ((width * scale * 4.0).ceil() as usize + 4), "{width} wide: {} points", points.len());
                        assert_eq!((points.len() - 1) % 2, 0, "an exact midpoint");
                        let segments = (points.len() - 1) as f32;
                        for (i, pair) in points.windows(2).enumerate() {
                            let line = pair[1] - pair[0];
                            for fraction in [0.1, 0.25, 0.5, 0.75, 0.9] {
                                let t = (i as f32 + fraction) / segments;
                                let actual = pos2(width * t, height - height * fade.gain(t));
                                let along =
                                    if line.length_sq() > 0.0 { ((actual - pair[0]).dot(line) / line.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
                                let distance = actual.distance(pair[0] + line * along) * scale;
                                assert!(distance < 0.25, "{width}x{height}, scale={scale}, {shape:?}, curve={curvature}, error={distance}");
                            }
                        }
                    }
                }
            }
        }
    }
}

fn painted_fade_control(h: &Harness<SoundApp>, clip_rect: Rect) -> Pos2 {
    let controls: Vec<_> = h
        .output()
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            Shape::Circle(circle) if circle.radius == 3.5 && clip_rect.contains(circle.center) => {
                let radius = circle.radius + circle.stroke.width * 0.5;
                for offset in [vec2(radius, 0.0), vec2(-radius, 0.0), vec2(0.0, radius), vec2(0.0, -radius)] {
                    assert!(shape.clip_rect.contains(circle.center + offset), "the complete control must remain visible");
                }
                Some(circle.center)
            }
            _ => None,
        })
        .collect();
    assert_eq!(controls.len(), 1, "the midpoint must stay visible without hover or a held mouse button");
    controls[0]
}

#[test]
fn fade_midpoint_handles_remain_visible_and_can_be_grabbed_again() {
    for fade_in in [true, false] {
        for show_name in [true, false] {
            for shape in [soundcraft_model::FadeShape::SCurve, soundcraft_model::FadeShape::Exponential] {
                for height in ["micro", "jumbo"] {
                    let mut h = smart_demo();
                    let tl = timeline(&h);
                    let (clip, _) = clip_on_screen(&h, |xs, xe| xs > tl.min.x + 30.0 && xe < tl.max.x - 100.0 && xe - xs > 100.0);
                    let (tid, _) = h.state().engine.session().find_clip(clip.id).unwrap();
                    let spp = h.state().engine.session().edit.zoom.samples_per_px * 0.5;
                    h.state_mut().engine.execute("view.clip_name", &json!({"value": show_name})).unwrap();
                    h.state_mut().engine.execute("track.height", &json!({"tracks": [tid.0], "height": height})).unwrap();
                    h.state_mut().engine.execute("view.zoom_set", &json!({"samples_per_px": spp})).unwrap();
                    h.state_mut().engine.execute("view.scroll", &json!({"to": clip.start - clip.length / 5})).unwrap();
                    let c = h.state_mut().engine.session_mut().find_clip_mut(clip.id).unwrap();
                    let fade = soundcraft_model::Fade { len: c.length * 2 / 3, shape, curvature: 0.0 };
                    if fade_in {
                        c.fade_in = fade;
                    } else {
                        c.fade_out = fade;
                    }
                    h.step();
                    let row = h.state().edit_layout.rows.iter().find(|(id, _)| *id == tid.0).unwrap().1;
                    let lane = lane_rect(h.state().engine.session().track(tid).unwrap(), rect(row), tl);
                    let s = h.state().engine.session();
                    let clip_rect = Rect::from_min_max(pos2(x_of(s, tl, clip.start), lane.min.y), pos2(x_of(s, tl, clip.end()), lane.max.y));
                    let control = painted_fade_control(&h, clip_rect);
                    let undo_len = h.state().engine.undo_history().len();
                    start_drag(&mut h, control);
                    let outside = control + vec2(0.0, 500.0);
                    h.hover_at(outside);
                    h.step();
                    h.drop_at(outside);
                    h.step();
                    let c = h.state().engine.session().find_clip(clip.id).unwrap().1;
                    assert_eq!(if fade_in { c.fade_in.curvature } else { c.fade_out.curvature }, -1.0);
                    assert!(h.state().gesture.is_none());
                    painted_fade_control(&h, clip_rect);
                    let side = if fade_in { "in" } else { "out" };
                    let screenshot = show_name && height == "jumbo" && shape == soundcraft_model::FadeShape::SCurve;
                    if screenshot {
                        fade_shot(&mut h, &format!("fade-{side}-smooth-released"));
                    }
                    for iteration in 0..2 {
                        let before = h.state().engine.session().clone();
                        let control = painted_fade_control(&h, clip_rect);
                        h.hover_at(control);
                        h.step();
                        assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::ResizeVertical);
                        start_drag(&mut h, control);
                        let to = control - vec2(0.0, (lane.height() - 2.0) * 0.1);
                        h.hover_at(to);
                        h.step();
                        assert!(
                            matches!(h.state().gesture, Some(Gesture::FadeCurve { clip: id, fade_in: side, .. }) if id == clip.id && side == fade_in)
                        );
                        h.drop_at(to);
                        h.step();
                        let c = h.state().engine.session().find_clip(clip.id).unwrap().1;
                        let current = if fade_in { c.fade_in } else { c.fade_out };
                        let previous = before.find_clip(clip.id).unwrap().1;
                        let previous = if fade_in { previous.fade_in } else { previous.fade_out };
                        assert!(current.curvature > previous.curvature);
                        assert_eq!((current.len, current.shape), (previous.len, previous.shape));
                        painted_fade_control(&h, clip_rect);
                        assert_eq!(h.state().engine.undo_history().len(), undo_len + iteration + 2);
                        if screenshot && iteration == 1 {
                            fade_shot(&mut h, &format!("fade-{side}-smooth-regrabbed"));
                        }
                        let after = h.state().engine.session().clone();
                        assert!(h.state_mut().engine.undo());
                        assert_eq!(h.state().engine.session(), &before);
                        assert!(h.state_mut().engine.redo());
                        assert_eq!(h.state().engine.session(), &after);
                    }
                }
            }
        }
    }
}

/// `session` with the clip's fade-in (or fade-out) curvature set.
fn with_curvature(session: &soundcraft_model::Session, clip: soundcraft_model::ClipId, fade_in: bool, curvature: f32) -> soundcraft_model::Session {
    let mut expected = session.clone();
    let c = expected.find_clip_mut(clip).unwrap();
    if fade_in {
        c.fade_in.curvature = curvature;
    } else {
        c.fade_out.curvature = curvature;
    }
    expected
}

/// The screenshot name for a fade bend drag.
fn bend_shot_name(fade_in: bool, dy: f32, stage: &str) -> String {
    let side = if fade_in { "in" } else { "out" };
    let direction = if dy < 0.0 { "up" } else { "down" };
    format!("fade-{side}-bend-{direction}-{stage}")
}

fn fade_midpoint_bend_case(fade_in: bool, show_name: bool, dy: f32) {
    let mut h = smart_demo();
    h.state_mut().engine.execute("view.clip_name", &json!({"value": show_name})).unwrap();
    h.step();
    let tl = timeline(&h);
    let (clip, lane) = clip_on_screen(&h, |xs, xe| xs > tl.min.x + 30.0 && xe < tl.max.x - 100.0 && xe - xs > 100.0);
    let c = h.state_mut().engine.session_mut().find_clip_mut(clip.id).unwrap();
    let target = soundcraft_model::Fade { len: c.length * 2 / 3, shape: soundcraft_model::FadeShape::SCurve, curvature: 0.0 };
    let other = soundcraft_model::Fade { len: c.length / 8, shape: soundcraft_model::FadeShape::Linear, curvature: -0.2 };
    (c.fade_in, c.fade_out) = if fade_in { (target, other) } else { (other, target) };
    h.step();
    let before = h.state().engine.session().clone();
    let clip_rect = Rect::from_min_max(pos2(x_of(&before, tl, clip.start), lane.min.y), pos2(x_of(&before, tl, clip.end()), lane.max.y));
    let original = fade_curves(&h, clip_rect);
    let (edited, opposite) = if fade_in { (0, 1) } else { (1, 0) };
    let middle = original[edited].0.points.len() / 2;
    let midpoint = original[edited].0.points[middle];
    let undo_len = h.state().engine.undo_history().len();
    h.hover_at(midpoint);
    h.step();
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::ResizeVertical);
    click(&mut h, midpoint);
    assert_eq!(h.state().engine.session(), &before, "clicking the curve control should not change the selection");
    h.drag_at(midpoint);
    let to = midpoint + vec2(0.0, dy);
    h.hover_at(to);
    h.step();
    h.step(); // Paint the frame requested when the drag gesture starts.
    let curvature = match h.state().gesture {
        Some(Gesture::FadeCurve { clip: id, fade_in: side, curvature, .. }) if id == clip.id && side == fade_in => curvature,
        _ => panic!("the midpoint must start a curve gesture"),
    };
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::ResizeVertical);
    assert!(if dy < 0.0 { curvature > 0.0 } else { curvature < 0.0 });
    let preview = fade_curves(&h, clip_rect);
    assert_eq!(preview.len(), 2);
    assert_eq!(preview[opposite], original[opposite]);
    assert_eq!(preview[edited].0.points.first(), original[edited].0.points.first());
    assert_eq!(preview[edited].0.points.last(), original[edited].0.points.last());
    assert_eq!(preview[edited].0.points[middle].x, midpoint.x);
    assert!(
        (preview[edited].0.points[middle].y - (midpoint.y + dy)).abs() < 0.001,
        "side={fade_in}, names={show_name}, dy={dy}, midpoint={midpoint:?}, drawn={:?}, gesture={:?}",
        preview[edited].0.points[middle],
        h.state().gesture
    );
    assert_eq!(h.state().engine.session(), &before);
    if show_name {
        fade_shot(&mut h, &bend_shot_name(fade_in, dy, "preview"));
    }
    h.drop_at(to);
    h.step();
    let expected = with_curvature(&before, clip.id, fade_in, curvature);
    assert_eq!(h.state().engine.session(), &expected);
    assert_eq!(fade_curves(&h, clip_rect), preview, "the released envelope must match the preview");
    let rel = if fade_in { target.len / 2 } else { clip.length - target.len / 2 };
    let previous_gain = before.find_clip(clip.id).unwrap().1.gain_at(rel);
    let new_gain = expected.find_clip(clip.id).unwrap().1.gain_at(rel);
    assert!(if dy < 0.0 { new_gain > previous_gain } else { new_gain < previous_gain });
    assert_eq!(h.state().engine.undo_history().len(), undo_len + 1);
    if show_name {
        fade_shot(&mut h, &bend_shot_name(fade_in, dy, "released"));
    }
    assert!(h.state_mut().engine.undo());
    assert_eq!(h.state().engine.session(), &before);
    assert!(h.state_mut().engine.redo());
    assert_eq!(h.state().engine.session(), &expected);
}

#[test]
fn fade_midpoints_drag_vertically_without_moving_the_endpoints() {
    for fade_in in [true, false] {
        for show_name in [true, false] {
            for dy in [-16.0, 16.0] {
                fade_midpoint_bend_case(fade_in, show_name, dy);
            }
        }
    }
}

#[test]
fn fade_curve_drags_cancel_safely_or_return_to_the_original_curve() {
    for invalidate in [0, 1, 2] {
        let mut h = smart_demo();
        let tl = timeline(&h);
        let (clip, lane) = clip_on_screen(&h, |xs, xe| xs > tl.min.x + 30.0 && xe < tl.max.x - 100.0 && xe - xs > 100.0);
        let c = h.state_mut().engine.session_mut().find_clip_mut(clip.id).unwrap();
        c.fade_out = soundcraft_model::Fade { len: c.length * 2 / 3, shape: soundcraft_model::FadeShape::SCurve, curvature: 0.0 };
        h.step();
        let midpoint = fade_midpoint(h.state().engine.session(), tl, lane, h.state().engine.session().find_clip(clip.id).unwrap().1, false).unwrap();
        let before = h.state().engine.session().clone();
        let undo_len = h.state().engine.undo_history().len();
        start_drag(&mut h, midpoint);
        h.hover_at(midpoint - vec2(0.0, 16.0));
        h.step();
        assert!(matches!(h.state().gesture, Some(Gesture::FadeCurve { .. })));
        if invalidate == 1 {
            h.state_mut().engine.session_mut().find_clip_mut(clip.id).unwrap().length = 0;
        } else if invalidate == 2 {
            let (tid, _) = before.find_clip(clip.id).unwrap();
            h.state_mut().engine.session_mut().track_mut(tid).unwrap().playlist_mut().unwrap().clips.retain(|c| c.id != clip.id);
        }
        h.hover_at(midpoint);
        h.step();
        h.drop_at(midpoint);
        h.step();
        assert!(h.state().gesture.is_none());
        assert_eq!(h.state().engine.undo_history().len(), undo_len);
        if invalidate == 0 {
            assert_eq!(h.state().engine.session(), &before);
        }
    }
}

#[test]
fn existing_fades_drag_from_their_upper_curve_endpoints() {
    for fade_in in [true, false] {
        for show_name in [true, false] {
            for full_length in [false, true] {
                let mut h = smart_demo();
                h.state_mut().engine.execute("view.clip_name", &json!({"value": show_name})).unwrap();
                h.step();
                let tl = timeline(&h);
                let (clip, lane) = clip_on_screen(&h, |xs, xe| xs > tl.min.x + 30.0 && xe < tl.max.x - 100.0 && xe - xs > 100.0);
                let len = if full_length { clip.length } else { clip.length * 2 / 3 };
                let c = h.state_mut().engine.session_mut().find_clip_mut(clip.id).unwrap();
                let fade = soundcraft_model::Fade { len, shape: soundcraft_model::FadeShape::SCurve, curvature: 0.35 };
                if fade_in {
                    c.fade_in = fade;
                } else {
                    c.fade_out = fade;
                }
                h.step();
                let s = h.state().engine.session();
                let (xs, xe) = (x_of(s, tl, clip.start), x_of(s, tl, clip.end()));
                let curves = fade_curves(&h, Rect::from_min_max(pos2(xs, lane.min.y), pos2(xe, lane.max.y)));
                assert_eq!(curves.len(), 1);
                let curve = &curves[0].0;
                // Take the handle from the painted curve, rather than duplicating hit geometry.
                let head = *if fade_in { curve.points.last() } else { curve.points.first() }.unwrap();
                let press = head + vec2(3.0, 2.0);
                if fade_in && full_length {
                    let (tid, _) = s.find_clip(clip.id).unwrap();
                    assert_ne!(
                        clip_at(s.track(tid).unwrap(), sample_at(s, tl, press.x)).unwrap().id,
                        clip.id,
                        "the pointer should be over the adjacent clip"
                    );
                }
                let before = s.clone();
                let undo_len = h.state().engine.undo_history().len();
                h.hover_at(press);
                h.step();
                assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::ResizeNwSe);
                let side = if fade_in { "in" } else { "out" };
                if show_name && !full_length {
                    fade_shot(&mut h, &format!("fade-{side}-endpoint-hover"));
                }
                h.drag_at(press);
                let to = head + vec2(if fade_in { -35.0 } else { 35.0 }, 0.0);
                h.hover_at(to);
                h.step();
                assert!(matches!(h.state().gesture, Some(Gesture::Fade { clip: id, fade_in: side, .. }) if id == clip.id && side == fade_in));
                assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::ResizeNwSe);
                assert_eq!(h.state().engine.session(), &before, "pressing the handle must not move the edit selection");
                if show_name && !full_length {
                    fade_shot(&mut h, &format!("fade-{side}-endpoint-dragging"));
                }
                h.drop_at(to);
                h.step();
                let range = fade_drag_range(&clip, fade_in, sample_at(&before, tl, to.x)).unwrap();
                let mut expected = before.clone();
                let c = expected.find_clip_mut(clip.id).unwrap();
                let fade = soundcraft_model::Fade { len: range.end - range.start, shape: soundcraft_model::FadeShape::SCurve, curvature: 0.35 };
                assert!(fade.len < len);
                if fade_in {
                    c.fade_in = fade;
                } else {
                    c.fade_out = fade;
                }
                assert_eq!(h.state().engine.session(), &expected);
                assert_eq!(h.state().engine.undo_history().len(), undo_len + 1);
                assert!(h.state_mut().engine.undo());
                assert_eq!(h.state().engine.session(), &before);
            }
        }
    }
}

#[test]
fn existing_fade_handles_preserve_selector_and_other_smart_tool_zones() {
    let mut h = smart_demo();
    let tl = timeline(&h);
    let (clip, lane) = clip_on_screen(&h, |xs, xe| xs > tl.min.x + 30.0 && xe < tl.max.x - 100.0 && xe - xs > 100.0);
    let c = h.state_mut().engine.session_mut().find_clip_mut(clip.id).unwrap();
    c.fade_out = soundcraft_model::Fade { len: c.length / 2, shape: soundcraft_model::FadeShape::SCurve, curvature: 0.0 };
    h.step();
    let s = h.state().engine.session();
    let rect = Rect::from_min_max(pos2(x_of(s, tl, clip.start), lane.min.y), pos2(x_of(s, tl, clip.end()), lane.max.y));
    let curves = fade_curves(&h, rect);
    let head = *curves[0].0.points.first().unwrap();
    h.hover_at(head + vec2(0.0, 16.0));
    h.step();
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::Text);
    h.state_mut().engine.execute("edit.tool", &json!({"tool": "selector"})).unwrap();
    h.step();
    h.hover_at(head);
    h.step();
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::Text);
    start_drag(&mut h, head);
    assert!(matches!(h.state().gesture, Some(Gesture::Select { .. })));
    h.drop_at(head + vec2(20.0, 0.0));
    h.step();
}

#[test]
fn a_fade_drag_handles_its_clip_shrinking_to_one_sample() {
    for fade_in in [true, false] {
        let mut h = smart_demo();
        let tl = timeline(&h);
        let (clip, lane) = clip_on_screen(&h, |xs, xe| xs > tl.min.x + 20.0 && xe < tl.max.x - 20.0 && xe - xs > 100.0);
        let s = h.state().engine.session();
        let corner = pos2(x_of(s, tl, if fade_in { clip.start } else { clip.end() }) + if fade_in { 6.0 } else { -6.0 }, lane.min.y + 4.0);
        start_drag(&mut h, corner);
        assert!(matches!(h.state().gesture, Some(Gesture::Fade { .. })));
        let c = h.state_mut().engine.session_mut().find_clip_mut(clip.id).unwrap();
        c.length = 1;
        c.clamp_fades();
        let undo_len = h.state().engine.undo_history().len();
        h.drop_at(corner + vec2(40.0, 0.0));
        h.step();
        let c = h.state().engine.session().find_clip(clip.id).unwrap().1;
        assert_eq!(if fade_in { c.fade_in.len } else { c.fade_out.len }, 1);
        assert_eq!(h.state().engine.undo_history().len(), undo_len + 1);
        assert!(h.state().gesture.is_none());
    }
}

#[test]
fn a_fade_drag_cancels_if_its_clip_disappears() {
    let mut h = smart_demo();
    let tl = timeline(&h);
    let (clip, lane) = clip_on_screen(&h, |xs, xe| xs > tl.min.x + 20.0 && xe - xs > 100.0);
    let corner = pos2(x_of(h.state().engine.session(), tl, clip.start) + 6.0, lane.min.y + 4.0);
    start_drag(&mut h, corner);
    assert!(matches!(h.state().gesture, Some(Gesture::Fade { .. })));
    let (tid, _) = h.state().engine.session().find_clip(clip.id).unwrap();
    h.state_mut().engine.session_mut().track_mut(tid).unwrap().playlist_mut().unwrap().clips.retain(|c| c.id != clip.id);
    let undo_len = h.state().engine.undo_history().len();
    h.hover_at(corner + vec2(40.0, 0.0));
    h.step();
    h.drop_at(corner + vec2(40.0, 0.0));
    h.step();
    assert!(h.state().gesture.is_none());
    assert_eq!(h.state().engine.undo_history().len(), undo_len);
}

#[test]
fn a_fade_drag_survives_its_clip_shrinking_to_nothing() {
    let mut h = smart_demo();
    let tl = timeline(&h);
    let (clip, lane) = clip_on_screen(&h, |xs, xe| xs > tl.min.x + 20.0 && xe - xs > 100.0);
    let corner = pos2(x_of(h.state().engine.session(), tl, clip.start) + 6.0, lane.min.y + 4.0);
    start_drag(&mut h, corner);
    assert!(matches!(h.state().gesture, Some(Gesture::Fade { .. })));
    if let Some(c) = h.state_mut().engine.session_mut().find_clip_mut(clip.id) {
        c.length = 0;
    }
    let undo_len = h.state().engine.undo_history().len();
    h.hover_at(corner + vec2(20.0, 0.0));
    h.step();
    assert!(h.state().gesture.is_none());
    h.drop_at(corner + vec2(20.0, 0.0));
    h.step();
    assert!(h.state().gesture.is_none());
    assert_eq!(h.state().engine.undo_history().len(), undo_len);
}

#[test]
fn a_drag_keeps_going_when_its_row_scrolls_away() {
    let mut h = harness(20);
    let (ids, a) = (row_ids(&h), lane_point(&h, 0));
    start_drag(&mut h, a);
    h.state_mut().edit_layout.scroll_y = 500.0;
    h.step();
    assert!(row(&h, 0).max.y < timeline(&h).min.y, "the first row is still on screen");
    let b = lane_point(&h, 8);
    h.hover_at(b);
    h.drop_at(b);
    h.step();
    assert_eq!(h.state().engine.session().edit.selected_tracks, ids[..=8]);
    assert!(h.state().gesture.is_none(), "the drag outlived the release");
}

#[test]
fn a_gesture_left_over_after_the_release_is_dropped() {
    let mut h = harness(1);
    let track = row_ids(&h)[0];
    h.state_mut().gesture = Some(Gesture::Scrub { track, last: 0, anchor: None });
    h.step();
    assert!(h.state().gesture.is_none());
}

#[test]
fn scrubber_drag_tracks_both_directions_and_releases_while_stopped() {
    let mut h = harness(1);
    h.state_mut().engine.execute("edit.tool", &json!({"tool": "scrubber"})).unwrap();
    let start = lane_point(&h, 0);
    start_drag(&mut h, start);
    let track = row_ids(&h)[0];
    assert!(matches!(h.state().gesture, Some(Gesture::Scrub { track: id, .. }) if id == track));
    let right = start + vec2(120.0, 0.0);
    h.hover_at(right);
    h.step();
    let forward = h.state().engine.session().edit.playhead;
    assert!(forward > 0);
    h.hover_at(start);
    h.step();
    assert!(h.state().engine.session().edit.playhead < forward);
    assert!(!h.state().engine.transport.playing);
    h.drop_at(start);
    h.step();
    assert!(h.state().gesture.is_none());
    assert!(!h.state().engine.transport.playing);
}

#[test]
fn scrub_then_shift_scrub_selects_the_exact_release_boundaries_in_both_directions() {
    let mut h = harness(2);
    h.state_mut().engine.execute("edit.tool", &json!({"tool": "scrubber"})).unwrap();
    let track = row_ids(&h)[1];
    h.state_mut().engine.execute("edit.select", &json!({"tracks": [track.0], "start": 0, "exact": true})).unwrap();
    let origin = lane_point(&h, 1);
    let left = origin + vec2(50.0, 0.0);
    let right = origin + vec2(200.0, 0.0);
    let sample = |p: Pos2| super::layout::sample_at(h.state().engine.session(), timeline(&h), p.x);
    let expected = Range::new(sample(left), sample(right));
    let undo_len = h.state().engine.undo_history().len();
    for (first, second, a, b) in [(left, right, expected.start, expected.end), (right, left, expected.end, expected.start)] {
        start_drag(&mut h, origin);
        h.drop_at(first);
        h.step();
        let edit = &h.state().engine.session().edit;
        assert_eq!(edit.selection, Range::point(a));
        assert_eq!(edit.selected_tracks, vec![track]);

        h.input_mut().events.push(egui::Event::ModifiersChanged(egui::Modifiers::SHIFT));
        h.hover_at(first);
        h.event(egui::Event::PointerButton { pos: first, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::SHIFT });
        h.hover_at(first.lerp(second, 0.5));
        h.step();
        assert!(matches!(h.state().gesture, Some(Gesture::Scrub { anchor: Some(at), .. }) if at == a));
        h.hover_at(first.lerp(second, 0.75));
        h.step();
        assert_eq!(h.state().engine.session().edit.selection, Range::point(a));

        // Releasing Shift before the pointer does not lose the starting boundary.
        h.input_mut().events.push(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
        h.drop_at(second);
        h.step();
        let edit = &h.state().engine.session().edit;
        assert_eq!(edit.selection, expected);
        assert_eq!(edit.playhead, b);
        assert_eq!(edit.selected_tracks, vec![track]);
        assert!(!h.state().engine.transport.playing);
        assert!(h.state().gesture.is_none());
    }
    assert_eq!(h.state().engine.undo_history().len(), undo_len);
}

#[test]
fn shift_trim_audition_commits_the_release_edge_in_one_undo_step() {
    use soundcraft_model::{ChannelFormat, FileFormat};
    let mut s = Session::default();
    s.edit.zoom.samples_per_px = 64.0;
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Trim audition"));
    let mut samples = vec![0.0; 26_000];
    samples[12_000..12_032].fill(0.5);
    samples[16_000..16_032].fill(-0.5);
    let audio = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![samples] };
    let source = soundcraft_engine::io::add_source(&mut s, "Transient pair", audio, None, FileFormat::Wav);
    let clip = Clip::audio(s.new_clip_id(), "Pair", source, 0, 0, 20_000);
    let id = clip.id;
    ops::place_clip(&mut s, track, clip);
    let mut engine = soundcraft_engine::Engine::new(s);
    engine.execute("edit.mode", &json!({"mode": "slip"})).unwrap();
    engine.execute("edit.tool", &json!({"tool": "trim"})).unwrap();
    let mut h = harness_with(engine);
    let before = h.state().engine.session_arc();
    let undo = h.state().engine.undo_history().len();
    let tl = timeline(&h);
    let lane = lane_rect(before.track(track).unwrap(), row(&h, 0), tl);
    let edge = pos2(x_of(&before, tl, 20_000) - 3.0, lane.center().y);
    let release = pos2(x_of(&before, tl, 12_000), lane.center().y);
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::SHIFT));
    start_drag(&mut h, edge);
    assert!(matches!(h.state().gesture, Some(Gesture::TrimEnd { clip, audition: true, .. }) if clip == id));
    h.hover_at(pos2(x_of(&before, tl, 15_000), lane.center().y));
    h.step();
    assert_eq!(h.state().engine.session(), before.as_ref());
    h.drop_at(release);
    h.step();
    let e = &mut h.state_mut().engine;
    let clip = e.session().find_clip(id).unwrap().1;
    assert_eq!((clip.start, clip.end()), (0, 12_000));
    assert!(!e.transport.playing);
    assert_eq!(e.undo_history().len(), undo + 1);
    assert!(e.undo());
    assert_eq!(e.session(), before.as_ref());
}

#[test]
fn alt_trim_stretches_either_edge_without_changing_pitch_and_undo_restores_the_source() {
    use soundcraft_model::{ChannelFormat, FileFormat};
    for (start, target) in [(false, 42_000), (true, 18_000)] {
        let mut s = Session::default();
        s.edit.zoom.samples_per_px = 64.0;
        let rate = s.sample_rate.hz();
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Stretch"));
        let samples = (0..24_000).map(|i| (std::f32::consts::TAU * 440.0 * i as f32 / rate as f32).sin() * 0.25).collect();
        let audio = craft_audio::AudioBuffer { sample_rate: rate, channels: vec![samples] };
        let source = soundcraft_engine::io::add_source(&mut s, "440 Hz", audio, None, FileFormat::Wav);
        let clip = Clip::audio(s.new_clip_id(), "Tone", source, 0, 12_000, 24_000);
        let id = clip.id;
        ops::place_clip(&mut s, track, clip);
        let mut engine = soundcraft_engine::Engine::new(s);
        engine.execute("edit.mode", &json!({"mode": "slip"})).unwrap();
        engine.execute("edit.tool", &json!({"tool": "trim"})).unwrap();
        let mut h = harness_with(engine);
        let before = h.state().engine.session_arc();
        let undo_len = h.state().engine.undo_history().len();
        let tl = timeline(&h);
        let lane = lane_rect(before.track(track).unwrap(), row(&h, 0), tl);
        let edge_x = if start { x_of(&before, tl, 12_000) + 3.0 } else { x_of(&before, tl, 36_000) - 3.0 };
        h.event(egui::Event::ModifiersChanged(egui::Modifiers::ALT));
        start_drag(&mut h, pos2(edge_x, lane.center().y));
        assert!(matches!(h.state().gesture, Some(Gesture::StretchEdge { clip, start: side, .. }) if clip == id && start == side));
        h.drop_at(pos2(x_of(&before, tl, target), lane.center().y));
        h.step();

        let e = &mut h.state_mut().engine;
        let after = e.session();
        let clip = after.find_clip(id).unwrap().1;
        assert_eq!(clip.range(), if start { Range::new(target, 36_000) } else { Range::new(12_000, target) });
        let source = clip.source().unwrap();
        let data = after.pool.get(source).unwrap().channel(0).unwrap();
        let middle = &data[data.len() / 4..data.len() * 3 / 4];
        let cycles = middle.windows(2).filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0).count();
        let hz = cycles as f64 * f64::from(rate) / middle.len() as f64;
        assert!((hz - 440.0).abs() < 20.0, "expected the original pitch, received {hz:.1} Hz");
        assert_eq!(e.undo_history().len(), undo_len + 1);
        assert!(e.undo());
        assert_eq!(e.session(), before.as_ref());
    }
}

#[test]
fn monophonic_elastic_properties_and_stretch_drag_keep_the_voiced_melody_and_its_rest() {
    use soundcraft_model::{ChannelFormat, FileFormat};

    const FRAMES: usize = 38_400;
    const NOTES: [(usize, usize, f32); 3] = [(0, 12_000, 173.0), (12_000, 24_000, 293.0), (26_400, FRAMES, 217.0)];
    let mut s = Session::default();
    s.edit.zoom.samples_per_px = 128.0;
    let rate = s.sample_rate.hz();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Voiced melody"));
    let mut samples = vec![0.0; FRAMES];
    for (start, end, hz) in NOTES {
        for (i, sample) in samples[start..end].iter_mut().enumerate() {
            let phase = std::f32::consts::TAU * i as f32 * hz / rate as f32;
            let envelope = i.min(end - start - 1 - i).min(240) as f32 / 240.0;
            *sample = envelope * (0.32 * phase.sin() + 0.13 * (2.0 * phase + 0.48).sin() + 0.066 * (3.0 * phase + 0.21).sin());
        }
    }
    let dry = vec![samples];
    let source = soundcraft_engine::io::add_source(
        &mut s,
        "Synthesized monophonic source",
        craft_audio::AudioBuffer { sample_rate: rate, channels: dry.clone() },
        None,
        FileFormat::Wav,
    );
    let clip = Clip::audio(s.new_clip_id(), "Melody", source, 0, 6_144, FRAMES as i64);
    let id = clip.id;
    ops::place_clip(&mut s, track, clip.clone());
    let mut h = harness_with(soundcraft_engine::Engine::new(s));
    h.state_mut().run("track.elastic", json!({"track": track.0, "algorithm": "monophonic"})).unwrap();
    h.state_mut().run("edit.mode", json!({"mode": "slip"})).unwrap();
    h.state_mut().run("edit.tool", json!({"tool": "trim"})).unwrap();
    h.run_steps(2);
    let before = h.state().engine.session_arc();
    let history = h.state().engine.undo_history().len();
    let check = |app: &SoundApp, ratio: f64| {
        let s = app.engine.session();
        let result = s.find_clip(id).unwrap().1;
        let length = (clip.length as f64 * ratio).round() as i64;
        assert_eq!(result.range(), Range::new(clip.start, clip.start + length));
        assert_eq!(result.stretch, 1.0);
        assert_eq!(s.pool.get(source).unwrap().buffer.channels, dry);
        let rendered = soundcraft_mix::render_clips(s, track, result.range());
        let mono = &rendered[0];
        assert_eq!(mono.len(), length as usize);
        let generic = soundcraft_dsp::offline::time_stretch(&dry, ratio, rate as f32);
        assert!(mono.iter().zip(&generic[0]).any(|(a, b)| (a - b).abs() > 0.07));
        for (start, end, expected) in NOTES {
            let middle = (((start + end) / 2) as f64 * ratio).round() as usize;
            let frame = &mono[middle - 1_200..middle + 1_200];
            let hz = soundcraft_dsp::pitch_detect::yin(frame, rate as f32, 90.0, 400.0, 0.15).expect("each voice is still pitched");
            assert!((hz - expected).abs() < 3.0, "expected {expected} Hz, got {hz} Hz");
            let peak = frame.iter().map(|x| x.abs()).fold(0.0_f32, f32::max);
            assert!(peak > 0.30, "the note must retain its waveform energy");
        }
        let rest = (25_200.0 * ratio).round() as usize;
        assert!(mono[rest - 120..rest + 120].iter().all(|sample| sample.abs() < 0.005));
        assert_eq!(app.engine.undo_history().len(), history + 1);
    };

    h.state_mut().run("clip.elastic_properties", json!({"clip": id.0, "ratio": 0.7})).unwrap();
    check(h.state(), 0.7);
    assert!(h.state_mut().engine.undo());
    assert_eq!(h.state().engine.session(), before.as_ref());
    h.run_steps(2);

    let tl = timeline(&h);
    let lane = lane_rect(before.track(track).unwrap(), row(&h, 0), tl);
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::ALT));
    start_drag(&mut h, pos2(x_of(&before, tl, clip.end()) - 3.0, lane.center().y));
    assert!(matches!(h.state().gesture, Some(Gesture::StretchEdge { clip, start: false, .. }) if clip == id));
    let target = clip.start + 57_600;
    h.drop_at(pos2(x_of(&before, tl, target), lane.center().y));
    h.step();
    check(h.state(), 1.5);
    assert!(h.state_mut().engine.undo());
    assert_eq!(h.state().engine.session(), before.as_ref());
}

#[test]
fn a_flick_past_the_last_track_selects_down_to_it() {
    let mut h = harness(4);
    let ids = row_ids(&h);
    let a = lane_point(&h, 1);
    let below = pos2(a.x + 60.0, row(&h, 3).max.y + 100.0);
    start_drag(&mut h, a);
    h.hover_at(below);
    h.drop_at(below);
    h.step();
    assert_eq!(h.state().engine.session().edit.selected_tracks, ids[1..]);
}

#[test]
fn dragging_past_the_bottom_scrolls_and_keeps_selecting() {
    let mut h = harness(20);
    let first = row_ids(&h)[0];
    let a = lane_point(&h, 0);
    let below = pos2(a.x + 60.0, timeline(&h).max.y + 40.0);
    start_drag(&mut h, a);
    h.hover_at(below);
    h.step();
    h.run_steps(60);
    assert!(h.state().edit_layout.scroll_y > 300.0, "scrolled {} px", h.state().edit_layout.scroll_y);
    h.drop_at(below);
    h.step();
    let tl = timeline(&h);
    let last_seen = h.state().edit_layout.rows.iter().filter(|(_, r)| r[1] < tl.max.y).count();
    let sel = &h.state().engine.session().edit.selected_tracks;
    assert_eq!((sel.first(), sel.len()), (Some(&first), last_seen));
}

#[test]
fn dragging_past_the_right_edge_scrolls_the_timeline() {
    let mut h = harness(2);
    let a = lane_point(&h, 0);
    let right = pos2(timeline(&h).max.x + 40.0, a.y);
    let s = h.state().engine.session();
    let (before, pointed) = (s.edit.zoom.scroll, sample_at(s, timeline(&h), right.x));
    start_drag(&mut h, a);
    h.hover_at(right);
    h.step();
    h.run_steps(30);
    h.drop_at(right);
    h.step();
    let s = h.state().engine.session();
    assert!(s.edit.zoom.scroll > before, "the timeline did not scroll");
    assert!(s.edit.selection.end > pointed, "the selection did not follow the scroll");
}

/// A pass redrawn by egui must still contribute one frame-time sample, measured from the host clock rather than
/// UI input time.
#[test]
fn a_redrawn_frame_counts_once_in_the_frame_time() {
    let mut h = harness(4);
    // The monotonic host clock, not the UI input time, drives frame statistics.
    let frame = |h: &mut Harness<SoundApp>| {
        h.state_mut().advance_test_clock(std::time::Duration::from_secs_f64(1.0 / 60.0));
        h.step();
    };
    for _ in 0..120 {
        frame(&mut h);
    }
    let button = |pos: Pos2, pressed: bool| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    for k in 0..30 {
        let at = lane_point(&h, k % 4) + vec2(k as f32 * 7.0, 0.0);
        h.hover_at(at);
        frame(&mut h);
        h.event(button(at, true));
        frame(&mut h);
        h.event(button(at, false));
        frame(&mut h);
    }
    let ms = h.state().frame_ms;
    assert!((ms - 1000.0 / 60.0).abs() < 0.5, "{ms} ms/frame");
}

#[test]
fn dragging_a_name_plate_down_drops_it_where_released() {
    let mut h = harness(4);
    let order = |h: &Harness<SoundApp>| -> Vec<TrackId> { h.state().engine.session().tracks.iter().map(|t| t.id).collect() };
    let before = order(&h);
    let grab = row(&h, 0).min + vec2(40.0, 12.0);
    let release = pos2(grab.x, row(&h, 2).min.y);
    drag(&mut h, grab, release);
    let want: Vec<TrackId> = [1, 0, 2, 3].iter().map(|&i| before[i]).collect();
    assert_eq!(order(&h), want);
}

#[test]
fn a_pencil_click_on_a_plugin_lane_uses_the_plugin_range() {
    let mut engine = soundcraft_engine::demo::demo_engine();
    engine.execute("track.view", &json!({"track": "Kick", "view": "plugin:a:input_gain"})).unwrap();
    engine.execute("edit.tool", &json!({"tool": "pencil"})).unwrap();
    let mut h = harness_with(engine);
    let s = h.state().engine.session_arc();
    let kick = s.track_by_name("Kick").unwrap();
    let i = h.state().edit_layout.rows.iter().position(|(id, _)| *id == kick.id.0).unwrap();
    let lane = lane_rect(kick, row(&h, i), timeline(&h));
    // A quarter up the lane: -12 dB in the Input range of -24..24 dB.
    let at = pos2(lane.min.x + 100.0, lane.max.y - 4.0 - (lane.height() - 8.0) * 0.25);
    click(&mut h, at);
    let s = h.state().engine.session_arc();
    let param = AutoParam::Plugin { slot: 0, param: "input_gain".into() };
    let points = s.track_by_name("Kick").and_then(|t| t.lane(&param)).map(|l| l.points.clone()).unwrap_or_default();
    assert_eq!(points.len(), 1, "status: {}", h.state().ui.status);
    assert!((points[0].value + 12.0).abs() < 0.01, "{}", points[0].value);
}

/// A volume lane over a clip, with two breakpoints low enough that the Smart tool would grab
/// the clip there: the screen position of each, and the clips as they were.
fn breakpoints_over_a_clip(tool: &str) -> (Harness<'static, SoundApp>, TrackId, [Pos2; 2], Vec<Clip>) {
    let mut engine = soundcraft_engine::demo::demo_engine();
    engine.execute("edit.tool", &json!({"tool": tool})).unwrap();
    engine.execute("edit.mode", &json!({"mode": "shuffle"})).unwrap();
    let mut h = harness_with(engine);
    let tl = timeline(&h);
    let (clip, _) = clip_on_screen(&h, |xs, xe| xs > tl.min.x + 30.0 && xe < tl.max.x - 100.0 && xe - xs > 200.0);
    let track = h.state().engine.session().find_clip(clip.id).unwrap().0;
    let (xs, xe) = (x_of(h.state().engine.session(), tl, clip.start), x_of(h.state().engine.session(), tl, clip.end()));
    let xs_at = [xs + (xe - xs) * 0.3, xs + (xe - xs) * 0.6];
    for x in xs_at {
        let at = sample_at(h.state().engine.session(), tl, x);
        h.state_mut().engine.execute("automation.set_point", &json!({"track": track.0, "param": "volume", "at": at, "value": -40.0})).unwrap();
    }
    h.state_mut().engine.execute("track.view", &json!({"track": track.0, "view": "volume"})).unwrap();
    h.run_steps(2);
    let s = h.state().engine.session_arc();
    let t = s.track(track).unwrap();
    let i = h.state().edit_layout.rows.iter().position(|(id, _)| *id == track.0).unwrap();
    let lane = lane_rect(t, row(&h, i), tl);
    let y = lane.max.y - 4.0 - (lane.height() - 8.0) * (20.0 / 72.0);
    assert!(y > lane.center().y, "the breakpoints sit where the Smart tool grabs");
    let at = t.lane(&AutoParam::Volume).unwrap().points.iter().map(|p| pos2(x_of(&s, tl, p.at), y)).collect::<Vec<_>>();
    (h, track, [at[0], at[1]], t.clips().to_vec())
}

fn volume_points(h: &Harness<SoundApp>, track: TrackId) -> Vec<(Samples, f32)> {
    let s = h.state().engine.session();
    s.track(track).and_then(|t| t.lane(&AutoParam::Volume)).map(|l| l.points.iter().map(|p| (p.at, p.value)).collect()).unwrap_or_default()
}

#[test]
fn automation_view_fade_handles_resize_and_reshape_without_editing_the_curve() {
    let (mut h, track, _, clips) = breakpoints_over_a_clip("smart");
    let tl = timeline(&h);
    let s = h.state().engine.session_arc();
    let i = row_ids(&h).iter().position(|id| *id == track).unwrap();
    let lane = lane_rect(s.track(track).unwrap(), row(&h, i), tl);
    let clip = clips
        .iter()
        .find(|c| {
            let (xs, xe) = (x_of(&s, tl, c.start), x_of(&s, tl, c.end()));
            xs > tl.min.x + 30.0 && xe < tl.max.x - 100.0 && xe - xs > 200.0
        })
        .unwrap();
    let original_length = clip.length / 3;
    let e = &mut h.state_mut().engine;
    e.execute("edit.fades_create", &json!({"clip": clip.id.0, "side": "in", "length": original_length, "shape": "s-curve"})).unwrap();
    h.run_steps(2);
    let points = volume_points(&h, track);
    let applied_fade = |h: &Harness<SoundApp>| h.state().engine.session().find_clip(clip.id).unwrap().1.fade_in;
    let clip_rect = Rect::from_min_max(pos2(x_of(&s, tl, clip.start), lane.min.y), pos2(x_of(&s, tl, clip.end()), lane.max.y));
    let old_curve = fade_curves(&h, clip_rect);
    let head = *old_curve[0].0.points.last().unwrap();
    start_drag(&mut h, head);
    assert!(matches!(h.state().gesture, Some(Gesture::Fade { clip: id, fade_in: true, .. }) if id == clip.id));
    let to = head + vec2(35.0, 0.0);
    h.hover_at(to);
    h.run_steps(2);
    assert_ne!(fade_curves(&h, clip_rect), old_curve, "the fade should preview while dragging");
    assert_eq!(applied_fade(&h).len, original_length);
    h.drop_at(to);
    h.run_steps(2);
    let resized = applied_fade(&h);
    assert!(resized.len > original_length);
    assert_eq!(volume_points(&h, track), points);

    let midpoint = painted_fade_control(&h, clip_rect);
    drag(&mut h, midpoint, midpoint - vec2(0.0, 12.0));
    let reshaped = applied_fade(&h);
    assert_eq!(reshaped.len, resized.len);
    assert!(reshaped.curvature > resized.curvature);
    assert_eq!(volume_points(&h, track), points);
    assert!(h.state_mut().engine.undo());
    assert_eq!(applied_fade(&h), resized);
    assert_eq!(volume_points(&h, track), points);
}

#[test]
fn dragging_a_breakpoint_moves_it_not_the_clip_under_it() {
    for tool in ["smart", "grabber"] {
        let (mut h, track, [a, b], clips) = breakpoints_over_a_clip(tool);
        let before = volume_points(&h, track);
        let to = b + vec2(-40.0, -15.0);
        drag(&mut h, b, to);
        let s = h.state().engine.session_arc();
        assert_eq!(s.track(track).unwrap().clips(), clips.as_slice(), "{tool}: the clip stays");
        let points = volume_points(&h, track);
        assert_eq!(points.len(), 2, "{tool}: {points:?}");
        assert_eq!(points[0], before[0], "{tool}: the other breakpoint stays");
        let want = sample_at(&s, timeline(&h), to.x);
        assert!((points[1].0 - want).abs() as f64 <= s.edit.zoom.samples_per_px, "{tool}: {} vs {want}", points[1].0);
        assert!(points[1].1 > -40.0 + 1.0, "{tool}: dragged up, {}", points[1].1);
        assert!(x_of(&s, timeline(&h), points[1].0) > a.x, "{tool}");
        h.state_mut().engine.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(volume_points(&h, track), before, "{tool}: one undo step");
    }
}

#[test]
fn alt_click_on_a_breakpoint_deletes_it() {
    for tool in ["smart", "grabber", "pencil"] {
        let (mut h, track, [_, b], clips) = breakpoints_over_a_clip(tool);
        let before = volume_points(&h, track);
        click_with(&mut h, b, egui::Modifiers::ALT);
        assert_eq!(volume_points(&h, track), before[..1], "{tool}");
        assert_eq!(h.state().engine.session().track(track).unwrap().clips(), clips.as_slice(), "{tool}");
    }
}

/// Modifier clicks insert an undoable point with the existing tools; plain clicks leave the curve alone.
#[test]
fn command_click_adds_an_automation_point_without_changing_clips_and_undoes() {
    for tool in ["smart", "grabber", "selector"] {
        let (mut h, track, [a, b], clips) = breakpoints_over_a_clip(tool);
        let before = volume_points(&h, track);
        let s = h.state().engine.session_arc();
        let i = h.state().edit_layout.rows.iter().position(|(id, _)| *id == track.0).unwrap();
        let lane = lane_rect(s.track(track).unwrap(), row(&h, i), timeline(&h));
        let at = pos2((a.x + b.x) * 0.5, lane.center().y);
        let sample = sample_at(h.state().engine.session(), timeline(&h), at.x);

        click(&mut h, at);
        assert_eq!(volume_points(&h, track), before, "{tool}: a plain click adds no point");
        h.run_steps(30);
        fade_shot(&mut h, &format!("automation-command-{tool}-before"));
        click_with(&mut h, at, egui::Modifiers::COMMAND);
        let points = volume_points(&h, track);
        assert_eq!(points.len(), before.len() + 1, "{tool}: {points:?}");
        let point = points.iter().find(|(at, _)| *at == sample).expect("a point at the clicked sample");
        assert!((point.1 + 24.0).abs() < 0.01, "{tool}: the lane midpoint is -24 dB, above the -40 dB curve: {}", point.1);
        assert_eq!(h.state().engine.session().track(track).unwrap().clips(), clips.as_slice(), "{tool}: clips stay");
        h.run_steps(2);
        fade_shot(&mut h, &format!("automation-command-{tool}-after"));

        h.state_mut().engine.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(volume_points(&h, track), before, "{tool}: one undo removes only the new point");
        assert_eq!(h.state().engine.session().track(track).unwrap().clips(), clips.as_slice(), "{tool}: undo leaves clips alone");
    }
}

/// A modifier click adds a point while retaining an existing clip and range selection, including after undo.
#[test]
fn command_click_preserves_an_existing_edit_selection() {
    for tool in ["smart", "selector"] {
        let (mut h, track, [a, b], clips) = breakpoints_over_a_clip(tool);
        let s = h.state().engine.session_arc();
        let i = h.state().edit_layout.rows.iter().position(|(id, _)| *id == track.0).unwrap();
        let lane = lane_rect(s.track(track).unwrap(), row(&h, i), timeline(&h));
        let at = pos2((a.x + b.x) * 0.5, lane.min.y + lane.height() * 0.35);
        h.state_mut().engine.execute("edit.select", &json!({"clips": [clips[0].id.0]})).unwrap();
        h.run_steps(2);
        let before = h.state().engine.session().edit.clone();
        let points_before = volume_points(&h, track);
        assert!(!before.selection.is_empty());
        assert!(!before.selected_clips.is_empty());
        fade_shot(&mut h, &format!("automation-command-selection-{tool}-before"));

        click_with(&mut h, at, egui::Modifiers::COMMAND);
        assert_eq!(volume_points(&h, track).len(), points_before.len() + 1, "{tool}");
        let after = &h.state().engine.session().edit;
        assert_eq!(after.selection, before.selection, "{tool}: the range stays");
        assert_eq!(after.selected_clips, before.selected_clips, "{tool}: selected clips stay");
        assert_eq!(after.selected_tracks, before.selected_tracks, "{tool}: selected tracks stay");
        h.run_steps(2);
        fade_shot(&mut h, &format!("automation-command-selection-{tool}-after"));
        h.state_mut().engine.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(volume_points(&h, track), points_before, "{tool}: one undo removes the point");
        assert_eq!(h.state().engine.session().edit.selection, before.selection, "{tool}: undo retains the range");
        assert_eq!(h.state().engine.session().edit.selected_clips, before.selected_clips, "{tool}: undo retains selected clips");

        h.event(egui::Event::ModifiersChanged(egui::Modifiers::COMMAND));
        drag(&mut h, at, at + vec2(50.0, 0.0));
        h.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
        let after_drag = &h.state().engine.session().edit;
        assert!(!after_drag.selection.is_empty(), "{tool}: a Command-drag still selects a range");
        assert_ne!(after_drag.selection, before.selection, "{tool}: drag selection changes once the gesture starts");
        assert_eq!(volume_points(&h, track), points_before, "{tool}: dragging adds no point");
        assert_eq!(h.state().engine.session().track(track).unwrap().clips(), clips.as_slice(), "{tool}: clips stay");
    }
}

/// Tracks that always paint volume automation also accept modifier clicks when their stored view is not automation.
#[test]
fn command_click_adds_to_fallback_volume_views() {
    for kind in [TrackKind::Master, TrackKind::Aux, TrackKind::Vca] {
        let mut engine = soundcraft_engine::Engine::default();
        let track = engine.session_mut().add_track(kind, soundcraft_model::ChannelFormat::Stereo, None);
        engine.execute("track.view", &json!({"track": track.0, "view": "waveform"})).unwrap();
        engine.execute("edit.tool", &json!({"tool": "smart"})).unwrap();
        let mut h = harness_with(engine);
        let s = h.state().engine.session_arc();
        let lane = lane_rect(s.track(track).unwrap(), row(&h, 0), timeline(&h));
        let at = pos2(lane.min.x + 100.0, lane.center().y);
        let sample = sample_at(&s, timeline(&h), at.x);
        fade_shot(&mut h, &format!("automation-command-fallback-{kind:?}-before"));
        click_with(&mut h, at, egui::Modifiers::COMMAND);
        let points = volume_points(&h, track);
        assert_eq!(points.len(), 1, "{kind:?}: status {}", h.state().ui.status);
        assert_eq!(points[0].0, sample, "{kind:?}");
        assert!((points[0].1 + 24.0).abs() < 0.01, "{kind:?}: {}", points[0].1);
        h.run_steps(2);
        fade_shot(&mut h, &format!("automation-command-fallback-{kind:?}-after"));
        h.state_mut().engine.execute("edit.undo", &json!({})).unwrap();
        assert!(volume_points(&h, track).is_empty(), "{kind:?}: one undo removes the point");
    }
}

/// Command-click keeps an existing visible breakpoint as the hit target with every active tool.
#[test]
fn command_click_near_an_existing_breakpoint_does_not_insert_another_point() {
    for tool in ["smart", "grabber", "pencil", "selector", "trim", "scrubber", "zoom"] {
        let (mut h, track, [_, point], clips) = breakpoints_over_a_clip(tool);
        h.state_mut().engine.execute("edit.select", &json!({"clips": [clips[0].id.0]})).unwrap();
        h.run_steps(2);
        let before = volume_points(&h, track);
        let edit = h.state().engine.session().edit.clone();
        assert!(!edit.selection.is_empty());
        assert!(!edit.selected_clips.is_empty());
        // Inside the six-point hit target, but a different sample from the stored point.
        let near = point + vec2(3.0, 0.0);
        let sample = sample_at(h.state().engine.session(), timeline(&h), near.x);
        assert_ne!(sample, before[1].0);
        click_with(&mut h, near, egui::Modifiers::COMMAND);
        assert_eq!(volume_points(&h, track), before, "{tool}: the existing point wins over insertion");
        let after = &h.state().engine.session().edit;
        assert_eq!(after.tool, edit.tool, "{tool}: active tool stays");
        assert_eq!(after.selection, edit.selection, "{tool}: range selection stays");
        assert_eq!(after.selected_clips, edit.selected_clips, "{tool}: clip selection stays");
        assert_eq!(after.selected_tracks, edit.selected_tracks, "{tool}: track selection stays");
        assert_eq!(h.state().engine.session().track(track).unwrap().clips(), clips.as_slice(), "{tool}: clips stay");

        click_with(&mut h, near, egui::Modifiers::COMMAND | egui::Modifiers::ALT);
        assert_eq!(volume_points(&h, track), before[..1], "{tool}: Alt still deletes the existing point");
        h.state_mut().engine.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(volume_points(&h, track), before, "{tool}: deletion remains undoable");
    }
}

/// Command advertises insertion over empty automation space, while a breakpoint keeps its grab cursor.
#[test]
fn command_hover_shows_insertion_only_away_from_existing_breakpoints() {
    let (mut h, track, [a, b], _) = breakpoints_over_a_clip("selector");
    let s = h.state().engine.session_arc();
    let i = h.state().edit_layout.rows.iter().position(|(id, _)| *id == track.0).unwrap();
    let lane = lane_rect(s.track(track).unwrap(), row(&h, i), timeline(&h));
    let at = pos2((a.x + b.x) * 0.5, lane.center().y);
    let points = volume_points(&h, track);

    h.hover_at(at);
    h.step();
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::Text, "plain Selector hover stays unchanged");
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::COMMAND));
    h.hover_at(at);
    h.step();
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::Crosshair, "Command shows the insertion gesture");
    h.run_steps(40);
    fade_shot(&mut h, "automation-command-hover-insertion");
    h.hover_at(b + vec2(3.0, 0.0));
    h.step();
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::Grab, "the existing point stays the target");
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
    h.hover_at(at);
    h.step();
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::Text, "releasing Command restores the active tool cursor");
    assert_eq!(volume_points(&h, track), points, "hover adds no points");
}

/// The Command click shortcut does not turn a Selector drag beginning beside a point into a point move.
#[test]
fn command_drag_near_an_existing_breakpoint_retains_the_selector_gesture() {
    let (mut h, track, [_, point], clips) = breakpoints_over_a_clip("selector");
    let points = volume_points(&h, track);
    let before = h.state().engine.session().edit.clone();
    let near = point + vec2(3.0, 0.0);
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::COMMAND));
    drag(&mut h, near, near + vec2(50.0, 0.0));
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
    let after = &h.state().engine.session().edit;
    assert!(!after.selection.is_empty(), "a Command-drag still selects a range");
    assert_ne!(after.selection, before.selection, "the Selector gesture changes the range");
    assert_eq!(after.tool, before.tool, "the active tool stays selected");
    assert_eq!(volume_points(&h, track), points, "dragging the selection does not move or insert a point");
    assert_eq!(h.state().engine.session().track(track).unwrap().clips(), clips.as_slice(), "the clips stay");
}

const ALONE: ClipCut = ClipCut { left: false, right: false };

#[test]
fn butted_pair_shares_one_seam() {
    // 0..100 then 100..200: the first drops its right edge, the second draws the seam on its left.
    assert_eq!(clip_cut(0, 100, [(100, 200)]), ClipCut { left: false, right: true });
    assert_eq!(clip_cut(100, 200, [(0, 100)]), ClipCut { left: true, right: false });
}

#[test]
fn middle_clip_of_a_run_is_butted_on_both_sides() {
    let cut = clip_cut(100, 200, [(0, 100), (200, 300)]);
    assert_eq!(cut, ClipCut { left: true, right: true });
    let c = cut.corners();
    assert_eq!((c.nw, c.sw, c.ne, c.se), (0, 0, 0, 0));
}

#[test]
fn gap_overlap_and_lone_clips_keep_their_own_outline() {
    // First and last clips: nothing on the open side.
    assert_eq!(clip_cut(0, 100, []), ALONE);
    // A gap of one sample is not a cut.
    assert_eq!(clip_cut(101, 200, [(0, 100), (201, 300)]), ALONE);
    // Overlaps (crossfades, layers) keep both outlines.
    assert_eq!(clip_cut(90, 200, [(0, 100), (150, 300)]), ALONE);
    assert_eq!(clip_cut(0, 100, [(60, 160)]), ALONE);
    // A third clip lying across the cut hides it: no shared seam.
    assert_eq!(clip_cut(100, 200, [(0, 100), (50, 150)]), ALONE);
    // Empty clips share nothing, and are not neighbours either.
    assert_eq!(clip_cut(100, 100, [(0, 100), (100, 200)]), ALONE);
    assert_eq!(clip_cut(100, 200, [(100, 100)]), ALONE);
}

#[test]
fn sorted_playlists_find_the_same_cuts_without_a_scan() {
    let layouts: [&[(Samples, Samples)]; 8] = [
        &[(0, 100), (100, 100)],
        &[(0, 100), (100, 100), (200, 100)],
        &[(0, 100), (101, 99), (201, 99)],
        &[(0, 100), (90, 110), (150, 150)],
        &[(0, 100), (50, 100), (100, 100)],
        &[(0, 100), (100, 0), (100, 100)],
        &[(0, 1000), (100, 100), (200, 100)],
        &[(0, 100), (100, 50), (100, 100), (200, 100)],
    ];
    for spans in layouts {
        let clips: Vec<Clip> = spans.iter().zip(1..).map(|(&(start, len), id)| test_clip(id, start, len)).collect();
        let cut_of = clip_cuts(&clips);
        for c in &clips {
            assert_eq!(cut_of(c), clip_cut_in(&clips, c), "{spans:?}, clip at {}", c.start);
        }
    }
    // Not vacuous: the middle clip of a run is butted on both sides.
    let run: Vec<Clip> = (0..3).map(|i| test_clip(i + 1, i as Samples * 100, 100)).collect();
    assert_eq!(clip_cuts(&run)(&run[1]), ClipCut { left: true, right: true });
}

#[test]
fn only_butted_sides_lose_their_round_corners() {
    let round = ALONE.corners();
    assert_eq!((round.nw, round.sw, round.ne, round.se), (2, 2, 2, 2));
    let first = ClipCut { left: false, right: true }.corners();
    assert_eq!((first.nw, first.sw, first.ne, first.se), (2, 2, 0, 0));
    let second = ClipCut { left: true, right: false }.corners();
    assert_eq!((second.nw, second.sw, second.ne, second.se), (0, 0, 2, 2));
}

#[test]
fn name_pill_is_as_wide_as_its_text_and_cut_cleanly_on_short_clips() {
    // Room to spare: the text plus its padding on both sides.
    assert_eq!(name_pill_width(200.0, 50.0), Some(50.0 + 2.0 * PILL_PAD));
    // A short clip caps the pill at the room it leaves; the text is then cut at the pill's edge.
    assert_eq!(name_pill_width(30.0, 80.0), Some(30.0));
    assert_eq!(name_pill_width(PILL_MIN_WIDTH, 80.0), Some(PILL_MIN_WIDTH));
    // Too narrow to show anything useful, or nonsense numbers: no pill.
    assert_eq!(name_pill_width(PILL_MIN_WIDTH - 0.1, 80.0), None);
    assert_eq!(name_pill_width(-5.0, 80.0), None);
    assert_eq!(name_pill_width(f32::NAN, 80.0), None);
    // A bogus text width never makes a negative or NaN pill.
    assert_eq!(name_pill_width(100.0, f32::NAN), Some(2.0 * PILL_PAD));
    assert_eq!(name_pill_width(100.0, -40.0), Some(2.0 * PILL_PAD));
}

#[test]
fn marks_list_the_rating_and_the_lock() {
    let mut clip = test_clip(1, 0, 100);
    assert_eq!(clip_marks(&clip, true), "");
    clip.rating = 3;
    assert_eq!(clip_marks(&clip, true), "★★★");
    assert_eq!(clip_marks(&clip, false), "");
    clip.edit_locked = true;
    assert_eq!(clip_marks(&clip, true), "★★★ 🔒");
    assert_eq!(clip_marks(&clip, false), "🔒");
    clip.rating = 200;
    assert_eq!(clip_marks(&clip, true), "★★★★★ 🔒");
}

#[test]
fn the_clip_name_is_a_pill_over_the_waveform_not_a_bar() {
    for show_name in [true, false] {
        let mut h = smart_demo();
        h.state_mut().engine.execute("view.clip_name", &json!({"value": show_name})).unwrap();
        h.step();
        let tl = timeline(&h);
        let (clip, lane) = clip_on_screen(&h, |xs, xe| xs > tl.min.x + 30.0 && xe < tl.max.x - 100.0 && xe - xs > 100.0);
        let s = h.state().engine.session();
        let (xs, xe) = (x_of(s, tl, clip.start), x_of(s, tl, clip.end()));
        let clip_rect = Rect::from_min_max(pos2(xs, lane.min.y), pos2(xe, lane.max.y));
        let shapes = &h.output().shapes;
        let pills: Vec<Rect> = shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Rect(r) if r.fill == PILL_BG && clip_rect.contains_rect(r.rect) => Some(r.rect),
                _ => None,
            })
            .collect();
        if !show_name {
            assert!(pills.is_empty(), "names are off");
            continue;
        }
        assert_eq!(pills.len(), 1, "one pill per clip");
        let pill = pills[0];
        // At the top-left, 1 pt inside the outline, as wide as its text plus padding: far from a full-width bar.
        assert_eq!(pill.min, pos2(xs + PILL_INSET, lane.min.y + 1.0 + PILL_INSET));
        assert_eq!(pill.height(), PILL_HEIGHT);
        let text_w = shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                Shape::Text(t) if t.galley.text() == clip.name && pill.contains(t.pos) => Some(t.galley.size().x),
                _ => None,
            })
            .expect("the name is drawn on the pill");
        assert_eq!(pill.width(), text_w + 2.0 * PILL_PAD);
        assert!(pill.width() < clip_rect.width() * 0.5);
    }
}

#[test]
fn display_on_all_channels_repeats_only_names_with_room_in_the_waveform() {
    let mut engine = soundcraft_engine::Engine::default();
    let s = engine.session_mut();
    let format = soundcraft_model::ChannelFormat::for_channels(3);
    let id = s.add_track(TrackKind::Audio, format, Some("Three channels"));
    let rate = s.sample_rate.hz();
    let frames = rate as usize * 2;
    let buffer = craft_audio::AudioBuffer { sample_rate: rate, channels: vec![vec![0.15; frames]; 3] };
    let source = soundcraft_engine::io::add_source(s, "Wave.wav", buffer, None, soundcraft_model::FileFormat::Wav);
    let clip = Clip::audio(s.new_clip_id(), "Repeated waveform name", source, 0, 0, frames as i64);
    s.track_mut(id).unwrap().playlist_mut().unwrap().clips.push(clip.clone());
    let mut h = harness_with(engine);

    for (all_channels, show_name, view, height, count) in [
        (false, true, "waveform", 160.0, 1),
        (true, true, "waveform", 160.0, 3),
        (true, true, "waveform", 45.0, 1),
        (true, true, "blocks", 160.0, 1),
        (true, false, "waveform", 160.0, 0),
    ] {
        let engine = &mut h.state_mut().engine;
        engine.execute("view.clip_all_channels", &json!({"value": all_channels})).unwrap();
        engine.execute("view.clip_name", &json!({"value": show_name})).unwrap();
        let track = engine.session_mut().track_mut(id).unwrap();
        track.height = TrackHeight::from_points(height);
        track.view = view.into();
        h.run_steps(2);
        let s = h.state().engine.session();
        let track = s.track(id).unwrap();
        let tl = timeline(&h);
        let lane = lane_rect(track, row(&h, 0), tl);
        let waveform =
            Rect::from_min_max(pos2(x_of(s, tl, clip.start).max(lane.min.x), lane.min.y), pos2(x_of(s, tl, clip.end()).min(lane.max.x), lane.max.y));
        let labels: Vec<_> = h
            .output()
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Text(text) if text.galley.text() == clip.name && waveform.contains(text.pos) => Some(text.pos.y),
                _ => None,
            })
            .collect();
        assert_eq!(labels.len(), count, "all channels {all_channels}, show name {show_name}, view {view}, height {height}");
        if count == 3 {
            assert!(labels.windows(2).all(|pair| ((pair[1] - pair[0]) - (height - 2.0) / 3.0).abs() < 1.0));
        }
        assert_eq!(h.state().engine.session().track(id).unwrap().clips(), std::slice::from_ref(&clip));
    }
}

#[test]
fn processing_state_marks_only_the_clip_with_a_warp() {
    let mut engine = soundcraft_engine::Engine::default();
    let s = engine.session_mut();
    s.edit.zoom.samples_per_px = 400.0;
    let id = s.add_track(TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some("Elastic fixture"));
    let rate = s.sample_rate.hz();
    let frames = rate as usize;
    let buffer = craft_audio::AudioBuffer { sample_rate: rate, channels: vec![vec![0.15; frames]] };
    let source = soundcraft_engine::io::add_source(s, "Wave.wav", buffer, None, soundcraft_model::FileFormat::Wav);
    let clean = Clip::audio(s.new_clip_id(), "Plain clip", source, 0, 0, frames as i64);
    let warped = Clip::audio(s.new_clip_id(), "Stretched clip", source, 0, frames as i64 * 2, frames as i64);
    let warped_id = warped.id;
    let track = s.track_mut(id).unwrap();
    track.height = TrackHeight::from_points(80.0);
    track.playlist_mut().unwrap().clips.extend([clean.clone(), warped]);
    engine.execute("track.elastic", &json!({"track": id, "algorithm": "polyphonic"})).unwrap();
    engine.execute("view.clip_processing_state", &json!({"value": true})).unwrap();
    let mut h = harness_with(engine);
    let markers = |h: &Harness<'_, SoundApp>| {
        h.output()
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Text(text) if text.galley.text() == "Warped" => Some(text.pos.x),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert!(markers(&h).is_empty());
    let result = h.state_mut().engine.execute("clip.elastic_properties", &json!({"clips": [warped_id], "ratio": 1.5})).unwrap();
    assert_eq!(result["rendered"], 1);
    h.run_steps(2);
    let marks = markers(&h);
    assert_eq!(marks.len(), 1);
    let s = h.state().engine.session();
    let warped = s.find_clip(warped_id).unwrap().1;
    let tl = timeline(&h);
    assert!(marks[0] > x_of(s, tl, warped.start));
    assert!(marks[0] < x_of(s, tl, warped.end()));
    assert_eq!(s.find_clip(clean.id).unwrap().1, &clean);

    h.state_mut().engine.execute("view.clip_processing_state", &json!({"value": false})).unwrap();
    h.run_steps(2);
    assert!(markers(&h).is_empty());
    h.state_mut().engine.execute("view.clip_processing_state", &json!({"value": true})).unwrap();
    h.state_mut().engine.execute("clip.remove_warp", &json!({"clips": [warped_id]})).unwrap();
    h.run_steps(2);
    assert!(markers(&h).is_empty());
    assert_eq!(h.state().engine.session().find_clip(clean.id).unwrap().1, &clean);
}

#[test]
fn elastic_render_overs_warn_only_on_the_affected_clip_and_clear_after_rerender() {
    let mut engine = soundcraft_engine::Engine::default();
    let s = engine.session_mut();
    s.edit.zoom.samples_per_px = 160.0;
    let track = s.add_track(TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some("Elastic fixture"));
    let rate = s.sample_rate.hz();
    let frames = rate as usize / 2;
    let mut loud = vec![0.25; frames];
    loud[frames / 2..].fill(-1.4);
    let quiet = vec![0.25; frames];
    let clips = [("Loud section", loud, 0), ("Quiet section", quiet, frames as i64 * 2)].map(|(name, samples, start)| {
        let buffer = craft_audio::AudioBuffer { sample_rate: rate, channels: vec![samples] };
        let source = soundcraft_engine::io::add_source(s, name, buffer, None, soundcraft_model::FileFormat::Wav);
        Clip::audio(s.new_clip_id(), name, source, 0, start, frames as i64)
    });
    let [loud, quiet] = clips.each_ref().map(|clip| clip.id);
    s.track_mut(track).unwrap().playlist_mut().unwrap().clips.extend(clips);
    engine.execute("track.elastic", &json!({"track": track, "algorithm": "polyphonic"})).unwrap();
    engine.execute("view.clip_processing_state", &json!({"value": true})).unwrap();
    engine.execute("clip.elastic_properties", &json!({"clips": [loud, quiet], "ratio": 1.5})).unwrap();
    let mut h = harness_with(engine);
    let positions = |h: &Harness<'_, SoundApp>, label: &str| {
        h.output()
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Text(text) if text.galley.text() == label => Some(text.pos.x),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let over_label = "Warped · Over 0 dBFS";
    let warnings = positions(&h, over_label);
    let s = h.state().engine.session();
    let loud_clip = s.find_clip(loud).unwrap().1;
    let quiet_clip = s.find_clip(quiet).unwrap().1.clone();
    assert!(soundcraft_engine::edit::clip_has_elastic_render_over(s, loud_clip));
    assert!(!soundcraft_engine::edit::clip_has_elastic_render_over(s, &quiet_clip));
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0] < x_of(s, timeline(&h), loud_clip.end()));
    assert_eq!(positions(&h, "Warped").len(), 1);

    let engine = &mut h.state_mut().engine;
    engine.execute("clip.remove_warp", &json!({"clips": [loud]})).unwrap();
    engine.execute("edit.trim_clip", &json!({"clip": loud, "end": frames / 2})).unwrap();
    engine.execute("clip.elastic_properties", &json!({"clips": [loud], "ratio": 1.5})).unwrap();
    h.run_steps(2);
    assert!(positions(&h, over_label).is_empty());
    assert_eq!(positions(&h, "Warped").len(), 2);
    assert_eq!(h.state().engine.session().find_clip(quiet).unwrap().1, &quiet_clip);
}

#[test]
fn clip_effects_status_distinguishes_eq_dynamics_and_bypassed_sections() {
    let mut engine = soundcraft_engine::Engine::default();
    let s = engine.session_mut();
    s.edit.zoom.samples_per_px = 300.0;
    let track = s.add_track(TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some("Effects fixture"));
    let ids = [s.new_clip_id(), s.new_clip_id(), s.new_clip_id()];
    let playlist = s.track_mut(track).unwrap().playlist_mut().unwrap();
    playlist.clips = ids.iter().zip([0, 70_000, 140_000]).map(|(id, start)| test_clip(id.0, start, 60_000)).collect();
    for (id, params) in [
        (ids[0], json!({"eq.low_shelf_gain": 6.0})),
        (ids[1], json!({"comp.threshold": -24.0})),
        (ids[2], json!({"eq.low_shelf_gain": 9.0, "comp.threshold": -16.0})),
    ] {
        engine.execute("clip.effects_set", &json!({"clips": [id], "params": params})).unwrap();
    }
    engine.execute("clip.effects_bypass", &json!({"clips": [ids[2]], "value": true})).unwrap();
    engine.execute("view.clip_effects_status", &json!({"value": true})).unwrap();
    let mut h = harness_with(engine);
    let positions = |h: &Harness<'_, SoundApp>, label: &str| {
        h.output()
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Text(text) if text.galley.text() == label => Some(text.pos.x),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    for (id, label) in ids.into_iter().zip(["EQ", "Dynamics", "EQ Bypassed · Dynamics Bypassed"]) {
        let pos = positions(&h, label);
        assert_eq!(pos.len(), 1, "{label}");
        let tl = timeline(&h);
        let s = h.state().engine.session();
        let clip = s.find_clip(id).unwrap().1;
        assert!(x_of(s, tl, clip.start) <= pos[0] && pos[0] < x_of(s, tl, clip.end()));
    }

    h.state_mut().engine.execute("clip.effects_bypass", &json!({"clips": [ids[2]], "value": false})).unwrap();
    h.run_steps(2);
    assert!(positions(&h, "EQ Bypassed · Dynamics Bypassed").is_empty());
    assert_eq!(positions(&h, "EQ · Dynamics").len(), 1);

    h.state_mut().engine.execute("view.clip_effects_status", &json!({"value": false})).unwrap();
    h.run_steps(2);
    for label in ["EQ", "Dynamics", "EQ · Dynamics"] {
        assert!(positions(&h, label).is_empty(), "{label}");
    }
}

#[test]
fn the_rating_stars_follow_the_rating_switch_whatever_the_name_switch_says() {
    for (show_name, show_rating) in [(false, true), (true, true), (true, false), (false, false)] {
        let mut h = smart_demo();
        for (cmd, on) in [("view.clip_name", show_name), ("view.clip_rating", show_rating)] {
            h.state_mut().engine.execute(cmd, &json!({"value": on})).unwrap();
        }
        h.state_mut().engine.session_mut().tracks.iter_mut().flat_map(|t| &mut t.playlists).flat_map(|p| &mut p.clips).for_each(|c| c.rating = 3);
        h.step();
        let stars = h.output().shapes.iter().filter(|c| matches!(&c.shape, Shape::Text(t) if t.galley.text() == "★★★")).count();
        assert_eq!(stars > 0, show_rating, "names {show_name}, rating {show_rating}: {stars} rated clips drew their stars");
    }
}

#[test]
fn recorded_loop_colors_are_drawn_in_their_own_playlist_lanes() {
    use soundcraft_engine::io::{Recording, Take, place_recording};

    let mut engine = soundcraft_engine::Engine::default();
    engine.execute("options.color_loop_takes", &json!({"value": true})).unwrap();
    let session = engine.session_mut();
    session.edit.zoom.samples_per_px = 100.0;
    let track = session.add_track(TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some("Vox"));
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-colored-lanes").unwrap();
    let path = dir.join("Generated loop.wav");
    let mut bytes = craft_audio::wav_float_header(48_000, 1, 36_000).unwrap();
    bytes.extend((0..36_000).flat_map(|sample| (0.125 * (sample as f32 * 0.01).sin()).to_le_bytes()));
    std::fs::write(&path, bytes).unwrap();
    let take = Take { track, path: path.clone(), channels: 1, split_mono: false };
    let plan = Recording { start: 4_000, pass: Some(12_000), punch: None, rate: 48_000, takes: vec![take], regions: Vec::new() };
    assert_eq!(place_recording(&mut engine, &plan, vec![(track, path)]).len(), 3);
    std::fs::remove_dir_all(dir).unwrap();
    engine.session_mut().track_mut(track).unwrap().view = "playlists".into();

    let h = harness_with(engine);
    let t = h.state().engine.session().track(track).unwrap();
    let alternates: Vec<_> = t.playlists.iter().take(2).collect();
    assert_ne!(alternates[0].clips[0].color, alternates[1].clips[0].color);
    for lane in alternates {
        let header = h.get_by_role_and_label(Role::Group, &format!("Playlist lane {}", lane.name)).rect();
        let body = crate::theme::clip_colors(lane.clips[0].color.unwrap(), false).0;
        assert!(h.output().shapes.iter().any(|shape| {
            matches!(&shape.shape, Shape::Rect(rect) if rect.fill == body && (header.min.y..=header.max.y).contains(&rect.rect.center().y))
        }));
    }
}

#[test]
fn track_list_can_hide_and_reveal_one_alternate_playlist_lane() {
    let mut engine = soundcraft_engine::Engine::default();
    let s = engine.session_mut();
    let track_id = s.add_track(TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some("Playlist track"));
    let alternates =
        ["Take one", "Take two"].map(|name| soundcraft_model::Playlist { name: name.into(), clips: vec![test_clip(s.new_clip_id().0, 2000, 1000)] });
    let track = s.track_mut(track_id).unwrap();
    track.view = "playlists".into();
    track.playlists.extend(alternates);
    let original = track.playlists.clone();
    let active = track.active_playlist;
    let mut h = harness_with(engine);

    let lane_is_shown = |h: &Harness<'_, SoundApp>, name: &str| h.query_by_role_and_label(Role::Group, &format!("Playlist lane {name}")).is_some();
    for name in ["Take one", "Take two"] {
        assert!(lane_is_shown(&h, name));
    }
    let full_height = row(&h, 0).height();
    let pos = h
        .query_all_by_role_and_label(Role::Button, "Playlist track")
        .map(|node| node.rect().center())
        .min_by(|left, right| left.x.total_cmp(&right.x))
        .expect("Track List row must exist");
    for shown in [false, true] {
        if h.query_by_role_and_label(Role::CheckBox, "Take one").is_none() {
            h.event(egui::Event::PointerMoved(pos));
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE });
                h.run_steps(1);
            }
            h.run_steps(2);
        }
        h.get_by_role_and_label(Role::CheckBox, "Take one").click();
        h.run_steps(3);
        assert_eq!(lane_is_shown(&h, "Take one"), shown);
        assert!(lane_is_shown(&h, "Take two"));
        assert_eq!(row(&h, 0).height(), if shown { full_height } else { full_height - LANE_H });
        let track = h.state().engine.session().track(track_id).unwrap();
        assert_eq!(track.playlists, original);
        assert_eq!(track.active_playlist, active);
    }
}

#[test]
fn alternate_lanes_can_follow_the_current_edit_range_without_editing_contents() {
    use egui_kittest::kittest::NodeT;

    let mut engine = soundcraft_engine::Engine::default();
    let s = engine.session_mut();
    let id = s.add_track(TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some("Filter takes"));
    let names = ["Take one", "Take two", "Take three"];
    let takes = names
        .into_iter()
        .zip([50, 250, 500])
        .map(|(name, start)| soundcraft_model::Playlist { name: name.into(), clips: vec![test_clip(s.new_clip_id().0, start, 76)] })
        .collect::<Vec<_>>();
    let track = s.track_mut(id).unwrap();
    track.view = "playlists".into();
    track.playlists.extend(takes);
    let original = track.clone();
    engine.execute("edit.select", &json!({"track": id, "start": 125, "end": 250})).unwrap();
    let before = engine.session_arc();
    let revision = engine.revision;
    let mut h = harness_with(engine);
    let lane_is_shown = |h: &Harness<'_, SoundApp>, name: &str| h.query_by_role_and_label(Role::Group, &format!("Playlist lane {name}")).is_some();
    let open_filter = |h: &mut Harness<'_, SoundApp>| {
        h.query_all_by_role_and_label(Role::Button, "Filter takes")
            .min_by(|left, right| left.rect().min.x.total_cmp(&right.rect().min.x))
            .expect("Track List row")
            .click_secondary();
        h.run_steps(3);
    };
    let full_height = row(&h, 0).height();
    let toggle = "Show Only Alternate Lanes with Clips in Selection";
    assert_eq!(names.map(|name| lane_is_shown(&h, name)), [true, true, true]);
    open_filter(&mut h);
    h.get_by_role_and_label(Role::CheckBox, toggle).click();
    h.run_steps(3);
    assert_eq!(names.map(|name| lane_is_shown(&h, name)), [true, false, false]);
    assert_eq!(row(&h, 0).height(), full_height - 2.0 * LANE_H);
    assert_eq!(h.state().engine.revision, revision);
    assert!(std::sync::Arc::ptr_eq(&before, &h.state().engine.session_arc()));

    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    h.state_mut().engine.execute("edit.select", &json!({"track": id, "start": 270, "end": 285})).unwrap();
    h.run_steps(3);
    assert_eq!(names.map(|name| lane_is_shown(&h, name)), [false, true, false]);
    let after_selection = h.state().engine.session_arc();
    open_filter(&mut h);
    h.get_by_role_and_label(Role::CheckBox, toggle).click();
    h.run_steps(3);
    assert_eq!(names.map(|name| lane_is_shown(&h, name)), [true, true, true]);
    assert_eq!(row(&h, 0).height(), full_height);
    assert_eq!(h.state().engine.session().track(id), Some(&original));
    assert!(std::sync::Arc::ptr_eq(&after_selection, &h.state().engine.session_arc()));

    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    h.state_mut().engine.execute("edit.select", &json!({"track": id, "start": 270})).unwrap();
    h.run_steps(3);
    open_filter(&mut h);
    assert!(h.get_by_role_and_label(Role::CheckBox, toggle).accesskit_node().is_disabled());
}

#[test]
fn pitch_shift_changes_pcm_and_reopens_with_a_restorable_original_source() {
    use soundcraft_model::{ChannelFormat, FileFormat};

    let mut s = Session::default();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Pitch correction"));
    let rate = s.sample_rate.hz();
    let tone: Vec<_> = (0..24_000).map(|i| (i as f32 * std::f32::consts::TAU * 500.0 / rate as f32).sin() * 0.4).collect();
    let source = soundcraft_engine::io::add_source(
        &mut s,
        "Original tone",
        craft_audio::AudioBuffer { sample_rate: rate, channels: vec![tone.clone()] },
        None,
        FileFormat::Wav,
    );
    let clip = Clip::audio(s.new_clip_id(), "Trimmed tone", source, 1_200, 5_000, 12_000);
    let id = clip.id;
    ops::place_clip(&mut s, track, clip.clone());
    let mut e = soundcraft_engine::Engine::new(s);
    e.execute("edit.select", &json!({"clips": [id.0]})).unwrap();
    let mut h = harness_with(e);
    crate::menus::invoke_menu(h.state_mut(), "clip.pitch_shift", "Clip > Pitch Shift...");
    h.run_steps(3);
    h.get_by_label("Value in semitones").set_value_accesskit(12.0);
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "OK").click();
    h.run_steps(2);

    let rendered = h.state().engine.session();
    let shifted = rendered.find_clip(id).unwrap().1;
    let shifted_source = shifted.source().unwrap();
    assert_ne!(shifted_source, source);
    let mut expected = clip.clone();
    expected.content = soundcraft_model::ClipContent::Audio { source: shifted_source, offset: clip.source_offset() };
    assert_eq!(shifted, &expected);
    assert_eq!(rendered.source(shifted_source).unwrap().frames, 24_000);
    assert_eq!(rendered.pool.get(source).unwrap().buffer.channels[0], tone);
    let pcm = soundcraft_mix::render_clips(rendered, track, clip.range());
    let energy_at = |frequency: f64| {
        let (real, imaginary) = pcm[0][2_000..8_000].iter().enumerate().fold((0.0, 0.0), |(real, imaginary), (i, &sample)| {
            let phase = i as f64 * std::f64::consts::TAU * frequency / f64::from(rate);
            (real + f64::from(sample) * phase.cos(), imaginary + f64::from(sample) * phase.sin())
        });
        real.hypot(imaginary)
    };
    assert!(energy_at(1_000.0) > 4.0 * energy_at(500.0), "the octave shift must be audible");

    let (bytes, _) = soundcraft_engine::io::session_bundle(rendered).unwrap();
    let mut reopened = soundcraft_engine::Engine::default();
    soundcraft_engine::io::open_session_bytes(&mut reopened, "Pitch.scraftz", &bytes).unwrap();
    assert_eq!(reopened.session().find_clip(id).unwrap().1, &expected);
    assert_eq!(soundcraft_engine::cmd::selected_pitch_shift(&reopened), Some(12.0));
    assert_eq!(reopened.execute("clip.remove_pitch_shift", &json!({"clip": id.0})).unwrap()["clips"], 1);
    assert_eq!(reopened.session().find_clip(id).unwrap().1, &clip);
    assert_eq!(reopened.session().pool.get(source).unwrap().buffer.channels[0], tone);
    assert_eq!(soundcraft_engine::cmd::selected_pitch_shift(&reopened), Some(0.0));
}

#[test]
fn shift_arrow_cycles_each_edit_track_from_its_own_playlist() {
    let mut h = harness(3);
    let app = h.state_mut();
    let ids: Vec<_> = app.engine.session().tracks.iter().map(|track| track.id.0).collect();
    for (id, count, active) in [(ids[0], 2, 0), (ids[1], 3, 2), (ids[2], 3, 1)] {
        for _ in 1..count {
            app.run("track.playlist_new", json!({"track": id})).unwrap();
        }
        app.run("track.playlist_select", json!({"track": id, "index": active})).unwrap();
    }
    app.run("edit.select", json!({"tracks": &ids[..2], "start": 12_000})).unwrap();
    let playlists = |h: &Harness<SoundApp>| h.state().engine.session().tracks.iter().map(|track| track.active_playlist).collect::<Vec<_>>();
    h.run_steps(3);
    assert_eq!(playlists(&h), [0, 2, 1]);

    h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::ArrowDown);
    h.run_steps(2);
    assert_eq!(playlists(&h), [1, 0, 1]);
    h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::ArrowUp);
    h.run_steps(2);
    assert_eq!(playlists(&h), [0, 2, 1]);
    let edit = &h.state().engine.session().edit;
    assert_eq!(edit.selection, Range::point(12_000));
    assert_eq!(edit.selected_tracks.iter().map(|track| track.0).collect::<Vec<_>>(), &ids[..2]);

    h.state_mut().run("track.toggle_recent_playlist", json!({})).unwrap();
    assert_eq!(playlists(&h), [1, 0, 1]);
}

#[test]
fn alternate_playlist_lane_audition_keeps_other_tracks_audible_and_stop_restores_the_comp() {
    use soundcraft_model::{ChannelFormat, FileFormat, Playlist};
    use soundcraft_playback::Player;

    let mut engine = soundcraft_engine::Engine::default();
    let s = engine.session_mut();
    let comp = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Comp"));
    let backing = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Backing"));
    let mut clip = |name, left, right| {
        let audio = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![vec![left; 8_000], vec![right; 8_000]] };
        let source = soundcraft_engine::io::add_source(s, name, audio, None, FileFormat::Wav);
        Clip::audio(s.new_clip_id(), name, source, 0, 0, 8_000)
    };
    let original_clip = clip("Main take", 0.25, 0.0);
    let alternate_clip = clip("Alternate take", -0.375, 0.0);
    let backing_clip = clip("Backing audio", 0.0, 0.125);
    s.track_mut(backing).unwrap().playlists[0].clips.push(backing_clip);
    let track = s.track_mut(comp).unwrap();
    track.view = "playlists".into();
    track.playlists[0].clips.push(original_clip);
    track.playlists.push(Playlist { name: "Alternate take".into(), clips: vec![alternate_clip] });
    s.edit.insertion_follows_playback = false;
    s.edit.selection = Range::new(130, 270);
    let (player, mut callback) = Player::callback_fixture(engine.session_arc());
    let mut h = harness_with(engine);
    h.state_mut().player = Some(player);
    let before = h.state().engine.session_arc();
    let undo = h.state().engine.undo_history().len();

    let transport = |h: &mut Harness<SoundApp>, id| {
        h.state_mut().run(id, json!({"from": 0})).unwrap();
        h.state_mut().handle_transport(0.0);
    };
    let mut sample = || {
        let mut output = [0.0_f32; 1024];
        callback(&mut output);
        [output[512], output[513]]
    };
    let close = |got: [f32; 2], expected: [f32; 2]| {
        assert!(got.into_iter().zip(expected).all(|(left, right)| (left - right).abs() < 0.001), "{got:?} vs {expected:?}");
    };
    transport(&mut h, "transport.play");
    close(sample(), [0.25, 0.125]);

    h.get_by_role_and_label(Role::Button, "Audition playlist Alternate take").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Stop auditioning playlist Alternate take");
    close(sample(), [-0.375, 0.125]);

    transport(&mut h, "transport.stop");
    close(sample(), [0.0, 0.0]);
    assert!(h.state().engine.playlist_range_playback().is_none());
    transport(&mut h, "transport.play");
    close(sample(), [0.25, 0.125]);
    let after = h.state().engine.session();
    assert_eq!(after.tracks, before.tracks);
    assert_eq!(after.sources, before.sources);
    assert_eq!(after.edit.selection, before.edit.selection);
    assert_eq!(h.state().engine.undo_history().len(), undo);
}

#[test]
fn the_playlist_selector_auditions_the_selection_without_switching_the_main_playlist() {
    use soundcraft_model::{ChannelFormat, Playlist};

    let mut engine = soundcraft_engine::Engine::default();
    let s = engine.session_mut();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Comp"));
    let original = test_clip(s.new_clip_id().0, 100, 1_000);
    let alternate = test_clip(s.new_clip_id().0, 300, 400);
    let lane = s.track_mut(track).unwrap();
    lane.playlists[0].clips.push(original.clone());
    lane.playlists.push(Playlist { name: "Alternate".into(), clips: vec![alternate] });
    engine.execute("edit.select", &json!({"track": track, "start": 300, "end": 600})).unwrap();
    let mut h = harness_with(engine);
    let before = h.state().engine.session_arc();
    let audition = |h: &mut Harness<SoundApp>| {
        h.get_by_role_and_label(Role::ComboBox, "Playlists for Comp").click();
        h.run_steps(3);
        h.get_by_label("Audition Next Take in Selection").click();
        h.run_steps(3);
    };
    audition(&mut h);
    let preview = h.state().engine.playlist_range_playback().unwrap();
    assert_eq!(h.state().engine.playlist_range_name(), Some("Alternate"));
    let lane = preview.track(track).unwrap();
    assert_eq!(lane.active_playlist, 0);
    assert_eq!(lane.clips().iter().map(|clip| (clip.start, clip.end())).collect::<Vec<_>>(), [(100, 300), (600, 1_100), (300, 600)]);
    audition(&mut h);
    assert!(h.state().engine.playlist_range_playback().is_none());
    assert!(std::sync::Arc::ptr_eq(&before, &h.state().engine.session_arc()));
    assert_eq!(h.state().engine.session().track(track).unwrap().clips(), [original]);
}

#[test]
fn the_playlist_selector_assigns_an_inactive_take_to_a_compatible_track() {
    use soundcraft_model::{ChannelFormat, Playlist};

    let mut engine = soundcraft_engine::Engine::default();
    let s = engine.session_mut();
    let from = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Donor"));
    let to = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Receiver"));
    let mono = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Mono"));
    let clip = test_clip(s.new_clip_id().0, 42_000, 5_000);
    let take = Playlist { name: "Vox Take".into(), clips: vec![clip] };
    s.track_mut(from).unwrap().playlists.push(take.clone());
    s.track_mut(mono).unwrap().playlists.push(Playlist::new("Incompatible Take"));
    let original = engine.session_arc();
    let mut h = harness_with(engine);
    let undo = h.state().engine.undo_history().len();

    h.get_by_role_and_label(Role::ComboBox, "Playlists for Receiver").click();
    h.run_steps(3);
    let submenu = h.get_by_label("Assign Alternate Playlist").rect().center();
    h.hover_at(submenu);
    h.run_steps(20);
    assert!(h.query_by_label("Mono · Incompatible Take").is_none());
    assert!(h.query_by_label("Donor · Donor").is_none(), "the main playlist can't be reassigned");
    h.get_by_label("Donor · Vox Take").click();
    h.run_steps(3);

    let current = h.state().engine.session();
    assert_eq!(current.track(to).unwrap().playlist(), Some(&take));
    assert_eq!(current.track(from).unwrap().playlists.len(), 1);
    assert_eq!(current.track(from).unwrap().playlist(), original.track(from).unwrap().playlist());
    assert_eq!(h.state().engine.undo_history().len(), undo + 1);
    assert!(h.state_mut().engine.undo());
    assert_eq!(h.state().engine.session().tracks, original.tracks);
}

#[test]
fn managing_alternate_playlists_preserves_the_active_take_and_designations_after_reopen() {
    use soundcraft_model::{ChannelFormat, FileFormat, Playlist};

    let mut engine = soundcraft_engine::Engine::default();
    let s = engine.session_mut();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Playlist fixture"));
    let buffer = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![vec![0.25; 8_000]] };
    let source = soundcraft_engine::io::add_source(s, "Generated audio", buffer, None, FileFormat::Wav);
    let names = ["Take A", "Main take", "Take B", "Take C"];
    let takes = names
        .into_iter()
        .enumerate()
        .map(|(index, name)| {
            let clip = Clip::audio(s.new_clip_id(), name, source, (index * 100) as i64, (index * 2000) as i64, 1000);
            Playlist { name: name.into(), clips: vec![clip] }
        })
        .collect::<Vec<_>>();
    let managed_track = s.track_mut(track).unwrap();
    managed_track.playlists = takes.clone();
    managed_track.active_playlist = 1;
    managed_track.view = "playlists".into();
    s.edit.values.insert(format!("playlist.target.{track}"), 3.0);
    s.edit.values.insert(format!("playlist.recent.{track}"), 2.0);
    let document = engine.session_arc();
    let mut h = harness_with(engine);

    let action = |h: &mut Harness<'_, SoundApp>, name: &str, action: &str| {
        h.get_by_role_and_label(Role::ComboBox, "Playlists for Playlist fixture").click();
        h.run_steps(3);
        h.hover_at(h.get_by_label("Manage Alternate Playlists").rect().center());
        h.run_steps(20);
        h.hover_at(h.get_by_label(&format!("{name}, manage alternate playlist")).rect().center());
        h.run_steps(20);
        h.get_by_label(action).click();
        h.run_steps(3);
    };
    action(&mut h, "Take C", "Rename…");
    h.event(egui::Event::Text("Edited take".into()));
    h.run_steps(2);
    h.get_by_label("OK").click();
    h.run_steps(3);
    let renamed = h.state().engine.session().track(track).unwrap();
    assert_eq!((renamed.playlists[3].name.as_str(), renamed.playlists[3].clips.as_slice()), ("Edited take", takes[3].clips.as_slice()));

    action(&mut h, "Edited take", "Move Earlier");
    action(&mut h, "Edited take", "Move Earlier");
    assert_eq!(h.state().engine.session().edit.values[&format!("playlist.recent.{track}")], 3.0);
    action(&mut h, "Take B", "Delete…");
    h.get_by_label("Delete").click();
    h.run_steps(3);
    assert!(!h.state().engine.session().edit.values.contains_key(&format!("playlist.recent.{track}")));
    let check = |session: &Session| {
        let managed = session.track(track).unwrap();
        assert_eq!(managed.name, "Playlist fixture");
        assert_eq!(managed.playlist(), Some(&takes[1]));
        assert_eq!(managed.playlists.iter().map(|take| take.name.as_str()).collect::<Vec<_>>(), ["Edited take", "Take A", "Main take"]);
        assert_eq!(managed.playlists[0].clips, takes[3].clips);
        assert_eq!(managed.playlists[1].clips, takes[0].clips);
        assert_eq!(session.edit.values[&format!("playlist.target.{track}")], 0.0);
    };
    let engine = &mut h.state_mut().engine;
    check(engine.session());
    let (bytes, _) = soundcraft_engine::io::session_bundle(engine.session()).unwrap();
    for _ in 0..4 {
        assert!(engine.undo());
    }
    assert_eq!(engine.session().tracks, document.tracks);
    soundcraft_engine::io::open_session_bytes(engine, "Playlists.scraftz", &bytes).unwrap();
    check(engine.session());
}

#[test]
fn dragging_an_alternate_clip_between_tracks_preserves_the_main_playlists_and_undoes_once() {
    use soundcraft_model::{ChannelFormat, FileFormat, Playlist};

    let mut engine = soundcraft_engine::Engine::default();
    engine.execute("edit.mode", &json!({"mode": "slip"})).unwrap();
    let s = engine.session_mut();
    let tracks = [("Original", ChannelFormat::Stereo), ("Edited", ChannelFormat::Stereo), ("Incompatible", ChannelFormat::Mono)]
        .map(|(name, format)| s.add_track(TrackKind::Audio, format, Some(name)));
    let buffer = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![vec![0.25; 25_000], vec![0.5; 25_000]] };
    let source = soundcraft_engine::io::add_source(s, "Stereo audio", buffer, None, FileFormat::Wav);
    let clip = Clip::audio(s.new_clip_id(), "Trimmed take", source, 3_000, 16_000, 9_000);
    for (index, track) in tracks.into_iter().enumerate() {
        let main = Clip::audio(s.new_clip_id(), "Main", source, 0, 1_000, 3_000);
        let track = s.track_mut(track).unwrap();
        track.view = "playlists".into();
        track.playlists[0].clips.push(main);
        track.playlists.push(Playlist { name: format!("Take {index}"), clips: if index == 0 { vec![clip.clone()] } else { Vec::new() } });
    }
    let before = engine.session_arc();
    let undo = engine.undo_history().len();
    let mut h = harness_with(engine);
    let tl = timeline(&h);
    let point = |i, at| {
        let lane_y = row(&h, i).top() + before.track(tracks[i]).unwrap().height.points() + LANE_H * 0.5;
        pos2(x_of(&before, tl, at), lane_y)
    };
    let from = point(0, 18_000);
    let bad_drop = point(2, 32_000);
    let good_drop = point(1, 32_000);
    let expected_start = sample_at(&before, tl, good_drop.x) - (sample_at(&before, tl, from.x) - clip.start);
    let transfer = |h: &mut Harness<SoundApp>, to| {
        h.hover_at(from);
        h.step();
        h.drag_at(from);
        h.step();
        h.hover_at(to);
        h.step();
        h.drop_at(to);
        h.step();
    };
    transfer(&mut h, bad_drop);
    assert!(h.state().ui.status.contains("compatible"));
    assert!(std::sync::Arc::ptr_eq(&before, &h.state().engine.session_arc()));
    assert_eq!(h.state().engine.undo_history().len(), undo);

    transfer(&mut h, good_drop);
    let after = h.state().engine.session();
    assert!(after.track(tracks[0]).unwrap().playlists[1].clips.is_empty());
    assert_eq!(after.track(tracks[1]).unwrap().playlists[1].clips, [Clip { start: expected_start, ..clip }]);
    for track in tracks {
        let (old, new) = (before.track(track).unwrap(), after.track(track).unwrap());
        assert_eq!(new.active_playlist, old.active_playlist);
        assert_eq!(new.playlist(), old.playlist());
    }
    assert_eq!(h.state().engine.undo_history().len(), undo + 1);
    assert!(h.state_mut().engine.undo());
    assert_eq!(h.state().engine.session().tracks, before.tracks);
}

#[test]
fn dragging_a_clip_within_its_alternate_lane_keeps_the_comp_and_survives_reopen() {
    use soundcraft_model::{ChannelFormat, FileFormat, Playlist};

    let mut engine = soundcraft_engine::Engine::default();
    engine.execute("edit.mode", &json!({"mode": "slip"})).unwrap();
    let s = engine.session_mut();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Take fixture"));
    let signal = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![vec![0.25; 24_000]] };
    let source = soundcraft_engine::io::add_source(s, "Generated audio", signal, None, FileFormat::Wav);
    let clip = Clip::audio(s.new_clip_id(), "Alternate take", source, 3_000, 16_000, 9_000);
    let main = Clip::audio(s.new_clip_id(), "Main take", source, 0, 800, 2_000);
    let take = s.track_mut(track).unwrap();
    take.view = "playlists".into();
    take.playlists[0].clips.push(main.clone());
    take.playlists.push(Playlist { name: "Alternate".into(), clips: vec![clip.clone()] });
    let before = engine.session_arc();
    let undo = engine.undo_history().len();
    let mut h = harness_with(engine);
    let tl = timeline(&h);
    let y = row(&h, 0).top() + before.track(track).unwrap().height.points() + LANE_H * 0.5;
    let from = pos2(x_of(&before, tl, 18_000), y);
    let to = pos2(x_of(&before, tl, 32_000), y);
    let start = clip.start + sample_at(&before, tl, to.x) - sample_at(&before, tl, from.x);
    drag(&mut h, from, to);
    let engine = &mut h.state_mut().engine;
    let moved = Clip { start, ..clip };
    let check = |session: &Session| {
        let take = session.track(track).unwrap();
        assert_eq!(take.active_playlist, 0);
        assert_eq!(take.clips(), std::slice::from_ref(&main));
        assert_eq!(take.playlists[1].clips, std::slice::from_ref(&moved));
    };
    check(engine.session());
    assert_eq!(engine.undo_history().len(), undo + 1);
    let (bytes, _) = soundcraft_engine::io::session_bundle(engine.session()).unwrap();
    assert!(engine.undo());
    assert_eq!(engine.session().tracks, before.tracks);
    soundcraft_engine::io::open_session_bytes(engine, "Take.scraftz", &bytes).unwrap();
    check(engine.session());
}

#[test]
fn resizing_one_alternate_lane_preserves_main_clip_hit_targets_and_neighbor_height() {
    use soundcraft_model::{ChannelFormat, FileFormat, Playlist, playlist_lane};

    let mut engine = soundcraft_engine::Engine::default();
    engine.execute("edit.tool", &json!({"tool": "grabber"})).unwrap();
    let s = engine.session_mut();
    let id = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Lane fixture"));
    s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Next track"));
    let buffer = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![vec![0.25; 12_000]] };
    let source = soundcraft_engine::io::add_source(s, "Generated audio", buffer, None, FileFormat::Wav);
    let main = Clip::audio(s.new_clip_id(), "Main", source, 0, 16_000, 9_000);
    let cid = main.id;
    let track = s.track_mut(id).unwrap();
    track.view = "playlists".into();
    track.playlists[0].clips.push(main);
    track.playlists.push(Playlist::new("First alternate"));
    track.playlists.push(Playlist::new("Second alternate"));
    let original = track.height;
    let mut h = harness_with(engine);
    let first = "Lane height for First alternate";
    let second = "Lane height for Second alternate";
    let from = h.get_by_role_and_label(Role::Slider, first).rect().center();
    let old_second = h.get_by_role_and_label(Role::Slider, second).rect();
    let next_track = row(&h, 1);
    let main_click = pos2(x_of(h.state().engine.session(), timeline(&h), 20_000), row(&h, 0).top() + 12.0);
    drag(&mut h, from, from + vec2(0.0, 40.0));
    h.run_steps(3);

    let s = h.state().engine.session();
    let height = playlist_lane::height(&s.edit, id, 1);
    assert!(height > LANE_H + 20.0);
    assert_eq!(playlist_lane::height(&s.edit, id, 2), LANE_H);
    assert_eq!(s.track(id).unwrap().height, original);
    let shift = height - LANE_H;
    assert!((h.get_by_role_and_label(Role::Slider, second).rect().top() - old_second.top() - shift).abs() < 1.0);
    assert!((row(&h, 1).top() - next_track.top() - shift).abs() < 1.0);
    click(&mut h, main_click);
    assert_eq!(h.state().engine.session().edit.selected_clips, [cid]);
    let (bytes, _) = soundcraft_engine::io::session_bundle(h.state().engine.session()).unwrap();
    let engine = &mut h.state_mut().engine;
    soundcraft_engine::io::open_session_bytes(engine, "Lane size.scraftz", &bytes).unwrap();
    assert_eq!(playlist_lane::height(&engine.session().edit, id, 1), height);
}

#[test]
fn alternate_playlist_lanes_draw_only_the_clips_on_screen() {
    let mut h = harness(1);
    let tl = timeline(&h);
    let s = h.state().engine.session();
    let (view, color) = (Range::new(sample_at(s, tl, tl.min.x), sample_at(s, tl, tl.max.x)), s.tracks[0].color);
    let len = (view.end - view.start) / 20;
    // One clip well inside the view, one running past its right edge, two far beyond it.
    let starts = [view.start + 4 * len, view.end - len / 2, view.end + 20 * len, view.end + 2_000 * len];
    let s = h.state_mut().engine.session_mut();
    let mut alt = soundcraft_model::Playlist::new("alt");
    alt.clips = starts.iter().map(|&at| test_clip(s.new_clip_id().0, at, len)).collect();
    let track = s.tracks.first_mut().unwrap();
    (track.view, track.active_playlist) = ("playlists".into(), 0);
    track.playlists.push(alt);
    h.run_steps(3);
    // The main playlist is empty: every clip body in the track's rows belongs to the alternate lane.
    let bodies: Vec<Rect> = h
        .output()
        .shapes
        .iter()
        .filter_map(|c| match &c.shape {
            Shape::Rect(r) if r.fill == clip_colors(color, false).0 => Some(r.rect),
            _ => None,
        })
        .collect();
    assert_eq!(bodies.len(), 2, "only the two clips that show are drawn: {bodies:?}");
    assert!(bodies.iter().all(|r| r.max.x > tl.min.x && r.min.x < tl.max.x), "{bodies:?} are not all on screen");
}

fn test_clip(id: u64, start: Samples, len: Samples) -> Clip {
    Clip::audio(ClipId(id), "c", soundcraft_model::SourceId(0), 0, start, len)
}

#[test]
fn cut_is_found_among_the_playlist_neighbours() {
    // Selection never enters: it recolours the body, so a selected clip gets the same edges as any other.
    let clips = [test_clip(1, 0, 100), test_clip(2, 100, 100), test_clip(3, 200, 100), test_clip(4, 400, 50)];
    let cuts: Vec<ClipCut> = clips.iter().map(|c| clip_cut_in(&clips, c)).collect();
    assert_eq!(cuts, [ClipCut { left: false, right: true }, ClipCut { left: true, right: true }, ClipCut { left: true, right: false }, ALONE]);
}

#[test]
fn cut_does_not_depend_on_the_playlist_order() {
    // Bring to Front / Send to Back reorder a playlist (its order is the stacking order): the seam stays.
    let (a, b) = (test_clip(1, 0, 100), test_clip(2, 100, 100));
    let reordered = [b.clone(), a.clone()];
    assert_eq!(clip_cut_in(&reordered, &a), ClipCut { left: false, right: true });
    assert_eq!(clip_cut_in(&reordered, &b), ClipCut { left: true, right: false });
    let run = [test_clip(3, 200, 100), test_clip(1, 0, 100), test_clip(2, 100, 100)];
    let cuts: Vec<ClipCut> = run.iter().map(|c| clip_cut_in(&run, c)).collect();
    assert_eq!(cuts, [ClipCut { left: true, right: false }, ClipCut { left: false, right: true }, ClipCut { left: true, right: true }]);
}

#[test]
fn layered_clips_share_a_seam_only_where_they_really_meet() {
    // A short clip inside a long one does not hide the seam between the long clip and the next.
    let clips = [test_clip(1, 0, 100), test_clip(2, 10, 10), test_clip(3, 100, 100)];
    assert_eq!(clip_cut_in(&clips, &clips[2]), ClipCut { left: true, right: false });
    assert_eq!(clip_cut_in(&clips, &clips[0]), ClipCut { left: false, right: true });
    assert_eq!(clip_cut_in(&clips, &clips[1]), ALONE);
    // Two clips on one start, and a lone clip.
    let same = [test_clip(1, 0, 100), test_clip(2, 0, 100), test_clip(3, 300, 100)];
    assert_eq!(clip_cut_in(&same, &same[1]), ALONE);
    assert_eq!(clip_cut_in(&same, &same[2]), ALONE);
    assert_eq!(clip_cut_in(&[], &test_clip(9, 0, 100)), ALONE);
}

#[test]
fn marks_pill_is_hidden_when_the_clip_is_too_narrow_for_it() {
    // A 60 pt clip from x=100 (pills start at 102) holds a 30 pt pill at its right end.
    assert_eq!(marks_pill_left(102.0, 160.0, 30.0), Some(128.0));
    // Exactly full: the pill's left edge meets the leftmost x.
    assert_eq!(marks_pill_left(102.0, 134.0, 30.0), Some(102.0));
    // Any narrower and it would veil the clip: hidden.
    assert_eq!(marks_pill_left(102.0, 133.0, 30.0), None);
    assert_eq!(marks_pill_left(102.0, f32::NAN, 30.0), None);
}

#[test]
fn an_overlapping_clip_covers_the_pill_of_the_clip_below() {
    let mut h = smart_demo();
    h.step();
    let tl = timeline(&h);
    let (below, lane) = clip_on_screen(&h, |xs, xe| xs > tl.min.x + 30.0 && xe < tl.max.x - 100.0 && xe - xs > 100.0);
    // A copy on top (last in the playlist), starting at the same place.
    let s = h.state_mut().engine.session_mut();
    let (track, _) = s.find_clip(below.id).unwrap();
    let id = s.new_clip_id();
    let top = Clip { id, name: "Top".into(), ..below.clone() };
    s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(top);
    h.step();
    h.step();
    let s = h.state().engine.session();
    let at = pos2(x_of(s, tl, below.start) + PILL_INSET, lane.min.y + 1.0 + PILL_INSET);
    let shapes = &h.output().shapes;
    let pills: Vec<(usize, Rect)> = shapes
        .iter()
        .enumerate()
        .filter_map(|(i, shape)| match &shape.shape {
            Shape::Rect(r) if r.fill == PILL_BG && r.rect.min == at => Some((i, r.rect)),
            _ => None,
        })
        .collect();
    assert_eq!(pills.len(), 2, "both clips draw a pill at the same spot");
    let ((lower, pill), (upper, _)) = (pills[0], pills[1]);
    assert!(
        shapes[lower + 1..upper].iter().any(|shape| matches!(&shape.shape, Shape::Rect(r) if r.fill != PILL_BG && r.rect.contains_rect(pill))),
        "the top clip's body is painted between the two pills, so it hides the lower pill"
    );
}

#[test]
fn selection_markers_are_blue_or_red_when_a_track_is_armed() {
    for t in [Tokens::DARK, Tokens::LIGHT] {
        let (blue, red) = (selection_marker_colour(&t, false), selection_marker_colour(&t, true));
        assert!(blue.b() > blue.r() && blue.b() > blue.g(), "{blue:?} is not blue");
        assert!(red.r() > red.g() && red.r() > red.b(), "{red:?} is not red");
    }
}

type Piece = (Color32, Vec<egui::Pos2>);

/// The filled pieces of `shapes`, as (fill, points).
fn fills(shapes: &[Shape]) -> Vec<Piece> {
    let filled = |s: &Shape| match s {
        Shape::Path(p) if p.fill != Color32::TRANSPARENT => Some((p.fill, p.points.clone())),
        _ => None,
    };
    shapes.iter().filter_map(filled).collect()
}

/// The outlines of `shapes`: closed, unfilled paths, as (stroke colour, width, points).
fn outlines(shapes: &[Shape]) -> Vec<(egui::epaint::ColorMode, f32, Vec<egui::Pos2>)> {
    let outline = |s: &Shape| match s {
        Shape::Path(p) if p.closed && p.fill == Color32::TRANSPARENT => Some((p.stroke.color.clone(), p.stroke.width, p.points.clone())),
        _ => None,
    };
    shapes.iter().filter_map(outline).collect()
}

/// Leftmost and rightmost x, and topmost and bottommost y, of some pieces.
fn extent(pieces: &[Piece]) -> (f32, f32, f32, f32) {
    let pts = || pieces.iter().flat_map(|(_, p)| p.iter());
    let fold = |f: fn(f32, f32) -> f32, init: f32, get: fn(&egui::Pos2) -> f32| pts().map(get).fold(init, f);
    (fold(f32::min, f32::MAX, |p| p.x), fold(f32::max, f32::MIN, |p| p.x), fold(f32::min, f32::MAX, |p| p.y), fold(f32::max, f32::MIN, |p| p.y))
}

#[test]
fn a_range_gets_the_left_half_of_the_arrow_at_its_start_and_the_right_half_at_its_end() {
    let row = Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 17.0));
    let range = selection_markers(100.0, 200.0, row, Color32::BLUE, Color32::BLACK);
    let pieces = fills(&range);
    assert_eq!(pieces.len(), 4, "a bar and a wing for each end");
    // Left half: cut edge on the start, ten pixels of bar and wing out to its left, row-high.
    assert_eq!(extent(&pieces[..2]), (90.0, 100.0, 0.5, 16.5));
    // Right half: cut edge on the end, wing out to its right.
    assert_eq!(extent(&pieces[2..]), (200.0, 210.0, 0.5, 16.5));
    // The wing starts at mid-height and its slope ends at the foot of the cut edge: nothing below it.
    assert_eq!(pieces[1].1, vec![pos2(90.0, 8.5), pos2(100.0, 8.5), pos2(100.0, 16.5)]);
    // Each half is outlined on its own, thin and dark, cut edge included.
    let lines = outlines(&range);
    assert_eq!(lines.len(), 2);
    assert!(lines.iter().all(|(c, w, pts)| *c == egui::epaint::ColorMode::Solid(Color32::BLACK) && *w == 1.0 && pts.len() == 5));
}

#[test]
fn an_empty_selection_joins_the_halves_into_the_whole_arrow() {
    let row = Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 17.0));
    let point = selection_markers(150.0, 150.0, row, Color32::BLUE, Color32::BLACK);
    let pieces = fills(&point);
    assert_eq!(pieces.len(), 2, "a shaft and a head, with no seam");
    assert_eq!(extent(&pieces), (140.0, 160.0, 0.5, 16.5), "centred on 150");
    assert_eq!(pieces[0].1, vec![pos2(146.0, 0.5), pos2(154.0, 0.5), pos2(154.0, 8.5), pos2(146.0, 8.5)]);
    assert_eq!(pieces[1].1, vec![pos2(140.0, 8.5), pos2(160.0, 8.5), pos2(150.0, 16.5)], "tip on the position");
    // One outline, built only from the corners of the two halves, nothing along the cut axis.
    let lines = outlines(&point);
    assert_eq!(lines.len(), 1);
    let (left, right) = (arrow_half(150.0, row, -1.0), arrow_half(150.0, row, 1.0));
    assert_eq!(lines[0].2.len(), 7);
    assert!(lines[0].2.iter().all(|p| left.contains(p) || right.contains(p)));
    assert!(lines[0].2.windows(2).all(|w| !(w[0].x == 150.0 && w[1].x == 150.0)));
    // The halves are mirror images across the cut axis, so they always fit together.
    for (l, r) in left.iter().zip(&right) {
        assert_eq!((300.0 - l.x, l.y), (r.x, r.y));
    }
}

/// Everything `draw_rulers` paints for a selection, with the clip rectangle of each shape. The
/// timeline starts at x 100 and the view at sample `scroll`. Rulers are Bars|Beats (row y 3..20)
/// over Min:Secs (row y 20..37); `main` picks which carries the markers.
fn ruler_shapes(selection: Range, scroll: Samples, armed: bool, main: TimeFormat) -> Vec<egui::epaint::ClippedShape> {
    let _palette = crate::theme::lock_test_palette();
    let mut engine = soundcraft_engine::Engine::default();
    engine.execute("track.new", &json!({"count": 1})).unwrap();
    let session = engine.session_mut();
    session.edit.selection = selection;
    session.edit.link_timeline_edit = true;
    session.edit.zoom.scroll = scroll;
    session.edit.zoom.samples_per_px = 1_000.0;
    session.edit.main_counter = main;
    session.tracks[0].mixer.record_arm = armed;
    let mut app = SoundApp::new(engine, None, crate::Services::default());
    let tl = Rect::from_min_max(pos2(100.0, 100.0), pos2(900.0, 500.0));
    let rulers_rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(900.0, 100.0));
    let rulers = ["bars_beats".to_string(), "min_secs".to_string()];
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx, true);
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| draw_rulers(&mut app, ui, rulers_rect, tl, &rulers));
    output.textures_delta.clear();
    output.shapes
}

/// The marker pieces (accent or record fill) and the number of dark outlines `draw_rulers`
/// paints for a selection, with the view at the start of the session.
fn ruler_markers(selection: Range, armed: bool, main: TimeFormat) -> (Vec<Piece>, usize) {
    let t = Tokens::current();
    let shapes: Vec<Shape> = ruler_shapes(selection, 0, armed, main).into_iter().map(|s| s.shape).collect();
    let dark = outlines(&shapes).iter().filter(|(c, w, _)| *c == egui::epaint::ColorMode::Solid(t.text_dark) && *w == 1.0).count();
    (fills(&shapes).into_iter().filter(|(c, _)| *c == t.accent || *c == t.rec).collect(), dark)
}

#[test]
fn rulers_mark_a_range_and_a_point_in_the_main_ruler_and_red_when_armed() {
    let _palette = crate::theme::lock_test_palette();
    let t = Tokens::current();
    for armed in [false, true] {
        let colour = if armed { t.rec } else { t.accent };
        // 30_000..60_000 samples at 1_000 samples/px: x 130 and 160, in the Min:Secs row (y 20..37).
        let (range, dark) = ruler_markers(Range::new(30_000, 60_000), armed, TimeFormat::MinSecs);
        assert_eq!(range.len(), 4, "a bar and a wing for each end");
        assert!(range.iter().all(|(c, _)| *c == colour), "{range:?}");
        assert_eq!(extent(&range[..2]), (120.0, 130.0, 20.5, 36.5), "the start, cut edge on 130");
        assert_eq!(extent(&range[2..]), (160.0, 170.0, 20.5, 36.5), "the end, cut edge on 160");
        assert_eq!(dark, 2);
        // A point: the whole arrow centred on the insertion point, one outline.
        let (point, dark) = ruler_markers(Range::point(30_000), armed, TimeFormat::MinSecs);
        assert_eq!(extent(&point), (120.0, 140.0, 20.5, 36.5));
        assert!(point.iter().all(|(c, _)| *c == colour) && dark == 1);
    }
    // The markers follow the main counter: with Bars|Beats main they move to the first row (y 3..20).
    let (bars, _) = ruler_markers(Range::point(30_000), false, TimeFormat::BarsBeats);
    assert_eq!(extent(&bars), (120.0, 140.0, 3.5, 19.5));
}

/// Clip rectangles of the marker pieces (accent fill) `draw_rulers` paints, with their extent.
fn marker_clips(selection: Range, scroll: Samples) -> Vec<(Rect, Rect)> {
    let accent = Tokens::current().accent;
    ruler_shapes(selection, scroll, false, TimeFormat::MinSecs)
        .into_iter()
        .filter_map(|c| match c.shape {
            Shape::Path(p) if p.fill == accent => Some((c.clip_rect, Rect::from_points(&p.points))),
            _ => None,
        })
        .collect()
}

#[test]
fn the_arrow_at_position_zero_is_not_cut_at_the_edge_of_the_timeline() {
    let _palette = crate::theme::lock_test_palette();
    // Insertion at 0 with scroll 0, as in a new session: x 100, the timeline's left edge, so the
    // left wing sits in the 10 px next to it (x 90..100). The Min:Secs row is y 20..37.
    for selection in [Range::point(0), Range::new(0, 30_000)] {
        let clips = marker_clips(selection, 0);
        assert!(clips.len() >= 2, "{clips:?}");
        let (clip, drawn) = clips.iter().fold((Rect::NOTHING, Rect::NOTHING), |(c, d), (clip, piece)| (c.union(*clip), d.union(*piece)));
        assert_eq!(drawn.min.x, 90.0, "the left wing starts 10 px before the edge");
        assert!(clip.contains_rect(drawn), "the clip {clip:?} cuts the arrow {drawn:?}");
        // ...and only the ruler row's strip is opened: the same band of rows, nothing wider.
        assert_eq!((clip.min.x, clip.min.y, clip.max.y), (90.0, 20.0, 37.0), "{clip:?}");
    }
}

#[test]
fn a_start_scrolled_out_of_view_does_not_bleed_into_the_strip_beside_the_timeline() {
    let _palette = crate::theme::lock_test_palette();
    // Scrolled 5 px: the insertion at 0 is at x 95, off the timeline (which starts at x 100).
    let clips = marker_clips(Range::point(0), 5_000);
    assert!(!clips.is_empty());
    assert!(clips.iter().all(|(clip, _)| clip.min.x == 100.0), "{clips:?}");
}

/// x of every insertion-point stroke painted in the last frame.
fn insertion_xs(h: &Harness<SoundApp>) -> Vec<f32> {
    lines(h, Tokens::current().insertion).iter().map(|l| l[0].x).collect()
}

/// Every line segment of `colour` painted in the last frame.
fn lines(h: &Harness<SoundApp>, colour: Color32) -> Vec<[Pos2; 2]> {
    let line = |shape: &Shape| match shape {
        Shape::LineSegment { points, stroke } if stroke.color == colour => Some(*points),
        _ => None,
    };
    h.output().shapes.iter().filter_map(|c| line(&c.shape)).collect()
}

/// Centre x of the ruler arrow's head (a 20 px wide filled triangle in the marker colour) in the last frame.
fn arrow_xs(h: &Harness<SoundApp>) -> Vec<f32> {
    let shapes: Vec<Shape> = h.output().shapes.iter().map(|c| c.shape.clone()).collect();
    let heads = fills(&shapes).into_iter().filter(|(c, pts)| *c == Tokens::current().accent && pts.len() == 3);
    heads.map(|piece| extent(&[piece])).filter(|(x0, x1, _, _)| (x1 - x0 - 20.0).abs() < 0.01).map(|(x0, x1, _, _)| (x0 + x1) / 2.0).collect()
}

/// Steps until the blinking insertion point is on (at most one second and a half).
fn step_to_insertion_on(h: &mut Harness<SoundApp>) {
    for _ in 0..90 {
        if !insertion_rows(h).is_empty() {
            return;
        }
        h.step();
    }
}

/// An insertion point on row 2, then playback from it with the view held still.
fn playing_from_an_insertion_point() -> (Harness<'static, SoundApp>, Samples) {
    let mut h = harness(4);
    h.state_mut().run("options.scrolling", json!({"mode": "none"})).unwrap();
    let a = lane_point(&h, 2);
    click(&mut h, a);
    let at = h.state().engine.session().edit.selection.start;
    h.state_mut().run("transport.play", json!({})).unwrap();
    h.run_steps(5);
    assert!(h.state().is_playing());
    (h, at)
}

#[test]
fn the_insertion_point_stays_drawn_while_playing_beside_the_playhead() {
    let (mut h, at) = playing_from_an_insertion_point();
    step_to_insertion_on(&mut h);
    assert!(h.state().is_playing());
    assert!(h.state().position() > at, "the playhead did not move on");
    let (s, tl) = (h.state().engine.session(), timeline(&h));
    assert_eq!(insertion_rows(&h), [2], "only on the selected track");
    let x = x_of(s, tl, at);
    assert!(matches!(insertion_xs(&h)[..], [i] if (i - x).abs() < 0.01), "{:?} is not on {x}", insertion_xs(&h));
    // The playback line has its own colour and is already further along.
    assert_ne!(Tokens::current().insertion, Tokens::current().playback);
    // (The overview paints a small playhead of its own: keep the line that crosses all four tracks.)
    let span = row(&h, 3).max.y - row(&h, 0).min.y;
    let playhead: Vec<f32> = lines(&h, Tokens::current().playback).iter().filter(|l| l[1].y - l[0].y >= span).map(|l| l[0].x).collect();
    assert!(matches!(playhead[..], [p] if p > x), "{playhead:?} is not past the insertion point {x}");
}

#[test]
fn a_click_in_a_track_while_playing_moves_the_insertion_point_and_the_arrow_not_the_playback() {
    let (mut h, at) = playing_from_an_insertion_point();
    let (s, tl) = (h.state().engine.session(), timeline(&h));
    assert!(matches!(arrow_xs(&h)[..], [a] if (a - x_of(s, tl, at)).abs() < 0.01), "{:?} is not on the insertion point", arrow_xs(&h));
    h.state_mut().advance_test_clock(std::time::Duration::ZERO);
    h.step();
    let before = h.state().position();
    let b = lane_point(&h, 0) + vec2(300.0, 0.0);
    click(&mut h, b);
    let s = h.state().engine.session();
    let want = sample_at(s, timeline(&h), b.x);
    assert_eq!(s.edit.selection, Range::point(want));
    assert_eq!(s.edit.selected_tracks, row_ids(&h)[..1]);
    let x = x_of(s, timeline(&h), want);
    assert!(matches!(arrow_xs(&h)[..], [a] if (a - x).abs() < 0.01), "{:?} is not on {x}", arrow_xs(&h));
    assert!(h.state().is_playing());
    assert_eq!(h.state().position(), before);
    h.state_mut().advance_test_clock(std::time::Duration::from_millis(50));
    h.step();
    let pos = h.state().position();
    assert!(pos.abs_diff(before + 2_400) <= 1 && pos < want, "playback went from {before} to {pos}, the click is at {want}");
    step_to_insertion_on(&mut h);
    assert!(matches!(insertion_xs(&h)[..], [i] if (i - x).abs() < 0.01), "{:?} is not on {x}", insertion_xs(&h));
    assert_eq!(insertion_rows(&h), [0]);
}

#[test]
fn up_and_down_capture_exact_edit_boundaries_while_playback_keeps_advancing() {
    use std::time::Duration;

    for linked in [false, true] {
        let mut h = harness(3);
        let tracks = row_ids(&h);
        let focus = [tracks[0], tracks[2]];
        let timeline = Range::new(5_000, 9_000);
        let app = h.state_mut();
        app.engine.session_mut().edit.timeline_selection = timeline;
        app.engine.session_mut().edit.link_timeline_edit = linked;
        app.engine.execute("edit.select", &json!({"tracks": focus, "start": 7_000, "exact": true})).unwrap();
        app.advance_test_clock(Duration::ZERO);
        h.step();
        h.key_press(egui::Key::ArrowUp);
        h.step();
        assert_eq!(h.state().engine.session().edit.selection, Range::point(7_000));
        assert!(!h.state().is_playing());
        let sr = h.state().engine.session().sample_rate;
        let start = sr.samples(1.125);
        let end = sr.samples(1.375);
        let undo = h.state().engine.undo_history().len();

        h.state_mut().engine.execute("transport.play", &json!({"from": sr.samples(1.0)})).unwrap();
        h.step();
        assert!(h.state().is_playing());
        h.state_mut().advance_test_clock(Duration::from_millis(125));
        h.key_press(egui::Key::ArrowUp);
        h.step();
        assert!(h.state().is_playing());
        assert_eq!(h.state().position(), start);
        assert_eq!(h.state().engine.session().edit.selection, Range::point(start));
        assert!(h.state().engine.transport_requests.is_empty());

        h.state_mut().advance_test_clock(Duration::from_millis(250));
        h.key_press(egui::Key::ArrowDown);
        h.step();
        assert!(h.state().is_playing());
        assert_eq!(h.state().position(), end);
        let edit = &h.state().engine.session().edit;
        let selected = Range::new(start, end);
        assert_eq!(edit.selection, selected);
        assert_eq!(edit.selected_tracks, focus);
        assert_eq!(edit.timeline_selection, if linked { selected } else { timeline });
        assert_eq!(h.state().engine.undo_history().len(), undo);
        assert!(h.state().engine.transport_requests.is_empty());

        h.state_mut().advance_test_clock(Duration::from_millis(125));
        h.step();
        assert!(h.state().is_playing());
        assert_eq!(h.state().position(), sr.samples(1.5));
        assert_eq!(h.state().engine.session().edit.selection, selected);
    }
}

#[test]
fn playhead_is_red_only_while_recording() {
    for t in [Tokens::DARK, Tokens::LIGHT] {
        assert_eq!(playhead_colour(&t, true), t.playhead);
        assert_eq!(playhead_colour(&t, false), t.playback);
        assert_ne!(t.playback, t.playhead, "plain playback must not read as the record line");
    }
}

/// WCAG contrast ratio between two colours (1 = identical, 21 = black on white).
fn contrast(a: Color32, b: Color32) -> f32 {
    let lum = |c: Color32| {
        let lin = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
    };
    let (hi, lo) = (lum(a).max(lum(b)), lum(a).min(lum(b)));
    (hi + 0.05) / (lo + 0.05)
}

/// The edit cursor stands still beside the moving playback line while playing: in both themes
/// they must be two clearly different greys, and the line must still read on the lanes.
#[test]
fn the_playback_line_is_set_apart_from_the_insertion_point_in_both_themes() {
    for (name, t) in [("dark", Tokens::DARK), ("light", Tokens::LIGHT)] {
        let apart = contrast(t.playback, t.insertion);
        assert!(apart >= 2.5, "{name}: playback {:?} and insertion {:?} are only {apart:.2}:1 apart", t.playback, t.insertion);
        let reads = contrast(t.playback, t.playlist_bg);
        assert!(reads >= 3.0, "{name}: the playback line is only {reads:.2}:1 on the lanes");
    }
}

/// The colour `overlay` gives the full-height playback line (width 1.5) in this transport state.
fn playback_line_colour(recording: bool) -> Option<Color32> {
    use egui::{Rect, pos2};
    let _palette = crate::theme::lock_test_palette();
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
    app.engine.session_mut().edit.zoom.samples_per_px = 1_000.0;
    app.engine.transport.playing = true;
    app.engine.transport.recording = recording;
    app.engine.transport.position = 80_000;
    let tl = Rect::from_min_max(pos2(100.0, 100.0), pos2(900.0, 500.0));
    let area = Rect::from_min_max(pos2(100.0, 50.0), tl.max);
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| overlay(&mut app, ui, tl, area));
    output.textures_delta.clear();
    output.shapes.iter().find_map(|s| match &s.shape {
        Shape::LineSegment { points, stroke } if points[0].x == 180.0 && stroke.width == 1.5 => Some(stroke.color),
        _ => None,
    })
}

#[test]
fn overlay_draws_the_playback_line_neutral_and_the_record_line_red() {
    let _palette = crate::theme::lock_test_palette();
    let t = Tokens::current();
    assert_eq!(playback_line_colour(false), Some(t.playback));
    assert_eq!(playback_line_colour(true), Some(t.playhead));
}

#[test]
fn alt_click_on_a_marker_deletes_it() {
    let mut engine = soundcraft_engine::demo::demo_engine();
    engine.session_mut().edit.rulers = vec!["markers".into()];
    engine.execute("markers.add", &json!({"at": 48_000, "name": "Alt-delete me"})).unwrap();
    let mut h = harness_with(engine);
    let s = h.state().engine.session_arc();
    let marker = s.markers.iter().find(|m| m.name == "Alt-delete me").unwrap();
    let at = pos2(x_of(&s, timeline(&h), marker.start), timeline(&h).min.y - 11.5);
    let before = s.markers.len();

    click_with(&mut h, at, egui::Modifiers::ALT);

    assert_eq!(h.state().engine.session().markers.len(), before - 1);
    assert!(!h.state().engine.session().markers.iter().any(|m| m.name == "Alt-delete me"));
}

#[test]
fn two_alternate_marker_rulers_keep_their_names_and_membership_after_reopening() {
    let mut engine = soundcraft_engine::Engine::default();
    engine.session_mut().edit.rulers = vec!["min_secs".into(), "markers2".into(), "markers4".into()];
    engine.execute("markers.add", &json!({"name": "ADR cue", "at": 20_000, "ruler": 2})).unwrap();
    engine.execute("markers.add", &json!({"name": "Effects cue", "at": 60_000, "ruler": 4})).unwrap();
    let markers = engine.session().markers.clone();
    let mut h = harness_with(engine);

    for (initial, name) in [("Markers 2", "Dialogue"), ("Markers 4", "Effects")] {
        h.get_by_role_and_label(Role::Button, initial).click();
        h.run_steps(2);
        h.event(egui::Event::Text(name.into()));
        h.step();
        h.get_by_label("Rename").click();
        h.run_steps(2);
        assert!(h.query_by_role_and_label(Role::Button, name).is_some());
    }
    let (bytes, _) = soundcraft_engine::io::session_bundle(h.state().engine.session()).unwrap();
    let mut reopened = soundcraft_engine::Engine::default();
    soundcraft_engine::io::open_session_bytes(&mut reopened, "Named marker rulers.scraftz", &bytes).unwrap();
    assert_eq!(reopened.session().markers, markers);
    assert_eq!(reopened.session().edit.rulers, ["min_secs", "markers2", "markers4"]);
    let h = harness_with(reopened);
    assert!(h.query_by_role_and_label(Role::Button, "Dialogue").is_some());
    assert!(h.query_by_role_and_label(Role::Button, "Effects").is_some());
    for name in ["ADR cue", "Effects cue"] {
        assert!(h.output().shapes.iter().any(|shape| matches!(&shape.shape, Shape::Text(text) if text.galley.text() == name)));
    }
}

#[test]
fn same_time_track_markers_keep_their_names_owners_and_separate_visibility_after_reopening() {
    let mut h = harness(2);
    let tracks = row_ids(&h);
    let app = h.state_mut();
    app.engine.session_mut().edit.rulers = vec!["min_secs".into(), "markers".into()];
    app.engine.session_mut().edit.zoom.samples_per_px = 480.0;
    h.run_steps(2);
    let at = 48_000;
    let lane_menu = |h: &mut Harness<SoundApp>, i| {
        let x = x_of(h.state().engine.session(), timeline(h), at);
        let pos = pos2(x, row(h, i).center().y);
        h.hover_at(pos);
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE });
            h.step();
        }
        h.run_steps(2);
    };
    for (i, name) in ["Dialogue cue", "Effects cue"].into_iter().enumerate() {
        lane_menu(&mut h, i);
        h.get_by_label("Add Track Marker").click();
        h.run_steps(2);
        let e = &mut h.state_mut().engine;
        let markers = &e.session().markers;
        let marker = markers.iter().find(|m| m.track == Some(tracks[i])).unwrap();
        assert_eq!(marker.start, at);
        let id = marker.id;
        e.execute("markers.edit", &json!({"id": id.0, "rename": name})).unwrap();
        h.step();
    }
    let painted = |h: &Harness<SoundApp>, name: &str| {
        h.output()
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Text(text) if text.galley.text() == name => Some(text.pos.y),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    for (i, name) in ["Dialogue cue", "Effects cue"].into_iter().enumerate() {
        let labels = painted(&h, name);
        assert_eq!(labels.len(), 1, "{name} appears only on its track");
        assert!(row(&h, i).y_range().contains(labels[0]));
    }

    lane_menu(&mut h, 1);
    h.get_by_label("Show Track Markers").click();
    h.run_steps(2);
    let (bytes, _) = soundcraft_engine::io::session_bundle(h.state().engine.session()).unwrap();
    let mut reopened = soundcraft_engine::Engine::default();
    soundcraft_engine::io::open_session_bytes(&mut reopened, "Track marker ownership.scraftz", &bytes).unwrap();
    let found = reopened.session().markers.iter().map(|m| (m.name.as_str(), m.track, m.start)).collect::<Vec<_>>();
    assert_eq!(found, [("Dialogue cue", Some(tracks[0]), at), ("Effects cue", Some(tracks[1]), at)]);
    let mut h = harness_with(reopened);
    assert_eq!(painted(&h, "Dialogue cue").len(), 1);
    assert!(painted(&h, "Effects cue").is_empty());
    lane_menu(&mut h, 1);
    h.get_by_label("Show Track Markers").click();
    h.run_steps(2);
    assert_eq!(painted(&h, "Dialogue cue").len(), 1);
    assert_eq!(painted(&h, "Effects cue").len(), 1);
}

#[test]
fn marker_ruler_copy_and_paste_transfers_only_that_rulers_markers_and_keeps_clipboard_audio() {
    use soundcraft_model::{ChannelFormat, FileFormat, MarkerKind};

    let mut s = Session::default();
    s.edit.link_timeline_edit = false;
    s.edit.rulers = vec!["min_secs".into(), "markers2".into(), "markers4".into()];
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Audio clipboard"));
    let sample_rate = s.sample_rate.hz();
    let source = soundcraft_engine::io::add_source(
        &mut s,
        "Generated audio",
        craft_audio::AudioBuffer { sample_rate, channels: vec![vec![0.5; 1_000]] },
        None,
        FileFormat::Wav,
    );
    let clip = s.new_clip_id();
    ops::place_clip(&mut s, track, Clip::audio(clip, "Material", source, 0, 0, 1_000));
    let mut engine = soundcraft_engine::Engine::new(s);
    engine.execute("markers.add", &json!({"name": "Cue", "at": 225, "ruler": 2})).unwrap();
    let selected = engine.execute("markers.add", &json!({"name": "Passage", "kind": "selection", "start": 280, "end": 530, "ruler": 2})).unwrap();
    engine.execute("markers.edit", &json!({"number": selected["number"], "comments": "Keep timing", "color": [100, 20, 180]})).unwrap();
    engine.execute("markers.add", &json!({"name": "Other ruler", "at": 240, "ruler": 4})).unwrap();
    engine.execute("markers.add", &json!({"name": "Outside range", "at": 500, "ruler": 2})).unwrap();
    engine.execute("edit.select", &json!({"tracks": [track.0], "start": 0, "end": 1_000})).unwrap();
    engine.execute("edit.copy", &json!({})).unwrap();
    engine.execute("edit.select_timeline", &json!({"start": 200, "end": 500})).unwrap();
    let clipboard_audio = engine.clipboard.tracks.clone();
    let before = engine.session_arc();
    let undo = engine.undo_history().len();
    let mut h = harness_with(engine);

    h.get_by_role_and_label(Role::Button, "Markers 2").click();
    h.run_steps(2);
    h.get_by_label("Copy Markers in Range").click();
    h.run_steps(2);
    let markers = &h.state().engine.clipboard.markers;
    assert_eq!(markers.iter().map(|m| (m.name.as_str(), m.start, m.end)).collect::<Vec<_>>(), [("Cue", 25, 25), ("Passage", 80, 330)]);
    assert_eq!(h.state().engine.clipboard.tracks, clipboard_audio);
    assert_eq!(h.state().engine.undo_history().len(), undo);

    h.state_mut().engine.execute("edit.select_timeline", &json!({"start": 1_400, "end": 1_400})).unwrap();
    h.step();
    h.get_by_role_and_label(Role::Button, "Markers 4").click();
    h.run_steps(2);
    h.get_by_label("Paste Markers at Range Start").click();
    h.run_steps(2);
    let current = h.state().engine.session();
    let pasted: Vec<_> = current.markers.iter().filter(|m| m.start >= 1_400).collect();
    assert_eq!(
        pasted.iter().map(|m| (m.name.as_str(), m.ruler, m.start, m.end)).collect::<Vec<_>>(),
        [("Cue", 4, 1_425, 1_425), ("Passage", 4, 1_480, 1_730)]
    );
    assert_eq!(pasted[1].kind, MarkerKind::Selection);
    assert_eq!(pasted[1].comments, "Keep timing");
    assert_eq!(pasted[1].color, Some([100, 20, 180]));
    assert_eq!(&current.markers[..before.markers.len()], before.markers.as_slice());
    assert_eq!(current.tracks, before.tracks);
    assert_eq!(current.edit.selection, before.edit.selection);
    assert_eq!(h.state().engine.clipboard.tracks, clipboard_audio);
    assert_eq!(h.state().engine.undo_history().len(), undo + 1);
}

#[test]
fn numbering_the_selected_ruler_markers_previews_and_saves_names_without_moving_locations() {
    let mut engine = soundcraft_engine::Engine::default();
    engine.session_mut().edit.rulers = vec!["markers2".into()];
    engine.execute("options.link_timeline_edit", &json!({"value": false})).unwrap();
    engine.execute("edit.select", &json!({"start": 100, "end": 900})).unwrap();
    engine.execute("edit.select_timeline", &json!({"start": 10_000, "end": 35_000})).unwrap();
    let later = engine
        .execute(
            "markers.add",
            &json!({"name": "Original range", "kind": "selection", "start": 24_000, "end": 48_000, "ruler": 2, "reference": "musical"}),
        )
        .unwrap();
    let earlier = engine.execute("markers.add", &json!({"name": "Original point", "at": 12_000, "ruler": 2})).unwrap();
    engine.execute("markers.edit", &json!({"number": later["number"], "comments": "Keep range", "color": [50, 110, 80]})).unwrap();
    engine.execute("markers.add", &json!({"name": "Other ruler", "at": 16_000, "ruler": 1})).unwrap();
    engine.execute("markers.add", &json!({"name": "Range end", "at": 35_000, "ruler": 2})).unwrap();
    let mut expected = engine.session().markers.clone();
    for (number, name) in [(earlier["number"].as_u64().unwrap(), "Scene 01"), (later["number"].as_u64().unwrap(), "Scene 02")] {
        expected.iter_mut().find(|marker| u64::from(marker.number) == number).unwrap().name = name.into();
    }
    let before = engine.session_arc();
    let undo = engine.undo_history().len();
    let mut h = harness_with(engine);
    let timeline = timeline(&h);
    let pos = pos2(x_of(h.state().engine.session(), timeline, 16_000), timeline.min.y - 11.5);
    h.event(egui::Event::PointerMoved(pos));
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE });
    }
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Batch Rename Markers…").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::TextInput, "Name Prefix").focus();
    h.step();
    h.event(egui::Event::Text("Scene ".into()));
    h.run_steps(2);
    h.get_by_label("Scene 01");
    h.get_by_label("Scene 02");
    assert!(h.query_by_label("Scene 03").is_none());
    assert_eq!(h.state().engine.session(), before.as_ref());

    h.get_by_role_and_label(Role::Button, "Rename").click();
    h.run_steps(2);
    let e = &h.state().engine;
    assert_eq!(e.session().markers, expected);
    assert_eq!(e.session().edit, before.edit);
    assert_eq!(e.undo_history().len(), undo + 1);
    let (bytes, _) = soundcraft_engine::io::session_bundle(e.session()).unwrap();
    let mut reopened = soundcraft_engine::Engine::default();
    soundcraft_engine::io::open_session_bytes(&mut reopened, "Marker names.scraftz", &bytes).unwrap();
    assert_eq!(reopened.session().markers, expected);
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(h.state().engine.session(), before.as_ref());
}

#[test]
fn shift_click_on_a_ruler_marker_extends_the_selected_tracks() {
    let mut engine = soundcraft_engine::demo::demo_engine();
    engine.session_mut().edit.rulers = vec!["markers".into()];
    engine.execute("markers.add", &json!({"at": 48_000, "name": "Earlier"})).unwrap();
    let track = engine.session().tracks[0].id;
    engine.execute("options.link_timeline_edit", &json!({"value": true})).unwrap();
    engine.execute("edit.select", &json!({"tracks": [track], "start": 96_000, "exact": true})).unwrap();
    let mut h = harness_with(engine);
    let tl = timeline(&h);
    let at = pos2(x_of(h.state().engine.session(), tl, 48_000), tl.min.y - 11.5);

    click_with(&mut h, at, egui::Modifiers::SHIFT);

    let edit = &h.state().engine.session().edit;
    assert_eq!(edit.selection, Range::new(48_000, 96_000));
    assert_eq!(edit.timeline_selection, edit.selection);
    assert_eq!(edit.selected_tracks, [track]);
}

#[test]
fn double_clicking_a_linked_timebase_ruler_selects_visible_audio_and_midi_material() {
    use soundcraft_model::{ChannelFormat, FileFormat};

    let mut s = Session::default();
    s.edit.link_timeline_edit = true;
    s.edit.rulers = vec!["min_secs".into()];
    let audio = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Visible audio"));
    let midi = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Visible MIDI"));
    let hidden = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Hidden audio"));
    s.track_mut(hidden).unwrap().hidden = true;
    let sample_rate = s.sample_rate.hz();
    let source = soundcraft_engine::io::add_source(
        &mut s,
        "Generated audio",
        craft_audio::AudioBuffer { sample_rate, channels: vec![vec![0.25; 4_000]] },
        None,
        FileFormat::Wav,
    );
    for (track, start, len) in [(audio, 1_000, 3_200), (hidden, 15_000, 3_600)] {
        let id = s.new_clip_id();
        ops::place_clip(&mut s, track, Clip::audio(id, "Generated", source, 0, start, len));
    }
    let id = s.new_clip_id();
    let mut sequence = soundcraft_midi::Sequence::default();
    sequence.notes.push(soundcraft_midi::Note { pitch: 60, velocity: 100, release_velocity: 64, muted: false, channel: 0, start: 0, length: 40 });
    ops::place_clip(&mut s, midi, Clip::midi(id, "Generated MIDI", 5_200, 2_450, sequence));
    let mut engine = soundcraft_engine::Engine::new(s);
    engine.execute("edit.tool", &json!({"tool": "selector"})).unwrap();
    engine.execute("edit.select", &json!({"tracks": [audio.0], "start": 1_000})).unwrap();
    let mut h = harness_with(engine);
    let before = h.state().engine.session_arc();
    let history = h.state().engine.undo_history().len();
    let tl = timeline(&h);
    let point = pos2(tl.min.x + 140.0, tl.min.y - 11.5);
    click(&mut h, point);
    assert_eq!(h.state().engine.session().edit.selected_tracks, [audio]);
    click(&mut h, point);
    h.step();

    let after = h.state().engine.session();
    assert_eq!(after.edit.selected_tracks, [audio, midi]);
    assert_eq!(after.edit.selection, Range::new(0, 7_650));
    assert_eq!(after.edit.timeline_selection, after.edit.selection);
    assert!(after.edit.selected_clips.is_empty());
    assert_eq!(after.tracks, before.tracks);
    assert_eq!(h.state().engine.undo_history().len(), history);
}

#[test]
fn keypad_nudge_shifts_only_the_selected_crossfade_and_stops_at_the_source_edge() {
    use soundcraft_model::{ChannelFormat, FileFormat};

    let mut s = Session::default();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Crossfade nudge"));
    let rate = s.sample_rate.hz();
    for (name, frames, gain, offset, start) in [("Outgoing", 1_250, 0.25, 0, 0), ("Incoming", 1_700, -0.5, 300, 1_000)] {
        let samples = (0..frames).map(|i| gain + i as f32 / 10_000.0).collect();
        let source = soundcraft_engine::io::add_source(
            &mut s,
            name,
            craft_audio::AudioBuffer { sample_rate: rate, channels: vec![samples] },
            None,
            FileFormat::Wav,
        );
        let id = s.new_clip_id();
        ops::place_clip(&mut s, track, Clip::audio(id, name, source, offset, start, 1_000));
    }
    s.edit.nudge = GridValue::Samples(50);
    s.edit.link_timeline_edit = false;
    s.edit.timeline_selection = Range::new(20, 50);
    let mut e = soundcraft_engine::Engine::new(s);
    e.execute("edit.fades_create", &json!({"tracks": [track.0], "start": 900, "end": 1_100, "shape": "s-curve"})).unwrap();
    e.execute("edit.select", &json!({"tracks": [track.0], "start": 900, "end": 1_100})).unwrap();
    let before = e.session_arc();
    let original = before.track(track).unwrap().clips();
    let render_range = Range::new(0, 2_000);
    let original_pcm = soundcraft_mix::render_clips(&before, track, render_range);
    let mut h = harness_with(e);
    for (key, by) in [(egui::Key::Plus, 50), (egui::Key::Minus, -50)] {
        let undo = h.state().engine.undo_history().len();
        h.key_press(key);
        h.run_steps(2);
        let e = &h.state().engine;
        let clips = e.session().track(track).unwrap().clips();
        let expected = Range::new(900 + by, 1_100 + by);
        assert_eq!(clips[0].range().intersect(&clips[1].range()), Some(expected));
        assert_eq!(clips[0].fade_out, original[0].fade_out);
        assert_eq!(clips[1].fade_in, original[1].fade_in);
        assert_eq!((clips[0].start, clips[1].end()), (0, 2_000));
        assert_eq!(clips[1].source_offset(), original[1].source_offset() + by);
        assert_eq!(e.session().edit.selection, expected);
        assert_eq!(e.session().edit.timeline_selection, before.edit.timeline_selection);
        let pcm = soundcraft_mix::render_clips(e.session(), track, render_range);
        assert_eq!(pcm[0][..800], original_pcm[0][..800]);
        assert_eq!(pcm[0][1_200..], original_pcm[0][1_200..]);
        assert_ne!(pcm[0][1_000], original_pcm[0][1_000]);
        assert_eq!(e.undo_history().len(), undo + 1);
        h.state_mut().run("edit.undo", json!({})).unwrap();
        assert_eq!(h.state().engine.session(), before.as_ref());
    }

    h.state_mut().run("view.nudge", json!({"value": {"samples": 500}})).unwrap();
    h.key_press(egui::Key::Plus);
    h.run_steps(2);
    let stopped = h.state().engine.session_arc();
    assert_eq!(stopped.edit.selection, Range::new(1_050, 1_250));
    let undo = h.state().engine.undo_history().len();
    h.key_press(egui::Key::Plus);
    h.run_steps(2);
    assert_eq!(h.state().engine.session(), stopped.as_ref());
    assert_eq!(h.state().engine.undo_history().len(), undo);
}

#[test]
fn nudge_range_shortcuts_move_only_the_edit_endpoints_by_the_nudge_value() {
    use soundcraft_model::{ChannelFormat, FileFormat};

    for linked in [false, true] {
        let mut s = Session::default();
        s.edit.link_timeline_edit = linked;
        s.edit.nudge = GridValue::Samples(32);
        s.edit.playhead = 24;
        let timeline = Range::new(600, 800);
        s.edit.timeline_selection = timeline;
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Selection nudge"));
        let sample_rate = s.sample_rate.hz();
        let source = soundcraft_engine::io::add_source(
            &mut s,
            "Generated audio",
            craft_audio::AudioBuffer { sample_rate, channels: vec![vec![0.25; 256]] },
            None,
            FileFormat::Wav,
        );
        let id = s.new_clip_id();
        ops::place_clip(&mut s, track, Clip::audio(id, "Material", source, 0, 128, 128));
        let mut engine = soundcraft_engine::Engine::new(s);
        engine.execute("edit.select", &json!({"tracks": [track.0], "start": 16, "end": 480})).unwrap();
        let mut h = harness_with(engine);
        let before = h.state().engine.session_arc();
        let history = h.state().engine.undo_history().len();
        let mods = egui::Modifiers::ALT | egui::Modifiers::SHIFT;
        for (key, start, end) in [(egui::Key::ArrowRight, 48, 512), (egui::Key::ArrowLeft, 16, 480), (egui::Key::ArrowLeft, 0, 464)] {
            h.key_press_modifiers(mods, key);
            h.step();
            let s = h.state().engine.session();
            let expected = Range::new(start, end);
            assert_eq!(s.edit.selection, expected);
            assert_eq!(s.edit.timeline_selection, if linked { expected } else { timeline });
            assert_eq!(s.edit.selected_tracks, [track]);
            assert_eq!(s.edit.playhead, before.edit.playhead);
            assert_eq!(s.tracks, before.tracks);
            assert_eq!(h.state().engine.undo_history().len(), history);
        }

        h.key_press(egui::Key::Equals);
        h.step();
        let s = h.state().engine.session();
        assert_eq!(s.edit.selection, Range::new(32, 496));
        assert_eq!(s.find_clip(id).unwrap().1.start, 160);
    }
}

#[test]
fn an_unlinked_ruler_range_can_be_drawn_and_slid_two_seconds_without_moving_the_edit() {
    let _palette = crate::theme::lock_test_palette();
    let mut engine = soundcraft_engine::demo::demo_engine();
    engine.execute("options.link_timeline_edit", &json!({"value": false})).unwrap();
    engine.execute("edit.tool", &json!({"tool": "selector"})).unwrap();
    let initial = engine.session_mut();
    initial.edit.rulers = vec!["min_secs".into()];
    initial.edit.main_counter = TimeFormat::MinSecs;
    initial.edit.timeline_selection = Range::point(0);
    initial.edit.zoom.scroll = 0;
    let second = initial.sample_rate.samples(1.0);
    initial.edit.zoom.samples_per_px = second as f64 / 100.0;
    let track = initial.tracks[0].id;
    engine.execute("edit.select", &json!({"tracks": [track], "start": 50, "end": 80})).unwrap();
    let mut h = harness_with(engine);
    let before = h.state().engine.session_arc();
    let undo_len = h.state().engine.undo_history().len();
    let tl = timeline(&h);
    let y = tl.min.y - 11.5;
    let point = |sample| pos2(x_of(&before, tl, sample), y);
    let initial_range = Range::new(second, second * 3);

    start_drag(&mut h, point(initial_range.end));
    h.drop_at(point(initial_range.start));
    h.step();
    assert_eq!(h.state().engine.session().edit.timeline_selection, initial_range);

    let middle = point(second * 2);
    start_drag(&mut h, middle);
    assert!(matches!(
        h.state().gesture,
        Some(Gesture::TimelineRange { original: Some(range), .. }) if range == initial_range
    ));
    h.drop_at(point(second * 4));
    h.step();

    let after = h.state().engine.session();
    let moved = Range::new(second * 3, second * 5);
    assert_eq!(after.edit.timeline_selection, moved);
    assert_eq!(after.edit.selection, before.edit.selection);
    assert_eq!(after.edit.selected_tracks, before.edit.selected_tracks);
    assert_eq!(after.edit.playhead, before.edit.playhead);
    assert_eq!(after.tracks, before.tracks);
    assert_eq!(h.state().engine.undo_history().len(), undo_len);
    let t = Tokens::current();
    assert!(h.output().shapes.iter().any(|shape| {
        matches!(&shape.shape, Shape::Rect(r) if r.fill == t.accent.gamma_multiply(0.24)
            && r.rect.min.x == point(moved.start).x
            && r.rect.max.x == point(moved.end).x && r.rect.y_range().contains(y))
    }));
}

#[test]
fn middle_dragging_a_timebase_ruler_pans_without_locating_or_changing_selections() {
    for (ruler, linked, tool) in [("min_secs", false, "selector"), ("timecode2", true, "zoom")] {
        let mut engine = soundcraft_engine::demo::demo_engine();
        engine.execute("options.link_timeline_edit", &json!({"value": linked})).unwrap();
        engine.execute("edit.tool", &json!({"tool": tool})).unwrap();
        engine.execute("transport.locate", &json!({"at": 52_000})).unwrap();
        engine.execute("edit.select", &json!({"start": 50_000, "end": 80_000})).unwrap();
        let s = engine.session_mut();
        if !linked {
            s.edit.timeline_selection = Range::new(130_000, 250_000);
        }
        s.edit.rulers = vec![ruler.into()];
        s.edit.zoom.scroll = 24_000;
        s.edit.zoom.samples_per_px = 480.0;
        let mut h = harness_with(engine);
        let before = h.state().engine.session_arc();
        let transport = h.state().engine.transport.position;
        let tl = timeline(&h);
        let from = pos2(tl.min.x + 300.0, tl.min.y - 11.5);
        let drag = |p, pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Middle, pressed, modifiers: egui::Modifiers::NONE };
        h.hover_at(from);
        h.event(drag(from, true));
        h.hover_at(from - vec2(25.0, 0.0));
        h.step();
        assert!(matches!(h.state().gesture, Some(Gesture::RulerPan { .. })), "{ruler}");
        assert_eq!(h.state().engine.session().edit.zoom.scroll, 36_000, "{ruler}");

        h.event(drag(from - vec2(200.0, 0.0), false));
        h.event(egui::Event::PointerGone);
        h.step();
        let after = h.state().engine.session();
        assert_eq!(after.edit.zoom.scroll, 120_000, "{ruler}");
        assert_eq!(sample_at(after, tl, tl.min.x) - sample_at(&before, tl, tl.min.x), 96_000);
        assert_eq!(after.edit.zoom.samples_per_px, before.edit.zoom.samples_per_px);
        assert_eq!(after.edit.selection, before.edit.selection);
        assert_eq!(after.edit.timeline_selection, before.edit.timeline_selection);
        assert_eq!(after.edit.playhead, before.edit.playhead);
        assert_eq!(h.state().engine.transport.position, transport);
        assert!(!h.state().engine.transport.playing);
        assert!(h.state().gesture.is_none());
    }
}

fn overview_bounds(h: &Harness<SoundApp>) -> Rect {
    let fill = Tokens::current().universe_bg;
    h.output()
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            Shape::Rect(r) if r.fill == fill && r.rect.width() > 800.0 => Some(r.rect),
            _ => None,
        })
        .expect("session overview")
}

#[test]
fn resizing_the_session_overview_trades_vertical_space_with_the_lanes_at_the_same_zoom() {
    let _palette = crate::theme::lock_test_palette();
    let mut h = harness(36);
    h.state_mut().ui.show_universe = true;
    h.state_mut().engine.execute("view.scroll", &json!({"to": 48_000})).unwrap();
    h.run_steps(3);
    let zoom = h.state().engine.session().edit.zoom;
    let undo = h.state().engine.undo_history().len();
    for dy in [72.0, -88.0] {
        let before = overview_bounds(&h);
        let lanes = timeline(&h);
        let edge = pos2(before.center().x, before.max.y - 3.0);
        h.hover_at(edge);
        h.step();
        assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::ResizeVertical);
        h.drag_at(edge);
        h.hover_at(edge + vec2(0.0, dy * 0.5));
        h.step();
        h.hover_at(edge + vec2(0.0, dy));
        h.step();
        h.drop_at(edge + vec2(0.0, dy));
        h.run_steps(2);

        let delta = overview_bounds(&h).height() - before.height();
        let after = timeline(&h);
        assert!((delta - dy).abs() <= 1.5, "overview height changed by {delta}, expected {dy}");
        assert!((after.height() - lanes.height() + delta).abs() <= 1.0);
        assert_eq!(after.x_range(), lanes.x_range());
        assert_eq!(h.state().engine.session().edit.zoom, zoom);
        assert_eq!(h.state().engine.undo_history().len(), undo);
    }
}

#[test]
fn clicking_a_lower_overview_row_scrolls_the_tracks_without_panning_time() {
    let _palette = crate::theme::lock_test_palette();
    let mut h = harness(80);
    let app = h.state_mut();
    app.ui.show_universe = true;
    app.engine.session_mut().tracks[4].hidden = true;
    app.engine.session_mut().edit.zoom.samples_per_px = 120.0;
    app.engine.execute("view.scroll", &json!({"to": 48_000})).unwrap();
    h.run_steps(3);
    let before = h.state().engine.session_arc();
    let position = h.state().engine.transport.position;
    let index = 66;
    let view = timeline(&h);
    let full_row = row(&h, index);
    assert!(full_row.top() > view.bottom());
    let overview = overview_bounds(&h).shrink2(vec2(8.0, 4.0));
    let y = (full_row.center().y - view.min.y) / h.state().edit_layout.content_h;
    let p = pos2(overview.min.x + overview.width() * 0.8, overview.min.y + overview.height() * y);
    click(&mut h, p);
    h.step();

    assert!(timeline(&h).y_range().contains(row(&h, index).center().y));
    assert!(h.state().edit_layout.scroll_y > 0.0);
    let edit = &h.state().engine.session().edit;
    assert_eq!(edit.zoom, before.edit.zoom);
    assert_eq!(edit.selection, before.edit.selection);
    assert_eq!(edit.timeline_selection, before.edit.timeline_selection);
    assert_eq!(h.state().engine.transport.position, position);

    let scroll_y = h.state().edit_layout.scroll_y;
    click(&mut h, p);
    assert_eq!(h.state().edit_layout.scroll_y, scroll_y);
    assert!(h.state().engine.session().edit.zoom.scroll > before.edit.zoom.scroll);
}

#[test]
fn zooming_from_a_timebase_ruler_anchors_the_click_and_fits_the_drag() {
    for ruler in ["samples", "timecode2"] {
        let mut engine = soundcraft_engine::demo::demo_engine();
        engine.session_mut().edit.rulers = vec![ruler.into()];
        engine.execute("edit.tool", &json!({"tool": "zoom"})).unwrap();
        engine.execute("edit.select", &json!({"start": 96_000})).unwrap();
        let mut h = harness_with(engine);
        let tl = timeline(&h);
        let ruler_y = tl.min.y - 11.5;
        let anchor = pos2(tl.min.x + 180.0, ruler_y);
        let from = anchor + vec2(90.0, 0.0);
        let to = anchor - vec2(110.0, 0.0);
        let before = h.state().engine.session_arc();
        let at = sample_at(&before, tl, anchor.x);

        click(&mut h, anchor);

        let clicked = h.state().engine.session_arc();
        assert!(clicked.edit.zoom.samples_per_px < before.edit.zoom.samples_per_px, "{ruler}");
        assert!((sample_at(&clicked, tl, anchor.x) - at).abs() <= 1);
        assert_eq!(clicked.edit.selection, before.edit.selection);
        assert_eq!(clicked.edit.playhead, before.edit.playhead);
        let expected = Range::new(sample_at(&clicked, tl, from.x), sample_at(&clicked, tl, to.x));

        h.hover_at(from);
        h.drag_at(from);
        h.hover_at(to);
        h.step();
        assert!(matches!(h.state().gesture, Some(Gesture::ZoomBox { .. })), "{ruler}");
        assert_eq!(h.state().engine.session().edit.zoom, clicked.edit.zoom);
        h.drop_at(to);
        h.run_steps(2);

        let s = h.state().engine.session();
        assert!((sample_at(s, tl, tl.min.x) - expected.start).abs() <= 1);
        assert!((sample_at(s, tl, tl.max.x) - expected.end).abs() <= 1);
        assert_eq!(s.edit.selection, before.edit.selection);
        assert_eq!(s.edit.playhead, before.edit.playhead);
    }
}

#[test]
fn one_shot_zoom_fits_the_range_and_the_next_drag_trims_the_clip() {
    use soundcraft_model::{ChannelFormat, FileFormat};
    let mut session = soundcraft_model::Session::default();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Zoom fixture"));
    let pcm = craft_audio::AudioBuffer { sample_rate: session.sample_rate.hz(), channels: vec![vec![0.25; 75_000]] };
    let source = soundcraft_engine::io::add_source(&mut session, "Zoom fixture", pcm, None, FileFormat::Wav);
    let id = session.new_clip_id();
    let original = Clip::audio(id, "Zoom fixture", source, 0, 12_000, 50_000);
    ops::place_clip(&mut session, track, original.clone());
    let mut engine = soundcraft_engine::Engine::new(session);
    engine.execute("edit.tool", &json!({"tool": "trim"})).unwrap();
    engine.execute("edit.mode", &json!({"mode": "slip"})).unwrap();
    engine.execute("view.zoom_set", &json!({"samples_per_px": 80})).unwrap();
    let mut h = harness_with(engine);
    let undo = h.state().engine.undo_history().len();
    crate::menus::invoke_menu(h.state_mut(), "view.zoom_once", "View > Zoom Once");
    assert!(h.state().edit_layout.zoom_once);
    let tl = timeline(&h);
    let y = row(&h, 0).center().y;
    let before = h.state().engine.session_arc();
    drag(&mut h, pos2(x_of(&before, tl, 8_000), y), pos2(x_of(&before, tl, 68_000), y));
    h.run_steps(2);

    let after = h.state().engine.session_arc();
    assert!(!h.state().edit_layout.zoom_once);
    assert_eq!(after.edit.tool, soundcraft_model::Tool::Trim);
    assert_eq!(after.find_clip(id).unwrap().1, &original);
    assert_eq!(h.state().engine.undo_history().len(), undo);
    let tl = timeline(&h);
    assert!((sample_at(&after, tl, tl.left()) - 8_000).abs() <= 1);
    assert!((sample_at(&after, tl, tl.right()) - 68_000).abs() <= 1);

    let y = row(&h, 0).center().y;
    drag(&mut h, pos2(x_of(&after, tl, original.end()) - 2.0, y), pos2(x_of(&after, tl, 50_000), y));
    h.run_steps(2);
    let edited = h.state().engine.session();
    assert_eq!(edited.edit.zoom, after.edit.zoom);
    let clip = edited.find_clip(id).unwrap().1;
    assert_eq!(clip.start, original.start);
    assert!((clip.end() - 50_000).abs() <= 1);
    assert_eq!(h.state().engine.undo_history().len(), undo + 1);
}

#[test]
fn shift_drag_zooms_continuously_around_the_origin_or_changes_only_the_waveform_scale() {
    let mut h = harness(1);
    h.state_mut().run("edit.tool", json!({"tool": "zoom"})).unwrap();
    h.state_mut().run("view.zoom_set", json!({"samples_per_px": 80})).unwrap();
    h.state_mut().run("view.scroll", json!({"to": 48_000})).unwrap();
    h.run_steps(2);
    let tl = timeline(&h);
    let origin = pos2(tl.left() + 240.0, row(&h, 0).center().y);
    let before = h.state().engine.session_arc();
    let anchor = sample_at(&before, tl, origin.x);
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::SHIFT));
    start_drag(&mut h, origin);
    h.hover_at(origin + vec2(120.0, 0.0));
    h.step();
    let horizontal = h.state().engine.session_arc();
    assert!(horizontal.edit.zoom.samples_per_px < before.edit.zoom.samples_per_px);
    assert!((sample_at(&horizontal, tl, origin.x) - anchor).abs() <= 1);
    assert_eq!(horizontal.edit.zoom.waveform_zoom, before.edit.zoom.waveform_zoom);
    h.hover_at(origin + vec2(180.0, 0.0));
    h.step();
    let further = h.state().engine.session_arc();
    assert!(further.edit.zoom.samples_per_px < horizontal.edit.zoom.samples_per_px);
    assert!((sample_at(&further, tl, origin.x) - anchor).abs() <= 1);
    h.drop_at(origin + vec2(180.0, 0.0));
    h.run_steps(2);
    assert_eq!(h.state().engine.session().edit.zoom, further.edit.zoom);

    h.hover_at(origin);
    h.drag_at(origin);
    h.hover_at(origin - vec2(0.0, 25.0));
    h.step();
    h.hover_at(origin - vec2(3.0, 80.0));
    h.step();
    let vertical = h.state().engine.session_arc();
    assert!(vertical.edit.zoom.waveform_zoom > further.edit.zoom.waveform_zoom);
    assert_eq!(vertical.edit.zoom.samples_per_px, further.edit.zoom.samples_per_px);
    assert_eq!(vertical.edit.zoom.scroll, further.edit.zoom.scroll);
    assert_eq!(vertical.edit.selection, before.edit.selection);
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert_eq!(h.state().engine.session().edit.zoom, further.edit.zoom);
    h.drop_at(origin);
    h.step();
}

#[test]
fn short_track_name_is_centered_and_long_name_is_left_aligned() {
    let mut h = harness(2);
    let s = h.state().engine.session_arc();
    let first = s.tracks[0].id.0;
    let second = s.tracks[1].id.0;
    h.state_mut().run("track.rename", json!({"track": first, "name": "Vocal"})).unwrap();
    h.state_mut().run("track.rename", json!({"track": second, "name": "A Very Long Track Name That Exceeds Header Width"})).unwrap();
    h.step();

    let r0 = row(&h, 0);
    let r1 = row(&h, 1);

    let first_text = h.output().shapes.iter().find_map(|s| match &s.shape {
        Shape::Text(t) if t.galley.text() == "Vocal" && s.clip_rect.intersects(r0) => Some((t.pos, t.galley.size())),
        _ => None,
    });
    let long_text = h.output().shapes.iter().find_map(|s| match &s.shape {
        Shape::Text(t) if t.galley.text() == "A Very Long Track Name That Exceeds Header Width" && s.clip_rect.intersects(r1) => Some(t.pos),
        _ => None,
    });

    let (first_pos, first_size) = first_text.expect("short track name should be rendered in edit header");
    let long_pos = long_text.expect("long track name should be rendered in edit header");

    assert_eq!(long_pos.x, r1.min.x + 17.5);
    let first_center_x = first_pos.x + first_size.x * 0.5;
    assert!((first_center_x - (r0.min.x + 64.5)).abs() <= 0.1, "short name should be centered (center was at {first_center_x})");
}

#[test]
fn automation_selector_marks_only_lanes_with_breakpoints() {
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
    app.run("track.new", serde_json::json!({"format": "mono"})).unwrap();
    let id = app.engine.session().tracks[0].id;
    app.run("automation.set_point", serde_json::json!({"track": id.0, "param": "volume", "at": 1, "value": -12.0})).unwrap();
    let mut h = Harness::new_ui_state(
        move |ui, app: &mut SoundApp| {
            let track = app.engine.session().track(id).unwrap().clone();
            super::tracks::view_menu(app, ui, &track);
        },
        app,
    );
    h.run();
    assert!(h.query_by_label("volume • Contains automation").is_some());
    assert!(h.query_by_label("pan").is_some());
    assert!(h.query_by_label("pan • Contains automation").is_none());
    h.state_mut().run("automation.clear", serde_json::json!({"track": id.0, "param": "volume"})).unwrap();
    h.run();
    assert!(h.query_by_label("volume").is_some());
    assert!(h.query_by_label("volume • Contains automation").is_none());
}

#[test]
fn marker_lane_tint_starts_and_stops_at_its_own_visible_markers() {
    let _palette = crate::theme::lock_test_palette();
    let colors = [[173, 91, 125], [68, 156, 111], [38, 101, 196], [187, 131, 46]];
    let mut engine = soundcraft_engine::Engine::default();
    for (index, (at, lane)) in [(30_000, 1), (180_000, 1), (540_000, 1), (130_000, 2)].into_iter().enumerate() {
        let added = engine.execute("markers.add", &json!({"at": at, "ruler": lane, "name": format!("Point {index}")})).unwrap();
        engine.execute("markers.edit", &json!({"number": added["number"], "color": colors[index]})).unwrap();
    }
    let mut app = SoundApp::new(engine, None, crate::Services::default());
    let zoom = &mut app.engine.session_mut().edit.zoom;
    zoom.scroll = 80_000;
    zoom.samples_per_px = 1_000.0;
    let timeline = Rect::from_min_max(pos2(100.0, 100.0), pos2(900.0, 500.0));
    let area = Rect::from_min_max(Pos2::ZERO, pos2(900.0, 100.0));
    let rulers = ["min_secs".to_string(), "markers".to_string(), "markers2".to_string(), "chords".to_string()];
    let context = egui::Context::default();
    crate::fonts::install(&context, true);
    for on in [false, true, false] {
        app.run("view.marker_ruler_lane_color", json!({"value": on})).unwrap();
        let mut output = context.run_ui(egui::RawInput::default(), |ui| draw_rulers(&mut app, ui, area, timeline, &rulers));
        output.textures_delta.clear();
        for (color, (left, right, line)) in colors.into_iter().zip([(100.0, 200.0, 1), (200.0, 560.0, 1), (560.0, 900.0, 1), (150.0, 900.0, 2)]) {
            let top = 3.0 + line as f32 * RULER_H;
            let want = Rect::from_min_max(pos2(left, top), pos2(right, top + RULER_H));
            let color = rgb(color).gamma_multiply(0.26);
            let matching: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    Shape::Rect(rect) if rect.fill == color => Some(rect.rect),
                    _ => None,
                })
                .collect();
            assert_eq!(matching, if on { vec![want] } else { vec![] });
        }
    }
}

#[test]
fn volume_composite_view_exposes_three_read_only_levels() {
    use egui_kittest::kittest::NodeT;
    use soundcraft_model::{VOLUME_COMPOSITE_VIEW, VOLUME_TRIM_PARAM_ID};

    let mut engine = soundcraft_engine::demo::demo_engine();
    let track = engine.session().track_by_name("Kick").unwrap().id;
    for (param, at, db) in [("volume", 0, -12.0), ("volume", 2400, -18.0), (VOLUME_TRIM_PARAM_ID, 0, 6.0), (VOLUME_TRIM_PARAM_ID, 1200, -6.0)] {
        engine.execute("automation.set_point", &json!({"track": track, "param": param, "at": at, "value": db})).unwrap();
    }
    engine.execute("edit.select", &json!({"track": track, "start": 0, "end": 0})).unwrap();
    let original = engine.session().track(track).unwrap().automation.clone();
    let mut h = harness_with(engine);
    h.get_by_role_and_label(Role::ComboBox, "Track view for Kick").click();
    h.run_steps(2);
    h.get_by_label("Volume Composite").click();
    h.run_steps(2);

    let current = h.state().engine.session().track(track).unwrap();
    assert_eq!(current.view, VOLUME_COMPOSITE_VIEW);
    assert_eq!(current.automation, original);
    let graph = h.get_by_role_and_label(Role::Group, "Volume Composite for Kick");
    assert_eq!(graph.value().as_deref(), Some("Base -12.0 dB · Trim 6.0 dB · Effective -6.0 dB"));
    assert!(graph.accesskit_node().is_read_only());

    let queried = h.state_mut().run("automation.volume_composite", json!({"track": track, "at": 1200})).unwrap();
    let values = &queried["tracks"][0];
    assert_eq!(values["base_db"], -15.0);
    assert_eq!(values["trim_db"], -6.0);
    assert_eq!(values["effective_db"], -21.0);

    h.state_mut().run("edit.tool", json!({"tool": "pencil"})).unwrap();
    h.get_by_role_and_label(Role::Group, "Volume Composite for Kick").click();
    h.run_steps(2);
    assert_eq!(h.state().engine.session().track(track).unwrap().automation, original);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn dropping_a_trimmed_gain_adjusted_clip_feeds_an_actual_clap_sample_input() {
    use soundcraft_midi::{Note, Sequence};
    use soundcraft_model::{ChannelFormat, Route, SourceAudio, SourceId};

    let _palette = crate::theme::lock_test_palette();
    crate::clap_test_fixture::fixture_dir();
    let mut s = Session::default();
    s.edit.tool = Tool::Grabber;
    s.edit.edit_mode = EditMode::Slip;
    s.edit.delay_compensation = false;
    s.edit.zoom.samples_per_px = 28.0;
    let source_track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Edited Clip"));
    let target = s.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Sample Device"));
    let source = SourceId(79);
    let mut samples = vec![0.8; 12_000];
    samples[2_000..8_000].fill(0.5);
    s.pool.insert(source, Arc::new(SourceAudio::new(craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![samples] })));
    let mut clip = Clip::audio(s.new_clip_id(), "Generated edited clip", source, 2_000, 1500, 6000);
    clip.gain_db = -6.0;
    let from = s.track_mut(source_track).unwrap();
    from.mixer.output = Route::None;
    from.playlist_mut().unwrap().clips.push(clip.clone());
    let note = Note { pitch: 60, velocity: 127, release_velocity: 0, muted: false, channel: 0, start: 0, length: soundcraft_time::TICKS_PER_QUARTER };
    let midi = Clip::midi(s.new_clip_id(), "Generated note", 0, 24_000, Sequence { notes: vec![note], ..Default::default() });
    s.track_mut(target).unwrap().playlist_mut().unwrap().clips.push(midi);
    let mut engine = soundcraft_engine::Engine::new(s);
    engine.execute("mix.instrument", &json!({"track": target, "plugin": "clap:org.soundcraft.test.sample-input"})).unwrap();
    let render = |s: &Session| soundcraft_mix::render_range(s, Range::new(0, 8000), 128);
    assert!(render(engine.session()).iter().flatten().all(|sample| *sample == 0.0));

    let mut h = harness_with(engine);
    h.state_mut().ui.plugin_windows.push((target, soundcraft_mix::INSTRUMENT_SLOT));
    h.run_steps(5);
    let tl = timeline(&h);
    let track = h.state().engine.session().track(source_track).unwrap();
    let lane = lane_rect(track, row(&h, 0), tl);
    let start = pos2(x_of(h.state().engine.session(), tl, clip.start + 3000), lane.min.y + lane.height() * 0.75);
    let drop = h.state().clip_sample_drop_targets.iter().find(|(_, _, track)| *track == target).unwrap().0.center();
    start_drag(&mut h, start);
    h.hover_at(drop);
    h.step();
    h.drop_at(drop);
    h.step();
    h.run_steps(3);
    let s = h.state().engine.session();
    assert_eq!(s.find_clip(clip.id).unwrap().1, &clip);
    let installed = s.track(target).unwrap().instrument.as_ref().unwrap().sample.unwrap_or_else(|| panic!("{}", h.state().ui.status));
    assert_eq!(s.pool.get(installed).unwrap().buffer.frames(), 6000);
    let audio = render(s);
    let expected = 0.5 * soundcraft_dsp::db_to_gain(-6.0);
    assert!((audio[0][2000] - expected).abs() < 1e-5);
    assert!((audio[1][5990] - expected).abs() < 1e-5);
    assert!(audio[0][6_100..].iter().all(|sample| sample.abs() < 1e-6));
    h.state_mut().run("edit.undo", json!({})).unwrap();
    let s = h.state().engine.session();
    assert!(render(s).iter().flatten().all(|sample| *sample == 0.0));
    assert_eq!(s.find_clip(clip.id).unwrap().1, &clip);
}

#[test]
fn unlinked_header_selection_controls_track_height_while_the_edit_range_cuts_another_track() {
    use soundcraft_model::{FileFormat, TrackHeight};
    let mut engine = soundcraft_engine::Engine::default();
    engine.execute("track.new", &json!({"count": 2, "format":"mono"})).unwrap();
    engine.execute("edit.tool", &json!({"tool":"selector"})).unwrap();
    engine.execute("edit.mode", &json!({"mode":"slip"})).unwrap();
    let session = engine.session_mut();
    session.edit.zoom.samples_per_px = 40.0;
    let ids: Vec<_> = session.tracks.iter().map(|track| track.id).collect();
    let source = soundcraft_engine::io::add_source(
        session,
        "Selection fixture",
        craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.125; 32_000]] },
        None,
        FileFormat::Wav,
    );
    for track in &ids {
        let clip = Clip::audio(session.new_clip_id(), "Selection fixture", source, 0, 0, 32_000);
        session.track_mut(*track).unwrap().playlist_mut().unwrap().clips.push(clip);
    }
    let original_height = session.track(ids[1]).unwrap().height;
    let mut h = harness_with(engine);
    let heading = row(&h, 0).min + vec2(60.0, 10.0);
    click(&mut h, heading);
    assert_eq!(h.state().engine.header_tracks(), ids[..1]);
    h.state_mut().run("options.link_track_edit", json!({"value":false})).unwrap();
    h.run_steps(2);
    let begin = lane_point(&h, 1);
    drag(&mut h, begin, begin + vec2(160.0, 0.0));
    let selected = h.state().engine.session().edit.selection;
    assert!(selected.start > 0 && selected.end < 32_000 && !selected.is_empty());
    assert_eq!(h.state().engine.target_tracks(), ids[1..]);
    assert_eq!(h.state().engine.header_tracks(), ids[..1]);
    h.state_mut().run("track.height", json!({"height":"jumbo"})).unwrap();
    let session = h.state().engine.session();
    assert_eq!(session.track(ids[0]).unwrap().height, TrackHeight::Jumbo);
    assert_eq!(session.track(ids[1]).unwrap().height, original_height);
    h.state_mut().run("edit.clear", json!({})).unwrap();
    let session = h.state().engine.session();
    assert_eq!(session.track(ids[0]).unwrap().clips().len(), 1);
    let clips = session.track(ids[1]).unwrap().clips();
    assert_eq!(clips.len(), 2);
    assert_eq!((clips[0].end(), clips[1].start), (selected.start, selected.end));
    let (bytes, _) = soundcraft_engine::io::session_bundle(session).unwrap();
    let mut reopened = soundcraft_engine::Engine::default();
    soundcraft_engine::io::open_session_bytes(&mut reopened, "Unlinked Header Selection.scraftz", &bytes).unwrap();
    assert_eq!(reopened.header_tracks(), ids[..1]);
    assert_eq!(reopened.target_tracks(), ids[1..]);
    reopened.execute("options.link_track_edit", &json!({"value":true})).unwrap();
    assert_eq!(reopened.header_tracks(), ids[1..]);
}

#[test]
fn edit_view_draws_separate_surround_depth_and_divergence_breakpoints() {
    use soundcraft_model::surround_automation::SurroundLane;

    let mut engine = soundcraft_engine::demo::demo_engine();
    engine.execute("setup.main_format", &json!({"format":"5.1"})).unwrap();
    engine.execute("edit.tool", &json!({"tool":"pencil"})).unwrap();
    let mut h = harness_with(engine);
    let kick = h.state().engine.session().track_by_name("Kick").unwrap().id;
    let edit = |h: &mut Harness<'_, SoundApp>, kind: SurroundLane, label: &str, x: f32| {
        h.get_by_role_and_label(Role::ComboBox, "Track view for Kick").click();
        h.run_steps(2);
        h.get_by_label(label).click();
        h.run_steps(2);
        let session = h.state().engine.session_arc();
        let track = session.track(kick).unwrap();
        assert_eq!(track.view, kind.id());
        let index = h.state().edit_layout.rows.iter().position(|(id, _)| *id == kick.0).unwrap();
        let lane = lane_rect(track, row(h, index), timeline(h));
        click(h, pos2(lane.min.x + x, lane.max.y - 4.0 - (lane.height() - 8.0) * 0.25));
        h.run_steps(2);
        let param = AutoParam::parse(kind.id()).unwrap();
        h.state().engine.session().track(kick).unwrap().lane(&param).unwrap().points.clone()
    };
    let first = edit(&mut h, SurroundLane::FrontBack, "Surround Front–Back", 100.0);
    let other = edit(&mut h, SurroundLane::Divergence, "Surround Divergence", 150.0);
    assert_eq!(first.len(), 1);
    assert_eq!(other.len(), 1);
    assert!((first[0].value + 0.5).abs() < 0.01);
    assert!((other[0].value - 0.25).abs() < 0.01);
    let depth = AutoParam::parse(SurroundLane::FrontBack.id()).unwrap();
    assert_eq!(h.state().engine.session().track(kick).unwrap().lane(&depth).unwrap().points, first);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn pinning_from_the_track_header_keeps_reference_visible_on_the_shared_timeline() {
    let mut engine = soundcraft_engine::Engine::default();
    let reference = engine.session_mut().add_track(TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some("Reference track"));
    for index in 0..30 {
        engine.session_mut().add_track(TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some(&format!("Scrolling track {index}")));
    }
    engine.execute("edit.mode", &json!({"mode": "slip"})).unwrap();
    engine.execute("edit.tool", &json!({"tool": "selector"})).unwrap();
    let mut h = harness_with(engine);
    h.get_by_role_and_label(Role::Button, "Track options for Reference track").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "Pin Track").click();
    h.run_steps(3);
    assert!(h.state().engine.session().track(reference).unwrap().pinned);

    let fixed = row(&h, 0);
    let first_ordinary = row(&h, 1);
    let timeline_before = timeline(&h);
    h.event(egui::Event::PointerMoved(timeline_before.center()));
    h.step();
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, -420.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(12);
    assert_eq!(row(&h, 0), fixed);
    assert!(row(&h, 1).top() < first_ordinary.top() - 150.0);
    assert_eq!(timeline(&h), timeline_before);
    assert!(h.query_by_role_and_label(Role::Button, "Track options for Reference track").is_some());

    let scrolling = h.state().edit_layout.scrolling_timeline();
    let x = timeline_before.left() + 165.0;
    click(&mut h, pos2(x, fixed.center().y));
    let position = h.state().engine.session().edit.selection.start;
    assert_eq!(h.state().engine.session().edit.selected_tracks, [reference]);
    click(&mut h, pos2(x, scrolling.center().y));
    assert_eq!(h.state().engine.session().edit.selection.start, position);
    assert!(!h.state().engine.session().edit.selected_tracks.contains(&reference));

    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-pinned-edit").unwrap();
    let path = dir.join("Pinned tracks.scraft");
    h.state_mut().run("session.save_as", json!({"path": path})).unwrap();
    let mut reopened = soundcraft_engine::Engine::default();
    reopened.execute("session.open", &json!({"path": path})).unwrap();
    let h = harness_with(reopened);
    assert_eq!(h.state().edit_layout.pinned_rows, 1);
    assert_eq!(row_ids(&h)[0], reference);
    assert_eq!(row(&h, 0).top(), timeline(&h).top());
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn pinning_a_group_keeps_member_lanes_visible_and_one_undo_restores_mixed_pins() {
    let mut engine = soundcraft_engine::Engine::default();
    let reference = engine.session_mut().add_track(TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some("Already pinned"));
    let ordinary = engine.session_mut().add_track(TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some("Outside the group"));
    for index in 0..26 {
        engine.session_mut().add_track(TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some(&format!("Scrolling {index}")));
    }
    let member = engine.session_mut().add_track(TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some("Far member"));
    engine.execute("track.pin", &json!({"track": reference, "value": true})).unwrap();
    engine.execute("track.group", &json!({"name": "Dialogue pair", "tracks": [reference, member]})).unwrap();

    let mut h = harness_with(engine);
    assert_eq!(h.state().edit_layout.pinned_rows, 1);
    h.get_by_label("Dialogue pair").click_secondary();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "Pin Group Tracks").click();
    h.run_steps(3);
    let pins = |app: &SoundApp| [reference, member, ordinary].map(|id| app.engine.session().track(id).unwrap().pinned);
    assert_eq!(pins(h.state()), [true, true, false]);
    assert_eq!(h.state().edit_layout.pinned_rows, 2);
    assert_eq!(row_ids(&h)[0..2], [reference, member]);
    let members = [row(&h, 0), row(&h, 1)];
    let before = row(&h, 2);
    h.event(egui::Event::PointerMoved(timeline(&h).center()));
    h.step();
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, -415.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(12);
    assert_eq!([row(&h, 0), row(&h, 1)], members);
    assert!(row(&h, 2).top() < before.top() - 150.0);
    assert!(h.query_by_label("Track options for Far member").is_some());
    assert!(h.state_mut().engine.undo());
    h.run_steps(3);
    assert_eq!(pins(h.state()), [true, false, false]);
    assert_eq!(h.state().edit_layout.pinned_rows, 1);
}

#[test]
fn keyboard_switch_focuses_operable_headers_in_both_edit_track_regions() {
    let mut engine = soundcraft_engine::Engine::default();
    let reference = engine.session_mut().add_track(TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some("Pinned reference"));
    engine.execute("track.pin", &json!({"track": reference, "value": true})).unwrap();
    engine.session_mut().add_track(TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some("First scrolling track"));
    for index in 0..22 {
        engine.session_mut().add_track(TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some(&format!("Scrolling track {index}")));
    }
    let mut h = harness_with(engine);
    let pinned = "Track options for Pinned reference";
    let y_delta = -((row(&h, 1).height() + 1.0) * 4.0 + 20.0);
    h.event(egui::Event::PointerMoved(timeline(&h).center()));
    h.step();
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, y_delta),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(20);
    let layout = &h.state().edit_layout;
    let scrollbar = layout.scroll_y;
    assert!(scrollbar > 150.0);
    let (id, _) = layout.rows.iter().skip(1).find(|(_, bounds)| bounds[1] >= layout.pinned_bottom).unwrap();
    let track = h.state().engine.session().track(TrackId(*id)).unwrap();
    let scrolling = format!("Track options for {}", track.name);
    let modifiers = egui::Modifiers { alt: true, shift: true, ..Default::default() };
    h.get_by_role_and_label(Role::Button, pinned).focus();
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::Button, pinned).is_focused());
    h.key_press_modifiers(modifiers, egui::Key::F6);
    h.run_steps(3);
    assert!(h.get_by_role_and_label(Role::Button, &scrolling).is_focused());
    h.key_press_modifiers(modifiers, egui::Key::F6);
    h.run_steps(3);
    assert!(h.get_by_role_and_label(Role::Button, pinned).is_focused());
    assert_eq!(h.state().edit_layout.scroll_y, scrollbar);
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
    assert!(h.query_by_role_and_label(Role::Button, "Unpin Track").is_some());
}

#[test]
fn pinned_area_preference_fits_or_holds_size_without_moving_ordinary_scroll() {
    let mut engine = soundcraft_engine::Engine::default();
    let short = engine.session_mut().add_track(TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some("Short reference"));
    let tall = engine.session_mut().add_track(TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some("Tall reference"));
    engine.execute("track.height", &json!({"track": short, "height": "small"})).unwrap();
    engine.execute("track.height", &json!({"track": tall, "height": "large"})).unwrap();
    for index in 0..34 {
        engine.session_mut().add_track(TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some(&format!("Scrolling lane {index}")));
    }
    let mut h = harness_with(engine);
    let pins = |h: &mut Harness<'_, SoundApp>, track, value| {
        h.state_mut().run("track.pin", json!({"track": track, "value": value})).unwrap();
        h.run_steps(3);
    };
    let height = |h: &Harness<'_, SoundApp>| h.state().edit_layout.pinned_bottom - timeline(h).top();
    pins(&mut h, short, true);
    h.event(egui::Event::PointerMoved(timeline(&h).center()));
    h.step();
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, -360.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(20);
    let scroll = h.state().edit_layout.scroll_y;
    assert!(scroll > 150.0);
    let short_height = height(&h);
    assert!(short_height > 0.0);
    pins(&mut h, tall, true);
    let both = height(&h);
    assert!(both > short_height);
    pins(&mut h, short, false);
    assert!(height(&h) > short_height && height(&h) < both);
    pins(&mut h, tall, false);
    assert_eq!(height(&h), 0.0);
    assert_eq!(h.state().edit_layout.scroll_y, scroll);
    pins(&mut h, short, true);
    assert_eq!(height(&h), short_height);

    h.state_mut().run("setup.preferences", json!({"value": true})).unwrap();
    h.run_steps(3);
    h.get_by_role_and_label(Role::TextInput, "Search").focus();
    h.run_steps(2);
    h.event(egui::Event::Text("Auto-Adjust Pinned Area".into()));
    h.run_steps(3);
    h.get_by_role_and_label(Role::CheckBox, "Auto-Adjust Pinned Area for Tracks").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "OK").click();
    h.run_steps(3);
    assert!(!h.state().ui.pinned_area_auto_fit);
    assert_eq!(h.state().ui.pinned_area_fixed_height, short_height);
    assert!(h.query_by_role_and_label(Role::Splitter, "Resize pinned track area").is_some());
    for (track, value) in [(tall, true), (short, false), (tall, false), (short, true)] {
        pins(&mut h, track, value);
        assert_eq!(height(&h), short_height);
        assert_eq!(h.state().edit_layout.scroll_y, scroll);
    }
    let saved: crate::UiState = serde_json::from_value(serde_json::to_value(&h.state().ui).unwrap()).unwrap();
    assert!(!saved.pinned_area_auto_fit);
    assert_eq!(saved.pinned_area_fixed_height, short_height);

    let before_drag = height(&h);
    let before_scroll = h.state().edit_layout.scroll_y;
    let split = h.get_by_role_and_label(Role::Splitter, "Resize pinned track area").rect().center();
    start_drag(&mut h, split);
    h.hover_at(split + vec2(0.0, 40.0));
    h.step();
    h.drop_at(split + vec2(0.0, 40.0));
    h.step();
    assert!(height(&h) > before_drag + 20.0, "dragging the splitter shows a different set of pinned tracks");
    assert_eq!(h.state().edit_layout.scroll_y, before_scroll, "the ordinary track scroll stays where it was");
    let row_lefts: Vec<f32> = h.state().edit_layout.rows.iter().map(|(_, row)| row[0]).collect();
    assert!(row_lefts.windows(2).all(|pair| pair[0] == pair[1]), "pinned and ordinary rows keep one horizontal timing origin");
}

#[test]
fn pinned_lane_height_follows_the_chosen_policy_and_unpinning_restores_the_track() {
    let mut engine = soundcraft_engine::Engine::default();
    let track = engine.session_mut().add_track(TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some("Custom height"));
    engine.execute("track.height", &json!({"track": track, "height": 77})).unwrap();
    engine.execute("view.layout_options", &json!({"pinned_height": "small"})).unwrap();
    let mut h = harness_with(engine);
    let height = |h: &Harness<'_, SoundApp>| h.state().edit_layout.pinned_bottom - timeline(h).top();
    h.state_mut().run("track.pin", json!({"track": track, "value": true})).unwrap();
    h.run_steps(3);
    assert!((height(&h) - (soundcraft_model::TrackHeight::Small.points() + 1.0)).abs() < 1.0, "the pinned lane uses the small policy");
    assert_eq!(h.state().engine.session().track(track).unwrap().height, soundcraft_model::TrackHeight::Custom(77));
    h.state_mut().run("track.pin", json!({"track": track, "value": false})).unwrap();
    h.run_steps(3);
    assert_eq!(height(&h), 0.0, "unpinning leaves no pinned lane");
    assert_eq!(
        h.state().engine.session().track(track).unwrap().height,
        soundcraft_model::TrackHeight::Custom(77),
        "unpinning keeps the track's own lane height"
    );
    h.state_mut().run("view.layout_options", json!({"pinned_height": "medium"})).unwrap();
    h.state_mut().run("track.pin", json!({"track": track, "value": true})).unwrap();
    h.run_steps(3);
    assert!((height(&h) - (soundcraft_model::TrackHeight::Medium.points() + 1.0)).abs() < 1.0, "the policy can change while pinned");
}

#[test]
fn source_clip_color_rule_recolors_automatic_clips_and_keeps_explicit_ones() {
    use soundcraft_model::{Clip, SourceId};
    let mut engine = soundcraft_engine::Engine::default();
    let track = engine.session_mut().add_track(TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some("Two sources"));
    engine.execute("view.layout_options", &json!({"clip_color_rule": "source"})).unwrap();
    let session = engine.session_mut();
    let [first, second, custom] = [0; 3].map(|_| session.new_clip_id());
    let mut clips = vec![
        Clip::audio(first, "First", SourceId(1), 0, 0, 8_000),
        Clip::audio(second, "Second", SourceId(2), 0, 8_000, 8_000),
        Clip::audio(custom, "Custom", SourceId(3), 0, 16_000, 8_000),
    ];
    clips[2].color = Some([1, 2, 3]);
    session.track_mut(track).unwrap().playlists[0].clips = clips;
    let h = harness_with(engine);
    let color = |source: usize| crate::theme::clip_colors(soundcraft_model::TRACK_COLORS[source], false).0;
    let drawn = |color: egui::Color32| h.output().shapes.iter().any(|shape| matches!(&shape.shape, Shape::Rect(rect) if rect.fill == color));
    assert!(drawn(color(1)), "the first source keeps its automatic source colour");
    assert!(drawn(color(2)), "the second source takes a different automatic colour");
    assert!(drawn(crate::theme::clip_colors([1, 2, 3], false).0), "an explicitly coloured clip keeps its override");
}

#[test]
fn wheel_scrolling_snaps_to_lane_boundaries_only_when_enabled() {
    let mut engine = soundcraft_engine::Engine::default();
    for (index, height) in ["large", "medium", "small"].into_iter().cycle().take(20).enumerate() {
        let id = engine.session_mut().add_track(TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some(&format!("Lane {index}")));
        engine.execute("track.height", &json!({"track": id, "height": height})).unwrap();
    }
    engine.execute("view.layout_options", &json!({"wheel_snap": true})).unwrap();
    let mut h = harness_with(engine);
    let wheel = |h: &mut Harness<'_, SoundApp>, dy: f32| {
        h.event(egui::Event::PointerMoved(timeline(h).center()));
        h.step();
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, dy),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(12);
    };
    wheel(&mut h, -360.0);
    let boundaries: Vec<f32> = {
        let s = h.state().engine.session();
        let heights: Vec<f32> = s.tracks.iter().map(|track| track.height.points() + 1.0).collect();
        (0..heights.len()).map(|index| heights[..index].iter().sum()).collect()
    };
    let scroll = h.state().edit_layout.scroll_y;
    assert!(boundaries.iter().any(|boundary| (boundary - scroll).abs() < 1.0), "{scroll} is not a lane boundary: {boundaries:?}");
    h.state_mut().run("view.layout_options", json!({"wheel_snap": false})).unwrap();
    h.run_steps(12);
    let before = h.state().edit_layout.scroll_y;
    wheel(&mut h, -7.3);
    let loose = h.state().edit_layout.scroll_y;
    assert!((loose - before - 7.3).abs() < 0.6, "ordinary scrolling keeps its exact offset instead of snapping: {before} -> {loose}");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn grouped_playlist_takes_keep_their_generation_when_a_track_joins_late() {
    use soundcraft_model::{ChannelFormat, FileFormat, Route, playlist_generation};
    let mut session = Session::default();
    let buses = ["Lead take", "Room take", "Late take"].map(|name| session.add_bus(name, ChannelFormat::Stereo));
    let [lead, room] = ["Lead", "Room"].map(|name| session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some(name)));
    for (id, bus) in [lead, room].into_iter().zip(buses) {
        session.track_mut(id).unwrap().mixer.output = Route::Bus(bus);
    }
    let mut engine = soundcraft_engine::Engine::new(session);
    let result = engine.execute("track.group", &json!({"tracks": [lead, room], "name": "Linked takes", "playlists": true})).unwrap();
    let group = result["group"].clone();
    let add_audio = |engine: &mut soundcraft_engine::Engine, id, amplitude| {
        let session = engine.session_mut();
        let data = craft_audio::AudioBuffer { sample_rate: session.sample_rate.hz(), channels: vec![vec![amplitude; 1024]; 2] };
        let source = soundcraft_engine::io::add_source(session, "Original authored take", data, None, FileFormat::Wav);
        let clip = Clip::audio(session.new_clip_id(), "Audio take", source, 0, 0, 1024);
        ops::place_clip(session, id, clip);
    };
    engine.execute("track.playlist_new", &json!({"track": lead})).unwrap();
    add_audio(&mut engine, lead, 0.25);
    add_audio(&mut engine, room, -0.375);
    engine.execute("track.playlist_new", &json!({"track": room, "at_top": true})).unwrap();
    add_audio(&mut engine, lead, -0.5);
    add_audio(&mut engine, room, 0.5);

    let late = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Late"));
    engine.session_mut().track_mut(late).unwrap().mixer.output = Route::Bus(buses[2]);
    engine.execute("track.playlist_new", &json!({"track": late, "at_top": true})).unwrap();
    add_audio(&mut engine, late, 0.75);
    engine.execute("track.group_modify", &json!({"group": group, "tracks": [lead, room, late]})).unwrap();
    let mut h = harness_with(engine);
    h.get_by_role_and_label(Role::ComboBox, "Playlists for Lead").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::Button, "New...").click();
    h.run_steps(3);
    let engine = &mut h.state_mut().engine;
    for (track, expected) in [(lead, "Lead.04"), (room, "Room.04"), (late, "Late.04")] {
        assert_eq!(engine.session().track(track).unwrap().playlist().unwrap().name, expected);
    }
    add_audio(engine, late, 0.625);
    let render = |session: &Session| buses.map(|bus| soundcraft_mix::render_bus(session, bus, Range::new(32, 64), 32)[0][0]);
    assert!((render(engine.session())[2] - 0.625).abs() < 1e-6);

    if h.query_by_label("Lead.02").is_none() {
        h.get_by_role_and_label(Role::ComboBox, "Playlists for Lead").click();
        h.run_steps(2);
    }
    h.get_by_label("Lead.02").click();
    h.run_steps(3);
    let session = h.state().engine.session();
    assert_eq!(render(session), [0.25, -0.375, 0.0]);
    let [a, b, missing] = [lead, room, late].map(|id| session.track(id).unwrap());
    let generation = playlist_generation::get(&session.edit, lead, a.active_playlist).unwrap();
    assert_eq!(generation.number, 2);
    assert_eq!(playlist_generation::get(&session.edit, room, b.active_playlist), Some(generation));
    assert_eq!(playlist_generation::get(&session.edit, late, missing.active_playlist), Some(generation));
    assert!(missing.clips().is_empty());
    assert_eq!(missing.playlists.len(), 4);

    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-group-takes").unwrap();
    let path = dir.join("Shared takes.scraft");
    h.state_mut().run("session.save_as", json!({"path": path})).unwrap();
    let mut reopened = soundcraft_engine::Engine::default();
    reopened.execute("session.open", &json!({"path": path})).unwrap();
    assert_eq!(render(reopened.session()), [0.25, -0.375, 0.0]);
    assert!(h.state_mut().engine.undo());
    let session = h.state().engine.session();
    assert_eq!(session.track(late).unwrap().playlists.len(), 3);
    assert!((render(session)[2] - 0.625).abs() < 1e-6);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn matching_alternate_takes_rank_eligible_clips_and_replace_only_the_nominated_edit() {
    use soundcraft_model::{ChannelFormat, FileFormat, Playlist, Route};
    let mut session = Session::default();
    session.edit.zoom.samples_per_px = 200.0;
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Vocal"));
    let bus = session.add_bus("Isolated vocal", ChannelFormat::Stereo);
    session.track_mut(track).unwrap().mixer.output = Route::Bus(bus);
    let original = soundcraft_engine::io::add_source(
        &mut session,
        "Original vocal",
        craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![-0.2; 48_000]; 2] },
        None,
        FileFormat::Wav,
    );
    let alternate = soundcraft_engine::io::add_source(
        &mut session,
        "Alternate vocal",
        craft_audio::AudioBuffer {
            sample_rate: 48_000,
            channels: vec![(0..48_000).map(|sample| 0.3 + sample as f32 / 48_000.0).collect::<Vec<_>>(); 2],
        },
        None,
        FileFormat::Wav,
    );
    let target = Clip::audio(session.new_clip_id(), "Edited word", original, 0, 36_000, 12_000);
    let target_id = target.id;
    ops::place_clip(&mut session, track, target.clone());
    let alternates: Vec<_> = [
        ("First take", "Low-rated take", 36_000, 12_000, 2),
        ("Second take", "Best matching take", 30_000, 25_000, 4),
        ("Third take", "Outside the edit", 50_000, 20_000, 5),
        ("Fourth take", "Partial overlap only", 38_000, 12_000, 5),
    ]
    .into_iter()
    .map(|(name, clip_name, start, length, rating)| {
        let mut clip = Clip::audio(session.new_clip_id(), clip_name, alternate, 128, start, length);
        clip.rating = rating;
        Playlist { name: name.into(), clips: vec![clip] }
    })
    .collect();
    session.track_mut(track).unwrap().playlists.extend(alternates.clone());
    let mut h = harness_with(soundcraft_engine::Engine::new(session));
    let render = |session: &Session| soundcraft_mix::render_bus(session, bus, Range::new(36_000, 36_128), 128)[0][64];
    assert!((render(h.state().engine.session()) + 0.2).abs() < 1e-6);
    let pos = pos2(x_of(h.state().engine.session(), timeline(&h), 42_000), row(&h, 0).center().y);
    h.hover_at(pos);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
    }
    h.run_steps(2);
    h.get_by_label("Matching Alternate Takes").click();
    h.run_steps(3);
    let best = h.get_by_label("Second take — Best matching take (rating 4/5)");
    let lower = h.get_by_label("First take — Low-rated take (rating 2/5)");
    assert!(best.rect().top() < lower.rect().top());
    assert!(h.query_all_by_label_contains("Outside the edit").count() == 0);
    assert!(h.query_all_by_label_contains("Partial overlap only").count() == 0);
    best.click();
    h.run_steps(3);
    let engine = &mut h.state_mut().engine;
    let session = engine.session();
    let owner = session.track(track).unwrap();
    assert_eq!(&owner.playlists[1..], &alternates);
    let replacement = &owner.clips()[0];
    assert_ne!(replacement.id, target_id);
    assert_eq!(replacement.range(), target.range());
    assert_eq!(replacement.source_offset(), 6_128);
    assert!((render(session) - (0.3 + 6_192.0 / 48_000.0)).abs() < 1e-6);
    assert!(engine.undo());
    assert_eq!(engine.session().track(track).unwrap().clips(), &[target]);
    assert!((render(engine.session()) + 0.2).abs() < 1e-6);
}

#[test]
fn track_context_menu_splits_and_expands_matching_takes() {
    use soundcraft_model::{ChannelFormat, Playlist, SourceId};

    let mut engine = soundcraft_engine::Engine::default();
    let track = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Dialogue"));
    let s = engine.session_mut();
    let active = Clip::audio(s.new_clip_id(), "Take", SourceId(1), 0, 1_000, 1_000);
    let active_id = active.id;
    s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(active);
    let mut alternate = Playlist::new("Take 2");
    alternate.clips.push(Clip::audio(s.new_clip_id(), "Take 2", SourceId(2), 250, 900, 1_400));
    s.track_mut(track).unwrap().playlists.push(alternate);
    let mut second = Playlist::new("Take 3");
    second.clips.push(Clip::audio(s.new_clip_id(), "Take 3", SourceId(3), 100, 900, 1_400));
    s.track_mut(track).unwrap().playlists.push(second);
    s.edit.selected_clips.push(active_id);
    s.edit.selection = soundcraft_time::Range::new(1_500, 1_500);
    let app = SoundApp::new(engine, None, crate::Services::default());
    let mut h = Harness::builder()
        .with_context_setup(|ctx| crate::fonts::install(ctx, true))
        .with_size(vec2(900.0, 500.0))
        .build_ui_state(|ui, app| super::tracks::track_context_menu(app, ui, track), app);
    h.run_steps(2);
    assert!(h.query_by_label("Eligible for TrackPunch").is_some(), "audio tracks expose the TrackPunch eligibility control");
    h.get_by_label("Eligible for TrackPunch").click();
    h.run_steps(2);
    assert!(h.state().engine.session().edit.flag(&format!("mix.trackpunch_eligible.{}", track.0)));
    h.get_by_label("Split Matching Takes").click();
    h.run_steps(2);
    let split = h.state().engine.session().track(track).unwrap();
    assert_eq!((split.playlists[0].clips.len(), split.playlists[1].clips.len(), split.playlists[2].clips.len()), (2, 2, 2));
    assert!(h.state_mut().engine.undo(), "the split is one undo step");
    h.run_steps(2);
    h.get_by_label("Expand Matching Takes").click();
    h.run_steps(2);
    let owner = h.state().engine.session().track(track).unwrap();
    assert_eq!(owner.playlists.len(), 5, "both matching takes expand into aligned playlists");
    assert_eq!(owner.playlists.last().unwrap().clips[0].range(), soundcraft_time::Range::new(900, 2_300));
}

#[test]
fn timeline_roll_markers_expose_both_sides_of_the_selection() {
    let mut engine = soundcraft_engine::Engine::default();
    {
        let edit = &mut engine.session_mut().edit;
        edit.selection = soundcraft_time::Range::new(24_000, 48_000);
        edit.pre_roll = 4_800;
        edit.post_roll = 7_200;
        edit.pre_post_roll = true;
    }
    let mut h = harness_with(engine);
    h.run_steps(4);
    assert!(h.query_by_label("Preroll marker").is_some(), "the timeline shows the preroll boundary");
    assert!(h.query_by_label("Postroll marker").is_some(), "the timeline shows the postroll boundary");
    let (s, tl) = (h.state().engine.session(), timeline(&h));
    let from = pos2(x_of(s, tl, 24_000 - 4_800), tl.min.y + 5.0);
    let to = pos2(x_of(s, tl, 24_000 - 9_600), tl.min.y + 5.0);
    drag(&mut h, from, to);
    h.run_steps(2);
    assert!(h.state().engine.session().edit.pre_roll > 4_800, "dragging the preroll marker lengthens the saved preroll");
}

#[test]
fn monitor_link_control_reads_and_writes_the_saved_link() {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use soundcraft_model::{ChannelFormat, TrackKind};

    let mut engine = soundcraft_engine::Engine::default();
    let track = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Linked"));
    engine.session_mut().edit.set_flag(&format!("monitor.link.{}", track.0), true);
    let app = SoundApp::new(engine, None, crate::Services::default());
    let mut h = Harness::builder()
        .with_context_setup(|ctx| crate::fonts::install(ctx, true))
        .with_size(vec2(700.0, 500.0))
        .build_ui_state(|ui, app: &mut SoundApp| super::tracks::track_context_menu(app, ui, track), app);
    h.run_steps(3);
    h.get_by_label("Monitor Levels").click();
    h.run_steps(2);
    h.get_by_role_and_label(egui::Role::CheckBox, "Link Playback and Record").click();
    h.run_steps(2);
    assert!(!h.state().engine.session().edit.flag(&format!("monitor.link.{}", track.0)), "the unchecked link is saved");
}

fn fixture_audio(
    engine: &mut soundcraft_engine::Engine,
    track: TrackId,
    name: &str,
    source: soundcraft_model::SourceId,
    channels: Vec<Vec<f32>>,
) -> ClipId {
    let frames = channels.first().map_or(0, Vec::len) as i64;
    let hz = engine.session().sample_rate.hz();
    let audio = soundcraft_model::SourceAudio::new(craft_audio::AudioBuffer { sample_rate: hz, channels });
    engine.session_mut().pool.insert(source, std::sync::Arc::new(audio));
    let id = engine.session_mut().new_clip_id();
    let clip = Clip::audio(id, name, source, 0, 100, frames);
    engine.session_mut().track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
    id
}

#[test]
fn a_grabber_drag_of_an_interior_selection_separates_and_moves_it_in_one_gesture() {
    use soundcraft_model::ChannelFormat;

    let mut engine = soundcraft_engine::Engine::default();
    let source_track = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Take"));
    let target = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Target"));
    let source = soundcraft_model::SourceId(91_001);
    let clip = fixture_audio(&mut engine, source_track, "Take", source, vec![(0..4_000).map(|i| i as f32 / 4_000.0).collect()]);
    engine.session_mut().edit.selected_tracks = vec![source_track];
    engine.session_mut().edit.selected_clips = vec![clip];
    engine.session_mut().edit.selection = Range::new(500, 1_500);
    engine.session_mut().edit.tool = soundcraft_model::Tool::Grabber;
    let mut h = harness_with(engine);
    let ids = row_ids(&h);
    let a = ids.iter().position(|id| *id == source_track).unwrap();
    let b = ids.iter().position(|id| *id == target).unwrap();
    let tl = timeline(&h);
    let lane_a = lane_rect(h.state().engine.session().track(source_track).unwrap(), row(&h, a), tl);
    let lane_b = lane_rect(h.state().engine.session().track(target).unwrap(), row(&h, b), tl);
    let from = pos2(x_of(h.state().engine.session(), tl, 900), lane_a.min.y + lane_a.height() * 0.6);
    let to = pos2(x_of(h.state().engine.session(), tl, 3_000), lane_b.center().y);
    drag(&mut h, from, to);
    h.run_steps(2);
    let s = h.state().engine.session();
    assert_eq!(s.track(source_track).unwrap().clips().len(), 2, "the interior leaves two fragments");
    assert_eq!(s.track(target).unwrap().clips().len(), 1, "the interior moved to the target");
    assert_eq!(s.track(target).unwrap().clips()[0].length, 1_000);
    assert!(h.state_mut().engine.undo());
    assert_eq!(h.state().engine.session().track(source_track).unwrap().clips().len(), 1);
    assert!(h.state().engine.session().track(target).unwrap().clips().is_empty());
}

#[test]
fn a_trim_grab_on_an_overlap_moves_both_boundaries_and_restores_them_together() {
    use soundcraft_model::ChannelFormat;

    let mut engine = soundcraft_engine::Engine::default();
    let track = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Crossfade"));
    let source = soundcraft_model::SourceId(91_002);
    let clip = fixture_audio(&mut engine, track, "First", source, vec![vec![0.2; 4_000]]);
    let second = engine.session_mut().new_clip_id();
    let first = engine.session().find_clip(clip).unwrap().1.clone();
    engine.session_mut().track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::audio(second, "Second", source, 600, 800, 600));
    engine.session_mut().track_mut(track).unwrap().playlist_mut().unwrap().sort();
    engine.session_mut().edit.selected_tracks = vec![track];
    engine.session_mut().edit.tool = soundcraft_model::Tool::Trim;
    engine.execute("view.zoom_set", &json!({"samples_per_px": 10.0})).unwrap();
    engine.execute("view.scroll", &json!({"to": 0})).unwrap();
    let mut h = harness_with(engine);
    let tl = timeline(&h);
    let lane = lane_rect(h.state().engine.session().track(track).unwrap(), row(&h, row_ids(&h).iter().position(|id| *id == track).unwrap()), tl);
    let press = pos2(x_of(h.state().engine.session(), tl, 800) + 2.0, lane.max.y - 8.0);
    quick_drag(&mut h, press, press - vec2(40.0, 0.0));
    h.run_steps(2);
    let s = h.state().engine.session();
    let after = s.find_clip(second).unwrap().1;
    let other = s.find_clip(clip).unwrap().1;
    assert!(after.start < 800, "the second clip's start moved");
    assert!(other.end() < first.end(), "the first clip's end moved with it");
    assert_eq!(other.end() - after.start, first.end() - 800, "the overlap width is unchanged");
    assert!(h.state_mut().engine.undo());
    let s = h.state().engine.session();
    assert_eq!(s.find_clip(second).unwrap().1.start, 800);
    assert_eq!(s.find_clip(clip).unwrap().1.end(), first.end());
}

#[test]
fn dragging_a_stereo_clip_onto_two_selected_mono_tracks_spreads_its_channels() {
    use soundcraft_model::ChannelFormat;

    let mut engine = soundcraft_engine::Engine::default();
    let source_track = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Stereo"));
    let left = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Left"));
    let right = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Right"));
    let source = soundcraft_model::SourceId(91_003);
    let clip = fixture_audio(&mut engine, source_track, "Stereo", source, vec![vec![0.2; 1_000], vec![-0.2; 1_000]]);
    engine.session_mut().edit.selected_tracks = vec![left, right];
    engine.session_mut().edit.tool = soundcraft_model::Tool::Grabber;
    let mut h = harness_with(engine);
    let ids = row_ids(&h);
    let a = ids.iter().position(|id| *id == source_track).unwrap();
    let b = ids.iter().position(|id| *id == left).unwrap();
    let tl = timeline(&h);
    let lane_a = lane_rect(h.state().engine.session().track(source_track).unwrap(), row(&h, a), tl);
    let lane_b = lane_rect(h.state().engine.session().track(left).unwrap(), row(&h, b), tl);
    let from = pos2(x_of(h.state().engine.session(), tl, 500), lane_a.center().y);
    let to = pos2(x_of(h.state().engine.session(), tl, 500), lane_b.center().y);
    drag(&mut h, from, to);
    h.run_steps(2);
    let s = h.state().engine.session();
    assert!(s.track(source_track).unwrap().clips().is_empty(), "the stereo clip left its old track");
    assert_eq!(s.track(left).unwrap().clips()[0].length, 1_000);
    assert_eq!(s.track(right).unwrap().clips()[0].length, 1_000);
    assert_eq!(
        s.track(left).unwrap().clips()[0].source(),
        s.track(right).unwrap().clips()[0].source().map(|_| s.track(left).unwrap().clips()[0].source().unwrap()).or(None)
    );
    assert!(s.find_clip(clip).is_none());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn dropping_a_clip_list_file_inside_the_edit_selection_fits_it_to_both_boundaries() {
    use soundcraft_model::ChannelFormat;

    struct Fixture(std::path::PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let file = Fixture(std::env::temp_dir().join(format!("sc-fit-drop-{}.wav", std::process::id())));
    let mut bytes = craft_audio::wav_float_header(48_000, 1, 96_000).unwrap();
    bytes.extend((0..96_000).flat_map(|i| ((i as f32 * 0.06).sin() * 0.4).to_le_bytes()));
    std::fs::write(&file.0, bytes).unwrap();

    let mut engine = soundcraft_engine::Engine::default();
    let target = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Fit target"));
    let imported =
        engine.execute("file.import_audio", &json!({"path": file.0, "new_tracks": true})).unwrap_or_else(|error| panic!("import fixture: {error}"));
    let source_id = imported["imported"][0]["source"].as_u64().unwrap();
    let name = engine.session().source(soundcraft_model::SourceId(source_id)).unwrap().name.clone();
    let selection = Range::new(240_000, 384_000);
    engine.session_mut().edit.selected_tracks = vec![target];
    engine.session_mut().edit.selection = selection;
    engine.session_mut().edit.timeline_selection = selection;
    engine.execute("view.zoom_set", &json!({"samples_per_px": 100.0})).unwrap();
    engine.execute("view.scroll", &json!({"to": selection.start})).unwrap();
    let mut h = harness_with(engine);
    h.state_mut().ui.show_clip_list = true;
    h.run_steps(3);
    let from = h.get_by_role_and_label(Role::Button, &format!("Whole file {name} (1ch)")).rect().center();
    let index = row_ids(&h).iter().position(|id| *id == target).unwrap();
    let tl = timeline(&h);
    let lane = lane_rect(h.state().engine.session().track(target).unwrap(), row(&h, index), tl);
    let to = pos2(x_of(h.state().engine.session(), tl, selection.start + 20_000), lane.center().y);
    drag(&mut h, from, to);
    h.run_steps(2);
    let s = h.state().engine.session();
    let [clip] = s.track(target).unwrap().clips() else { panic!("expected one fitted clip") };
    assert_eq!((clip.start, clip.end()), (selection.start, selection.end));
    assert_ne!(clip.source().unwrap().0, source_id);
    assert!(h.state_mut().engine.undo());
    assert!(h.state().engine.session().track(target).unwrap().clips().is_empty());
}

#[test]
fn sample_zoom_pencil_repairs_the_clicked_source_sample() {
    use soundcraft_model::{ChannelFormat, Clip, SourceAudio, SourceId, TrackKind};
    use std::sync::Arc;

    let mut session = Session::default();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Repair"));
    let source = SourceId(901);
    let mut pcm = vec![0.0; 1_000];
    pcm[500] = 1.0;
    session.pool.insert(source, Arc::new(SourceAudio::new(craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![pcm] })));
    let clip = Clip::audio(session.new_clip_id(), "Repair", source, 0, 0, 1_000);
    let clip_id = clip.id;
    session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
    session.edit.zoom.samples_per_px = 0.25;
    session.edit.zoom.scroll = 400;
    session.edit.tool = Tool::Pencil;
    let mut h = harness_with(soundcraft_engine::Engine::new(session));
    let (s, tl) = (h.state().engine.session(), timeline(&h));
    let point = pos2(x_of(s, tl, 500), row(&h, 0).min.y + 10.0);
    h.hover_at(point);
    h.drag_at(point);
    h.step();
    h.drop_at(point);
    h.step();
    let repairs = soundcraft_model::clip_repair::repairs(&h.state().engine.session().edit, clip_id);
    assert_eq!(repairs.len(), 1, "the pencil repairs the sample under the pointer: {repairs:?}");
    assert!((repairs[0].sample - 500).abs() <= 2, "the repaired frame is under the pointer: {repairs:?}");
}

#[test]
fn dragging_two_stem_results_places_them_on_existing_tracks_aligned_at_drop() {
    use soundcraft_model::{ChannelFormat, FileFormat};
    let mut s = Session::default();
    let original = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Mixed clip"));
    let first = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Existing tonal"));
    s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Skip this MIDI track"));
    let second = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Existing transient"));
    let audio: Vec<_> =
        (0..8000).map(|frame| (std::f32::consts::TAU * frame as f32 / 64.0).sin() * 0.25 + if frame == 4007 { 0.58 } else { 0.0 }).collect();
    let source = soundcraft_engine::io::add_source(
        &mut s,
        "Mixed clip",
        craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![audio] },
        None,
        FileFormat::Wav,
    );
    let clip = Clip::audio(s.new_clip_id(), "Mixed clip", source, 0, 1_000, 8_000);
    soundcraft_engine::edit::place_clip(&mut s, original, clip);
    s.edit.edit_mode = soundcraft_model::EditMode::Slip;
    let mut engine = soundcraft_engine::Engine::new(s);
    engine.execute("stem.separate", &json!({"track":original,"start":1000,"end":9000})).unwrap();
    let results = engine.stem_results().unwrap().clone();
    let mut h = harness_with(engine);
    h.state_mut().run("window.stem_separator", json!({"value":true})).unwrap();
    h.run_steps(3);
    h.get_by_label("Residual").click();
    h.run_steps(2);

    let from = h.get_by_label("Drag Selected Stems to Timeline").rect().center();
    let index = row_ids(&h).iter().position(|&id| id == first).unwrap();
    let tl = timeline(&h);
    let s = h.state().engine.session();
    let lane = lane_rect(s.track(first).unwrap(), row(&h, index), tl);
    let destination = pos2(tl.max.x - 130.0, lane.center().y);
    let at = super::layout::sample_at(s, tl, destination.x);
    h.hover_at(from);
    h.step();
    h.drag_at(from);
    h.step();
    h.hover_at(from + vec2(20.0, 0.0));
    h.step();
    assert!(egui::DragAndDrop::payload::<crate::stem_window::DragStems>(&h.ctx).is_some(), "could not start dragging stems from {from}");
    h.hover_at(destination);
    h.step();
    h.drop_at(destination);
    h.run_steps(2);

    let app = h.state();
    let session = app.engine.session();
    assert_eq!(session.tracks.len(), 4);
    assert_eq!(session.track(original).unwrap().clips()[0].start, 1000);
    let span = soundcraft_time::Range::new(at, at + 8000);
    for (index, id) in [first, second].into_iter().enumerate() {
        let [clip] = session.track(id).unwrap().clips() else { panic!("expected one stem in track {id:?}: {}", app.ui.status) };
        assert_eq!(clip.range(), span);
        let stored = &session.pool.get(clip.source().unwrap()).unwrap().buffer;
        assert_eq!(stored.channels, results.stem(index).unwrap().channels);
    }
    assert!(h.state_mut().engine.undo());
    assert!(h.state().engine.session().track(first).unwrap().clips().is_empty());
    assert!(h.state().engine.session().track(second).unwrap().clips().is_empty());
}
