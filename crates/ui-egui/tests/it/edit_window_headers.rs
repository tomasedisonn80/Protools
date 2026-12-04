use egui::{Event, Modifiers, PointerButton, Pos2, Rect, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;
use soundcraft_model::{AutoParam, Track, TrackId};
use soundcraft_ui_egui::edit_window::HEADER_W;
use soundcraft_ui_egui::{Gesture, MainWindow, Services, SoundApp};

const CMD: Modifiers = Modifiers { mac_cmd: true, command: true, ..Modifiers::NONE };
const ALT: Modifiers = Modifiers { alt: true, ..Modifiers::NONE };

/// Feed one harness frame through the raw-input hook before stepping, so scripted input reaches the app.
fn step(h: &mut Harness<'_, SoundApp>) {
    let mut raw = std::mem::take(h.input_mut());
    let ctx = h.ctx.clone();
    h.state_mut().raw_input_hook(&ctx, &mut raw);
    *h.input_mut() = raw;
    h.step();
}

fn press(h: &mut Harness<'_, SoundApp>, pos: Pos2, button: PointerButton, modifiers: Modifiers) {
    h.state_mut().synthetic.extend([
        Event::ModifiersChanged(modifiers),
        Event::PointerMoved(pos),
        Event::PointerButton { pos, button, pressed: true, modifiers },
        Event::PointerButton { pos, button, pressed: false, modifiers },
        Event::ModifiersChanged(Modifiers::NONE),
    ]);
    for _ in 0..10 {
        step(h);
    }
}

fn click(h: &mut Harness<'_, SoundApp>, pos: Pos2) {
    press(h, pos, PointerButton::Primary, Modifiers::NONE);
}

fn kick(h: &Harness<'_, SoundApp>) -> Track {
    h.state().engine.session().track_by_name("Kick").cloned().unwrap()
}

fn insert(h: &Harness<'_, SoundApp>, slot: usize) -> Option<String> {
    kick(h).mixer.inserts.get(slot).cloned().flatten().map(|i| i.plugin)
}

fn bypassed(h: &Harness<'_, SoundApp>, slot: usize) -> bool {
    kick(h).mixer.inserts.get(slot).cloned().flatten().is_some_and(|i| i.bypass)
}

fn harness(track: &str, height: &str, view: &str) -> (Harness<'static, SoundApp>, TrackId, [f32; 4]) {
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    app.run(view, json!({})).unwrap();
    app.run("track.height", json!({"tracks": [track], "height": height})).unwrap();
    let id = app.engine.session().track_by_name(track).unwrap().id;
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
    let row = h.state().edit_layout.rows.iter().find(|(t, _)| *t == id.0).map(|(_, r)| *r).unwrap();
    (h, id, row)
}

#[test]
fn header_keys_freeze_silence_and_show_automation() {
    let (mut h, kick_id, row) = harness("Kick", "medium", "view.edit_io");
    let at = |x: f32, y: f32| pos2(row[0] + x, row[1] + y);

    click(&mut h, at(23.5, 65.5));
    assert!(kick(&h).frozen);

    click(&mut h, at(46.5, 65.5));
    let off = h.get_by_label("off").rect().center();
    click(&mut h, off);
    assert!(kick(&h).inactive);

    click(&mut h, at(7.5, row[3] - row[1] - 7.5));
    assert_eq!(kick(&h).view, "volume");

    // The fader button beside the Output selector opens Kick's Output window (#1392).
    click(&mut h, at(HEADER_W + 81.5, 29.5));
    assert_eq!(h.state().ui.output_windows, [kick_id]);
    assert_eq!(h.state().ui.window, MainWindow::Edit);
}

/// From the Edit window's insert column, clicking a plugin opens it, Cmd-click bypasses it, right-click changes or
/// removes it through the menu and an empty slot adds a plugin.
#[test]
fn edit_window_insert_slots_open_change_and_add_plugins() {
    let (mut h, kick, row) = harness("Kick", "medium", "view.edit_inserts_ae");
    let slot = |i: usize| pos2(row[0] + HEADER_W + 37.5, row[1] + 8.5 + i as f32 * 18.0);

    click(&mut h, slot(0));
    assert!(h.state().ui.plugin_windows.contains(&(kick, 0)));
    h.state_mut().ui.plugin_windows.clear();

    press(&mut h, slot(0), PointerButton::Primary, CMD);
    assert!(bypassed(&h, 0));
    assert!(h.state().ui.plugin_windows.is_empty());

    press(&mut h, slot(1), PointerButton::Secondary, Modifiers::NONE);
    let remove = h.get_by_label("no insert").rect().center();
    click(&mut h, remove);
    assert_eq!(insert(&h, 1), None);

    let plugin = soundcraft_dsp::plugins().iter().find(|p| !p.is_instrument).unwrap();
    click(&mut h, slot(2));
    let category = h.get_by_label(&format!("{:?}", plugin.category)).rect().center();
    h.state_mut().synthetic.push(Event::PointerMoved(category));
    for _ in 0..10 {
        step(&mut h);
    }
    let pick = h.get_by_label(plugin.name).rect().center();
    click(&mut h, pick);
    assert_eq!(insert(&h, 2).as_deref(), Some(plugin.id));
}

/// Short tracks draw insert slots as squares that still open, bypass and open the add-plugin menu.
#[test]
fn short_tracks_show_insert_slots_as_squares() {
    let (mut h, kick, row) = harness("Kick", "small", "view.edit_inserts_ae");
    let square = |i: usize| pos2(row[0] + HEADER_W + 9.0 + i as f32 * 14.0, row[1] + 8.5);

    click(&mut h, square(1));
    assert!(h.state().ui.plugin_windows.contains(&(kick, 1)));

    press(&mut h, square(0), PointerButton::Primary, CMD);
    assert!(bypassed(&h, 0));

    click(&mut h, square(4));
    let plugin = soundcraft_dsp::plugins().iter().find(|p| !p.is_instrument).unwrap();
    assert!(h.query_by_label(&format!("{:?}", plugin.category)).is_some());
}

#[test]
fn the_views_menu_stays_open_until_a_click_elsewhere() {
    let (mut h, _, _) = harness("Kick", "medium", "view.edit_inserts_ae");
    let views = h.get_by_label("Views").rect().center();
    click(&mut h, views);
    for column in ["Sends A-E", "I/O"] {
        let item = h.get_by_label(column).rect().center();
        click(&mut h, item);
    }
    let edit = &h.state().engine.session().edit;
    assert!(edit.flag("edit_view.sends_ae") && edit.flag("edit_view.io"));
    click(&mut h, pos2(800.0, 990.0));
    assert!(h.query_by_label("Sends A-E").is_none());
}

#[test]
fn the_io_columns_route_menus_stay_open_while_searching() {
    let (mut h, _, row) = harness("Kick", "medium", "view.edit_io");
    click(&mut h, pos2(row[0] + HEADER_W + 40.0, row[1] + 29.5));
    let first = h.get_by_label("no output").rect();
    let search = h
        .query_all_by_role(egui::accesskit::Role::TextInput)
        .map(|node| node.rect())
        .filter(|r| r.max.y <= first.min.y && r.x_range().contains(first.center().x))
        .max_by(|a, b| a.min.y.total_cmp(&b.min.y))
        .unwrap()
        .center();
    click(&mut h, search);
    assert!(h.query_by_label("no output").is_some(), "a click in the menu's search closed the Output menu");
}

#[test]
fn only_a_sends_fader_icon_opens_its_level() {
    let (mut h, snare, row) = harness("Snare", "medium", "view.edit_sends_ae");
    let send_a = |x: f32| pos2(row[0] + HEADER_W + x, row[1] + 8.5);

    // The right of the name, where the level used to start, picks the destination.
    click(&mut h, send_a(50.0));
    assert!(h.query_by_label("DESTINATION").is_some());
    assert!(h.state().ui.send_windows.is_empty());
    click(&mut h, pos2(800.0, 990.0));

    click(&mut h, send_a(65.5));
    assert_eq!(h.state().ui.send_windows, [(snare, 0)]);
    assert!(h.query_by_label("DESTINATION").is_none());
}

/// The I/O column's "vol" and "pan" rows, for a track whose row is `row`.
fn vol_at(row: [f32; 4]) -> Pos2 {
    pos2(row[0] + HEADER_W + 40.0, row[1] + 52.5)
}

fn pan_at(row: [f32; 4]) -> Pos2 {
    pos2(row[0] + HEADER_W + 40.0, row[1] + 66.5)
}

fn undo_steps(h: &Harness<'_, SoundApp>) -> usize {
    h.state().engine.undo_history().len()
}

fn track(h: &Harness<'_, SoundApp>, name: &str) -> Track {
    h.state().engine.session().track_by_name(name).cloned().unwrap()
}

/// The open popup (the only foreground layer while one is open).
fn popup_rect(h: &Harness<'_, SoundApp>) -> Rect {
    let rects: Vec<Rect> = h.ctx.memory(|m| {
        m.areas().visible_layer_ids().into_iter().filter(|l| l.order == egui::Order::Foreground).filter_map(|l| m.area_rect(l.id)).collect()
    });
    assert_eq!(rects.len(), 1, "expected exactly one popup, found {}", rects.len());
    rects[0]
}

/// Press at `from`, drag to `to` in four moves and release. `during` runs after each move, button down.
fn drag(h: &mut Harness<'_, SoundApp>, from: Pos2, to: Pos2, mut during: impl FnMut(&mut Harness<'_, SoundApp>)) {
    let modifiers = Modifiers::NONE;
    h.state_mut()
        .synthetic
        .extend([Event::PointerMoved(from), Event::PointerButton { pos: from, button: PointerButton::Primary, pressed: true, modifiers }]);
    for _ in 0..6 {
        step(h);
    }
    for i in 1..=4 {
        h.state_mut().synthetic.push(Event::PointerMoved(from + (to - from) * (i as f32 / 4.0)));
        for _ in 0..3 {
            step(h);
        }
        during(h);
    }
    h.state_mut().synthetic.push(Event::PointerButton { pos: to, button: PointerButton::Primary, pressed: false, modifiers });
    for _ in 0..6 {
        step(h);
    }
}

#[test]
fn alt_click_on_the_io_readouts_resets_volume_and_pan() {
    let (mut h, id, row) = harness("Kick", "medium", "view.edit_io");
    h.state_mut().run("mix.pan", json!({"track": id.0, "pan": 0.5})).unwrap();
    assert!(kick(&h).mixer.volume_db != 0.0 && kick(&h).mixer.pan == [0.5]);
    let before = undo_steps(&h);

    press(&mut h, vol_at(row), PointerButton::Primary, ALT);
    assert_eq!(kick(&h).mixer.volume_db, 0.0);
    press(&mut h, pan_at(row), PointerButton::Primary, ALT);
    assert_eq!(kick(&h).mixer.pan, [0.0]);

    assert_eq!(undo_steps(&h), before + 2, "each reset is one undo step");
    assert!(!egui::Popup::is_any_open(&h.ctx), "an Alt-click opened a popup instead of resetting");
}

#[test]
fn alt_click_on_a_stereo_tracks_pan_resets_both_panners_in_one_step() {
    let (mut h, id, row) = harness("Pad", "medium", "view.edit_io");
    for (index, pan) in [(0, -0.25), (1, 0.75)] {
        h.state_mut().run("mix.pan", json!({"track": id.0, "pan": pan, "index": index})).unwrap();
    }
    assert_eq!(track(&h, "Pad").mixer.pan, [-0.25, 0.75]);
    let before = undo_steps(&h);

    press(&mut h, pan_at(row), PointerButton::Primary, ALT);
    assert_eq!(track(&h, "Pad").mixer.pan, [-1.0, 1.0], "a stereo track goes back to hard left and right, like a new one");
    assert_eq!(undo_steps(&h), before + 1);
    assert!(!egui::Popup::is_any_open(&h.ctx));
}

#[test]
fn clicking_the_volume_readout_opens_a_fader_whose_drag_is_one_undo_step() {
    let (mut h, id, _) = harness("Kick", "medium", "view.edit_io");
    let db = kick(&h).mixer.volume_db;
    let before = undo_steps(&h);
    assert!(!egui::Popup::is_any_open(&h.ctx));

    // The readout is a button named after its track and its value.
    let readout = h.get_by_label("Kick volume -3.0").rect().center();
    click(&mut h, readout);
    assert!(egui::Popup::is_any_open(&h.ctx), "the click didn't open the fader");
    assert_eq!(kick(&h).mixer.volume_db, db, "opening the fader changed the volume");

    // The popup floats over the timeline: a drag in it must not also select or move anything there.
    let edit = h.state().engine.session().edit.clone();
    // The fader fills the bottom of the popup and moves by drag distance, so any point on it will do.
    let popup = popup_rect(&h);
    let from = pos2(popup.center().x, popup.max.y - 50.0);
    let mut gestures = 0;
    drag(&mut h, from, from - vec2(0.0, 60.0), |h| {
        assert!(matches!(h.state().gesture, Some(Gesture::Fader { track, .. }) if track == id), "the drag isn't a Fader gesture");
        gestures += 1;
    });
    assert_eq!(gestures, 4);
    assert!(kick(&h).mixer.volume_db > db, "dragging up didn't raise the volume");
    assert_eq!(undo_steps(&h), before + 1, "a whole drag is one undo step");
    let after = h.state().engine.session().edit.clone();
    assert!(after.selection == edit.selection && after.selected_tracks == edit.selected_tracks, "the drag leaked through to the timeline");
    assert!(h.state().gesture.is_none(), "the gesture outlived the drag");
    assert!(egui::Popup::is_any_open(&h.ctx), "releasing the fader closed it");

    h.state_mut().engine.undo();
    assert_eq!(kick(&h).mixer.volume_db, db, "one undo should restore the volume from before the drag");

    click(&mut h, pos2(800.0, 990.0));
    assert!(!egui::Popup::is_any_open(&h.ctx), "a click outside left the fader open");
}

#[test]
fn the_popup_fader_writes_touch_automation() {
    let (mut h, id, row) = harness("Kick", "medium", "view.edit_io");
    h.state_mut().run("mix.automation_mode", json!({"track": id.0, "mode": "touch"})).unwrap();
    click(&mut h, vol_at(row));
    let popup = popup_rect(&h);
    let from = pos2(popup.center().x, popup.max.y - 50.0);

    h.state_mut().engine.transport.playing = true;
    drag(&mut h, from, from - vec2(0.0, 60.0), |h| {
        // Touch writes at the playhead, which has to keep moving for a new point to be due.
        h.state_mut().engine.transport.position += 4800;
    });
    h.state_mut().engine.transport.playing = false;
    step(&mut h);

    let points = kick(&h).lane(&AutoParam::Volume).map_or(0, |lane| lane.points.len());
    assert!(points > 0, "dragging the popup fader in Touch mode wrote no automation");
}

#[test]
fn clicking_the_pan_readout_opens_one_slider_on_mono_and_two_on_stereo() {
    for (name, panners) in [("Kick", 1), ("Pad", 2)] {
        let (mut h, _, row) = harness(name, "medium", "view.edit_io");
        let before = undo_steps(&h);
        click(&mut h, pan_at(row));
        assert!(egui::Popup::is_any_open(&h.ctx), "{name}: the click didn't open the sliders");
        let sliders: Vec<_> = h.query_all_by_role(egui::accesskit::Role::Slider).collect();
        assert_eq!(sliders.len(), panners, "{name}: wrong number of pan sliders");
        assert_eq!(undo_steps(&h), before, "{name}: opening the sliders changed the session");

        // Drag the last panner's slider (R on stereo) by 30 points: a slider follows the pointer.
        let slider = sliders.last().unwrap().rect();
        let (from, to) = (slider.center(), slider.center() + vec2(30.0, 0.0));
        let index = panners - 1;
        let pan = track(&h, name).mixer.pan.clone();
        drag(&mut h, from, to, |_| {});
        let moved = track(&h, name).mixer.pan;
        assert_eq!(moved.len(), panners);
        assert!(moved[index] != pan[index], "{name}: the slider didn't move the panner: {pan:?} -> {moved:?}");
        assert_eq!(moved[..index], pan[..index], "{name}: moving R touched L");
        assert_eq!(undo_steps(&h), before + 1, "{name}: a slider drag is one undo step");
    }
}

#[test]
fn a_value_typed_in_the_fader_popup_sets_the_volume() {
    let (mut h, _, row) = harness("Kick", "medium", "view.edit_io");
    click(&mut h, vol_at(row));
    let popup = popup_rect(&h);
    click(&mut h, pos2(popup.center().x, popup.min.y + 14.0));
    let key = |key, modifiers| {
        [
            Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers },
            Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers },
        ]
    };
    h.state_mut().synthetic.extend(key(egui::Key::A, CMD));
    h.state_mut().synthetic.push(Event::Text("-12".into()));
    h.state_mut().synthetic.extend(key(egui::Key::Enter, Modifiers::NONE));
    for _ in 0..10 {
        step(&mut h);
    }
    assert_eq!(kick(&h).mixer.volume_db, -12.0);
}

#[test]
fn opening_the_pan_popup_leaves_a_pan_off_the_percent_grid_alone() {
    let (mut h, id, row) = harness("Kick", "medium", "view.edit_io");
    h.state_mut().run("mix.pan", json!({"track": id.0, "pan": 0.3337})).unwrap();
    let before = undo_steps(&h);
    click(&mut h, pan_at(row));
    assert!(egui::Popup::is_any_open(&h.ctx));
    assert_eq!(kick(&h).mixer.pan, [0.3337], "opening the sliders rewrote the pan");
    assert_eq!(undo_steps(&h), before, "opening the sliders left an undo step");
    assert!(h.query_by_role_and_label(egui::accesskit::Role::Slider, "Pan").is_some(), "the lone pan slider has no name");
}

#[test]
fn a_track_on_a_surround_output_keeps_a_text_only_pan() {
    let (mut h, id, row) = harness("Kick", "medium", "view.edit_io");
    h.state_mut().run("setup.main_format", json!({"format": "5.1"})).unwrap();
    h.state_mut().run("mix.pan", json!({"track": id.0, "pan": 0.5})).unwrap();
    for _ in 0..4 {
        step(&mut h);
    }
    let before = undo_steps(&h);
    click(&mut h, pan_at(row));
    assert!(!egui::Popup::is_any_open(&h.ctx), "the Mix window pans this track with a surround panner, not these sliders");
    press(&mut h, pan_at(row), PointerButton::Primary, ALT);
    assert_eq!(kick(&h).mixer.pan, [0.5]);
    assert_eq!(undo_steps(&h), before);
}

fn commit_and_freeze_menu_fixture() -> (Harness<'static, SoundApp>, TrackId, TrackId) {
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Route, Session, TrackKind};
    use soundcraft_time::SampleRate;

    let mut session = Session::new("Commit and freeze menus", SampleRate::new(8_000).unwrap());
    let audio = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Generated audio"));
    let aux = session.add_track(TrackKind::Aux, ChannelFormat::Stereo, Some("Routed aux"));
    let bus = session.add_bus("From audio", ChannelFormat::Stereo);
    let media = craft_audio::AudioBuffer { sample_rate: 8_000, channels: vec![vec![0.3; 128], vec![-0.2; 128]] };
    let file = soundcraft_engine::io::add_source(&mut session, "Original cue", media, None, FileFormat::Wav);
    let clip = session.new_clip_id();
    soundcraft_engine::edit::place_clip(&mut session, audio, Clip::audio(clip, "Cue", file, 0, 0, 128));
    let track = session.track_mut(audio).unwrap();
    track.ticks_timebase = true;
    track.mixer.solo_safe = true;
    track.mixer.input = Route::Hardware("In 3-4".into());
    track.mixer.output = Route::Bus(bus);
    session.track_mut(aux).unwrap().mixer.input = Route::Bus(bus);
    session.edit.selected_tracks = vec![audio];
    let app = SoundApp::new(soundcraft_engine::Engine::new(session), None, Services::default());
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1_600.0, 1_000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    (h, audio, aux)
}

#[test]
fn commit_menu_retains_tick_timebase_input_and_solo_safe() {
    let (mut h, audio, _) = commit_and_freeze_menu_fixture();
    soundcraft_ui_egui::menus::invoke_menu(h.state_mut(), "track.commit", "Track > Commit...");
    h.run_steps(3);
    let s = h.state().engine.session();
    let result = s.tracks.get(s.track_index(audio).unwrap() + 1).unwrap();
    let source = s.track(audio).unwrap();
    assert!(source.inactive && result.mixer.solo_safe && result.ticks_timebase);
    assert_eq!(result.mixer.input, source.mixer.input);
}

#[test]
fn track_menu_freezes_the_selected_type_and_shows_the_session_count() {
    let (mut h, audio, aux) = commit_and_freeze_menu_fixture();
    h.get_by_label("Track").click();
    h.run_steps(4);
    h.get_by_label("Freeze Tracks by Type").hover();
    h.run_steps(6);
    h.get_by_label("Auxiliary Tracks").click();
    h.run_steps(4);
    h.get_by_label("Freeze Selected Types").click();
    h.run_steps(6);
    let s = h.state().engine.session();
    assert!(s.track(audio).unwrap().frozen);
    assert!(!s.track(aux).unwrap().frozen);
    assert!(h.query_by_label("Frozen tracks (1)").is_some());
    h.state_mut().run("edit.undo", json!({})).unwrap();
    h.run_steps(4);
    assert!(h.query_by_label("Frozen tracks (1)").is_none());
}

#[test]
fn track_commit_precision_menu_writes_the_requested_file_header() {
    let (mut h, source, _) = commit_and_freeze_menu_fixture();
    h.get_by_label("Track").click();
    h.run_steps(4);
    h.get_by_label("Commit File Precision").hover();
    h.run_steps(6);
    h.get_by_label("16-bit Integer").click();
    h.run_steps(6);
    let engine = &mut h.state_mut().engine;
    let session = engine.session();
    let committed = session.tracks[session.track_index(source).unwrap() + 1].clips()[0].source().unwrap();
    let temp = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-commit-desktop").unwrap();
    let document = temp.join("Commit.scraft");
    soundcraft_engine::io::save_session(engine, document.to_str().unwrap()).unwrap();
    let file = soundcraft_engine::io::stored_path(&engine.session().source(committed).unwrap().path, &document).unwrap();
    let wav = std::fs::read(file).unwrap();
    let fmt = wav.windows(4).position(|tag| tag == b"fmt ").unwrap() + 8;
    assert_eq!(u16::from_le_bytes(wav[fmt + 14..fmt + 16].try_into().unwrap()), 16);
    let (_, pcm) = craft_audio::decode(&wav, Some("wav")).unwrap();
    assert!((pcm.channels[0][40] - 0.3).abs() < 1.0 / 32_768.0);
    std::fs::remove_dir_all(temp).unwrap();
}

#[test]
fn alt_drag_prints_one_midi_clip_onto_an_audio_lane_and_keeps_the_source() {
    use soundcraft_model::{ChannelFormat, Clip, Insert, Session, TrackKind};

    let mut session = Session::default();
    let instrument = session.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Instrument"));
    let print = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Print"));
    let id = session.new_clip_id();
    let sequence = soundcraft_midi::Sequence {
        notes: vec![soundcraft_midi::Note { start: 0, length: 480, pitch: 64, velocity: 100, release_velocity: 64, muted: false, channel: 0 }],
        ..soundcraft_midi::Sequence::default()
    };
    let clip = Clip::midi(id, "Original cue", 0, 24_000, sequence);
    let track = session.track_mut(instrument).unwrap();
    track.instrument = Some(Insert::new("subtractive_synth"));
    track.playlist_mut().unwrap().clips.push(clip.clone());

    let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, Services::default());
    app.run("edit.tool", json!({"tool": "grabber"})).unwrap();
    app.run("edit.mode", json!({"mode": "slip"})).unwrap();
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    for _ in 0..6 {
        step(&mut h);
    }
    let layout = &h.state().edit_layout;
    let y = |track: TrackId| {
        let (_, row) = layout.rows.iter().find(|(id, _)| *id == track.0).unwrap();
        (row[1] + row[3]) * 0.5
    };
    let from = pos2(layout.timeline[0] + 16.0, y(instrument));
    let to = pos2(from.x + 96.0, y(print));
    for event in [
        Event::ModifiersChanged(ALT),
        Event::PointerMoved(from),
        Event::PointerButton { pos: from, button: PointerButton::Primary, pressed: true, modifiers: ALT },
        Event::PointerMoved(to),
    ] {
        h.state_mut().synthetic.push(event);
        step(&mut h);
    }
    assert!(matches!(h.state().gesture, Some(Gesture::RenderMidiClip { clip, .. }) if clip == id));
    h.state_mut().synthetic.push(Event::PointerButton { pos: to, button: PointerButton::Primary, pressed: false, modifiers: ALT });
    for _ in 0..4 {
        step(&mut h);
    }
    let s = h.state().engine.session();
    assert_eq!(s.find_clip(id).unwrap().1, &clip);
    let [audio] = s.track(print).unwrap().clips() else { panic!("drop did not print one audio clip") };
    assert!(audio.start > 0);
    assert_eq!(audio.length, clip.length);
    let pcm = &s.pool.get(audio.source().unwrap()).unwrap().buffer.channels;
    assert!(pcm.iter().flatten().any(|sample| sample.abs() > 0.01));
}

#[test]
fn offline_delay_reverse_control_renders_a_leading_echo() {
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};

    let mut session = Session::default();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Impulse"));
    let rate = session.sample_rate.hz();
    let impulse = rate as usize / 2;
    let mut signal = vec![vec![0.0; impulse * 2]; 2];
    signal[0][impulse] = 0.8;
    signal[1][impulse] = -0.4;
    let source = soundcraft_engine::io::add_source(
        &mut session,
        "Generated impulses",
        craft_audio::AudioBuffer { sample_rate: rate, channels: signal },
        None,
        FileFormat::Wav,
    );
    let clip = Clip::audio(session.new_clip_id(), "Selected impulse", source, 0, 0, impulse as i64 * 2);
    let id = clip.id;
    soundcraft_engine::edit::place_clip(&mut session, track, clip);
    session.edit.selected_clips = vec![id];
    let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, Services::default());
    soundcraft_ui_egui::menus::invoke_menu(&mut app, "audiosuite.process", "AudioSuite > Delay > Mod Delay III");
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    h.get_by_label("Reverse effect").click();
    h.run_steps(2);
    h.get_by_label("Render").click();
    h.run_steps(4);

    let s = h.state().engine.session();
    let printed = s.find_clip(id).unwrap().1.source().unwrap();
    assert_ne!(printed, source);
    let output = &s.pool.get(printed).unwrap().buffer.channels[0];
    assert!(output[..impulse].iter().any(|sample| sample.abs() > 0.15));
    assert!(output[impulse + 1..].iter().all(|sample| sample.abs() < 1e-6));
}

#[test]
fn whole_source_checkbox_prints_untrimmed_media_under_a_trimmed_edit() {
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};

    let mut session = Session::default();
    let rate = session.sample_rate.hz();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Slice"));
    let pcm = craft_audio::AudioBuffer { sample_rate: rate, channels: vec![vec![0.375; 4096]] };
    let source = soundcraft_engine::io::add_source(&mut session, "Generated constant", pcm, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Middle", source, 1024, 4096, 512);
    let id = clip.id;
    let range = clip.range();
    soundcraft_engine::edit::place_clip(&mut session, track, clip);
    session.edit.selected_clips = vec![id];
    let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, Services::default());
    soundcraft_ui_egui::menus::invoke_menu(&mut app, "audiosuite.process", "AudioSuite > Other > Invert");
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    h.get_by_label("Whole source").click();
    h.run_steps(2);
    h.get_by_label("Render").click();
    h.run_steps(4);
    let s = h.state().engine.session();
    let printed = s.find_clip(id).unwrap().1;
    assert_eq!(printed.range(), range);
    assert_eq!(printed.source_offset(), 1024);
    assert_eq!(s.pool.get(printed.source().unwrap()).unwrap().buffer.channels[0], vec![-0.375; 4096]);
}

#[test]
fn retain_tails_checkbox_prints_a_delay_into_selected_blank_time() {
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};
    use soundcraft_time::Range;

    let mut session = Session::default();
    let rate = session.sample_rate.hz();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Hit"));
    let length = rate as usize / 20;
    let mut signal = vec![0.0; length];
    signal[length / 2] = 0.8;
    let pcm = craft_audio::AudioBuffer { sample_rate: rate, channels: vec![signal] };
    let source = soundcraft_engine::io::add_source(&mut session, "Generated hit", pcm, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Hit", source, 0, 1000, length as i64);
    let id = clip.id;
    let selection = Range::new(clip.start, clip.end() + rate as i64 / 2);
    soundcraft_engine::edit::place_clip(&mut session, track, clip);
    session.edit.selected_tracks = vec![track];
    session.edit.selection = selection;
    let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, Services::default());
    soundcraft_ui_egui::menus::invoke_menu(&mut app, "audiosuite.process", "AudioSuite > Delay > Mod Delay III");
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    h.get_by_label("Retain tails in selection").click();
    h.run_steps(2);
    h.get_by_label("Render").click();
    h.run_steps(4);
    let s = h.state().engine.session();
    let wet = s.find_clip(id).unwrap().1;
    assert!(wet.length > length as i64 && wet.end() <= selection.end);
    let printed = &s.pool.get(wet.source().unwrap()).unwrap().buffer.channels[0];
    assert!(printed[length..].iter().any(|sample| sample.abs() > 0.15));
}

#[test]
fn keep_clip_gain_checkbox_prints_the_effect_with_gain_controls_left_editable() {
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};

    let mut session = Session::default();
    let rate = session.sample_rate.hz();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Gain"));
    let pcm = craft_audio::AudioBuffer { sample_rate: rate, channels: vec![vec![0.5; 4096]] };
    let source = soundcraft_engine::io::add_source(&mut session, "Generated constant", pcm, None, FileFormat::Wav);
    let mut clip = Clip::audio(session.new_clip_id(), "Selected", source, 0, 0, 4096);
    clip.gain_db = -7.0;
    clip.gain_env = vec![(0, 3.0), (2048, -9.0)];
    let id = clip.id;
    soundcraft_engine::edit::place_clip(&mut session, track, clip.clone());
    session.edit.selected_clips = vec![id];
    let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, Services::default());
    soundcraft_ui_egui::menus::invoke_menu(&mut app, "audiosuite.process", "AudioSuite > Other > Gain");
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    h.get_by_label("Keep clip gain editable").click();
    h.run_steps(2);
    h.get_by_label("Render").click();
    h.run_steps(4);
    let s = h.state().engine.session();
    let wet = s.find_clip(id).unwrap().1;
    assert_ne!(wet.source().unwrap(), source);
    assert_eq!(wet.gain_db, clip.gain_db);
    assert_eq!(wet.gain_env, clip.gain_env);
    let pcm = soundcraft_mix::render_clips(s, track, clip.range());
    assert!((pcm[0][0] - pcm[0][2048]).abs() > 0.05);
}

#[test]
fn stereo_pair_control_assigns_matching_mono_clips_and_prints_a_right_side_echo() {
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};
    use soundcraft_time::Range;
    use std::collections::BTreeMap;

    let mut session = Session::default();
    let rate = session.sample_rate.hz();
    let delay = rate as usize / 20;
    let range = Range::new(4_000, 4_000 + (delay * 4) as i64);
    let left = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Upper"));
    let right = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Lower"));
    let mut samples = vec![0.0; range.len() as usize];
    let impulse = delay / 4;
    samples[impulse] = 0.8;
    let pcm = craft_audio::AudioBuffer { sample_rate: rate, channels: vec![samples] };
    let source = soundcraft_engine::io::add_source(&mut session, "Generated impulse", pcm, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Left input", source, 0, range.start, range.len());
    soundcraft_engine::edit::place_clip(&mut session, left, clip);
    session.edit.selected_tracks = vec![right, left];
    session.edit.selection = range;
    let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, Services::default());
    soundcraft_ui_egui::menus::invoke_menu(&mut app, "audiosuite.process", "AudioSuite > Delay > Mod Delay III");
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    let params = egui::Id::unique(("as_params", "mod_delay".to_owned()));
    let configured: BTreeMap<String, f32> =
        [("time", 50.0), ("feedback", 50.0), ("mix", 100.0), ("crossfeed", 100.0)].into_iter().map(|(id, value)| (id.to_owned(), value)).collect();
    h.ctx.data_mut(|data| data.insert_temp(params, configured));
    h.run_steps(4);
    h.get_by_label("Process mono tracks as a stereo pair").click();
    h.run_steps(2);
    h.get_by_label("Left channel Upper");
    h.get_by_label("Right channel Lower");
    h.get_by_label("Render").click();
    h.run_steps(4);

    let s = h.state().engine.session();
    for (track, arrival) in [(left, impulse + delay), (right, impulse + 2 * delay)] {
        let [printed] = s.track(track).unwrap().clips() else { panic!("expected one aligned clip on each track") };
        assert_eq!(printed.range(), range);
        let pcm = &s.pool.get(printed.source().unwrap()).unwrap().buffer.channels;
        assert_eq!(pcm.len(), 1);
        assert!(pcm[0][arrival] > 0.2);
        assert!(pcm[0][..arrival].iter().all(|x| x.abs() < 1e-6));
    }
}

#[test]
fn clip_list_choice_renders_every_matching_occurrence_without_editing_a_different_offset() {
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Playlist, Session, TrackKind};

    let mut session = Session::default();
    let rate = session.sample_rate.hz();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Copies"));
    let pcm = craft_audio::AudioBuffer { sample_rate: rate, channels: vec![vec![0.5; 4096]] };
    let source = soundcraft_engine::io::add_source(&mut session, "Generated constant", pcm, None, FileFormat::Wav);
    let active = Clip::audio(session.new_clip_id(), "Chosen passage", source, 512, 3000, 300);
    let alternate = Clip::audio(session.new_clip_id(), "Alternate use", source, 512, 7000, 300);
    let unrelated = Clip::audio(session.new_clip_id(), "Different offset", source, 1024, 8000, 300);
    soundcraft_engine::edit::place_clip(&mut session, track, active.clone());
    soundcraft_engine::edit::place_clip(&mut session, track, unrelated.clone());
    session.track_mut(track).unwrap().playlists.push(Playlist { name: "Alternate".into(), clips: vec![alternate] });
    let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, Services::default());
    app.ui.edit_selection_follows_clip_list = false;
    app.ui.show_clip_list = true;
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    h.get_by_label("Clip Chosen passage").click();
    h.run_steps(2);
    assert!(h.state().engine.session().edit.selected_clips.is_empty());
    soundcraft_ui_egui::menus::invoke_menu(h.state_mut(), "audiosuite.process", "AudioSuite > Other > Invert");
    h.run_steps(4);
    h.get_by_label("All matching occurrences").click();
    h.run_steps(2);
    h.get_by_label("Render").click();
    h.run_steps(4);

    let s = h.state().engine.session();
    let shared = s.find_clip(active.id).unwrap().1.source().unwrap();
    assert_ne!(shared, source);
    assert_eq!(s.track(track).unwrap().playlists[1].clips[0].source(), Some(shared));
    assert_eq!(s.find_clip(unrelated.id).unwrap().1, &unrelated);
    assert_eq!(s.pool.get(shared).unwrap().buffer.channels[0], vec![-0.5; 300]);
}

#[test]
fn clip_effect_order_control_changes_the_measured_signal() {
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};

    let mut session = Session::default();
    let rate = session.sample_rate.hz();
    let length = rate as usize;
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("EQ and dynamics"));
    let samples = (0..length).map(|frame| 0.065 * (std::f32::consts::TAU * 200.0 * frame as f32 / rate as f32).sin()).collect();
    let pcm = craft_audio::AudioBuffer { sample_rate: rate, channels: vec![samples] };
    let source = soundcraft_engine::io::add_source(&mut session, "Generated bass tone", pcm, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Bass tone", source, 0, 0, length as i64);
    let id = clip.id;
    let range = clip.range();
    soundcraft_engine::edit::place_clip(&mut session, track, clip);
    session.edit.selected_clips = vec![id];
    let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, Services::default());
    app.run(
        "clip.effects_set",
        json!({"clip": id, "params": {
            "eq.low_shelf_freq": 800.0, "eq.low_shelf_gain": 18.0, "comp.threshold": -18.0, "comp.ratio": 8.0, "comp.attack": 0.5
        }}),
    )
    .unwrap();
    app.ui.show_clip_effects = true;
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    let measure =
        |s: &Session| soundcraft_mix::render_clips(s, track, range)[0][length / 2..].iter().fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    let eq_first = measure(h.state().engine.session());
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Effect order").click();
    h.run_steps(3);
    h.get_by_label("Dynamics → EQ → Output Gain").click();
    h.run_steps(4);
    let s = h.state().engine.session();
    assert_eq!(soundcraft_mix::ClipEffectOrder::of(s, id), soundcraft_mix::ClipEffectOrder::from_ids(["dynamics", "eq", "output_gain"]).unwrap());
    assert!(measure(s) > eq_first * 1.5);
}

fn elastic_harness(
    samples: Vec<f32>,
    target: i64,
    algorithm: Option<&str>,
) -> (Harness<'static, SoundApp>, TrackId, soundcraft_model::ClipId, soundcraft_model::SourceId) {
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};
    use soundcraft_time::Range;

    let mut session = Session::default();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Generated stretch input"));
    session.track_mut(track).unwrap().elastic = algorithm.map(str::to_owned);
    let length = samples.len() as i64;
    let pcm = craft_audio::AudioBuffer { sample_rate: session.sample_rate.hz(), channels: vec![samples] };
    let source = soundcraft_engine::io::add_source(&mut session, "Generated Warp PCM", pcm, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Stretch input", source, 0, 4000, length);
    let id = clip.id;
    soundcraft_engine::edit::place_clip(&mut session, track, clip);
    session.edit.selected_clips = vec![id];
    session.edit.selection = Range::point(target);
    let app = SoundApp::new(soundcraft_engine::Engine::new(session), None, Services::default());
    let h = Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    (h, track, id, source)
}

fn open_elastic_properties(h: &mut Harness<'_, SoundApp>) {
    soundcraft_ui_egui::menus::invoke_menu(h.state_mut(), "clip.elastic_properties", "Clip > Elastic Properties");
    h.run_steps(4);
}

fn open_warp_controls(h: &mut Harness<'_, SoundApp>) {
    use egui::accesskit::Role;
    open_elastic_properties(h);
    if h.query_by_role_and_label(Role::TextInput, "Anchor source offsets (samples)").is_none() {
        h.get_by_label("Warp Anchors").click();
        h.run_steps(6);
    }
}

fn type_elastic_field(h: &mut Harness<'_, SoundApp>, label: &str, input: &str) {
    h.get_by_role_and_label(egui::accesskit::Role::TextInput, label).click();
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.step();
    h.event(Event::Text(input.into()));
    h.run_steps(2);
}

#[test]
fn elastic_properties_moves_an_exterior_transient() {
    use soundcraft_time::Range;

    let mut samples = vec![0.0; 4000];
    samples[600] = 0.4;
    samples[2900] = 0.5;
    samples[3560] = 0.8;
    let (mut h, track, id, source) = elastic_harness(samples, 7890, None);
    open_warp_controls(&mut h);
    type_elastic_field(&mut h, "Anchor source offsets (samples)", "600, 2900");
    h.get_by_label("Save Anchors").click();
    h.run_steps(6);

    open_warp_controls(&mut h);
    h.get_by_label("2900 → 6900");
    type_elastic_field(&mut h, "Transient source offset (samples)", "3560");
    h.get_by_label("Move Exterior Transient").click();
    h.run_steps(6);

    let session = h.state().engine.session();
    let active = session.find_clip(id).unwrap().1;
    assert_eq!(active.range(), Range::new(4000, 8550));
    let pcm = soundcraft_mix::render_clips(session, track, Range::new(4000, 8550));
    assert_eq!(pcm[0][600], 0.4);
    assert_eq!(pcm[0][2900], 0.5);
    assert_eq!(pcm[0][3560], 0.0);
    assert_eq!(pcm[0][3890], 0.8);

    open_warp_controls(&mut h);
    h.get_by_label("Reset Warp Timing").click();
    h.run_steps(6);
    let session = h.state().engine.session();
    let active = session.find_clip(id).unwrap().1;
    assert_eq!(active.source(), Some(source));
    assert_eq!(active.range(), Range::new(4000, 8000));
    let pcm = soundcraft_mix::render_clips(session, track, Range::new(4000, 8550));
    assert_eq!(pcm[0][3560], 0.8);
    assert_eq!(pcm[0][3890], 0.0);
    open_warp_controls(&mut h);
    h.get_by_label("600 → 4600");
    h.get_by_label("2900 → 6900");
}

#[test]
fn elastic_properties_identifies_the_unsupported_segment_and_allows_correction() {
    use egui::accesskit::Role;
    use egui_kittest::kittest::NodeT;
    use soundcraft_time::Range;

    let mut samples = vec![0.0; 4000];
    samples[600] = 0.4;
    samples[2900] = 0.5;
    samples[3996] = 0.8;
    let (mut h, track, id, _) = elastic_harness(samples, 7010, Some("polyphonic"));
    h.state_mut().engine.execute("clip.warp_anchors", &json!({"clip": id, "anchors": [600, 2900]})).unwrap();
    open_warp_controls(&mut h);
    type_elastic_field(&mut h, "Transient source offset (samples)", "3996");
    let warning = "Timeline samples 7010–7010 (source 3996–4000) need 0.000×. Polyphonic supports 0.1–10×. Change the target sample.";
    h.get_by_label(warning);
    let apply = |h: &Harness<'_, SoundApp>| h.get_by_role_and_label(Role::Button, "Move Exterior Transient").accesskit_node().is_disabled();
    assert!(apply(&h));

    type_elastic_field(&mut h, "Target timeline sample", "7037");
    assert!(h.query_by_label(warning).is_none());
    assert!(!apply(&h));
    h.get_by_role_and_label(Role::Button, "Move Exterior Transient").click();
    h.run_steps(6);
    let session = h.state().engine.session();
    let clip = session.find_clip(id).unwrap().1;
    assert_eq!(clip.range(), Range::new(4000, 7038));
    let pcm = soundcraft_mix::render_clips(session, track, clip.range());
    assert_eq!(pcm[0][600], 0.4);
    assert_eq!(pcm[0][2900], 0.5);
    assert_eq!(pcm[0][3037], 0.8);
}

#[test]
fn elastic_properties_applies_input_attenuation_without_moving_the_clip_or_track_gain() {
    use egui::accesskit::Role;

    let samples = (0..6400).map(|frame| (frame as f32 * 0.125).sin() * 1.2).collect();
    let (mut h, track, id, _) = elastic_harness(samples, 4000, Some("polyphonic"));
    h.state_mut().engine.session_mut().find_clip_mut(id).unwrap().gain_env = vec![(0, -2.0), (4800, 0.5)];
    h.state_mut().engine.session_mut().track_mut(track).unwrap().mixer.volume_db = -7.0;
    h.state_mut().engine.execute("clip.elastic_properties", &json!({"clip": id, "ratio": 1.25})).unwrap();
    let before = h.state().engine.session_arc();
    let original = before.find_clip(id).unwrap().1;
    assert!(soundcraft_engine::edit::clip_has_elastic_render_over(&before, original));
    open_elastic_properties(&mut h);
    h.get_by_role_and_label(Role::SpinButton, "Elastic input attenuation (dB)").set_value_accesskit(-8.0);
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Apply Elastic Input").click();
    h.run_steps(6);
    let s = h.state().engine.session();
    let processed = s.find_clip(id).unwrap().1;
    assert_eq!(processed.range(), original.range());
    assert_eq!(processed.gain_env, original.gain_env);
    assert_eq!(s.track(track).unwrap().mixer.volume_db, -7.0);
    assert!(!soundcraft_engine::edit::clip_has_elastic_render_over(s, processed));
    let peak = s.pool.get(processed.source().unwrap()).unwrap().buffer.channels[0].iter().fold(0.0_f32, |p, sample| p.max(sample.abs()));
    assert!((0.25..0.8).contains(&peak), "attenuated stretch has peak {peak}");
}

#[test]
fn dragging_elastic_audio_between_modes_preserves_the_clip_footprint_and_prints_playback() {
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Session, TrackKind};

    let mut session = Session::default();
    session.edit.zoom.samples_per_px = 64.0;
    let [live, rendered, plain] =
        ["Varispeed input", "Monophonic target", "Ordinary target"].map(|name| session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(name)));
    session.track_mut(live).unwrap().elastic = Some("varispeed".into());
    session.track_mut(rendered).unwrap().elastic = Some("monophonic".into());
    let samples = (0..10_000).map(|frame| (frame as f32 * 0.091).sin() * 0.55).collect();
    let audio = craft_audio::AudioBuffer { sample_rate: session.sample_rate.hz(), channels: vec![samples] };
    let source = soundcraft_engine::io::add_source(&mut session, "Original transfer tone", audio, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Transfer tone", source, 280, 4800, 8000);
    let id = clip.id;
    soundcraft_engine::edit::place_clip(&mut session, live, clip);
    let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, Services::default());
    app.run("clip.conform_to_tempo", json!({"clip": id, "source_bpm": 150})).unwrap();
    app.run("edit.tool", json!({"tool": "grabber"})).unwrap();
    let live = app.engine.session_arc();
    let (source_track, initial) = live.find_clip(id).unwrap();
    let span = initial.range();
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(5);

    let drag = |h: &mut Harness<'_, SoundApp>, from: TrackId, to: TrackId| {
        let row = |track: TrackId| h.state().edit_layout.rows.iter().find(|(id, _)| *id == track.0).unwrap().1;
        let a = row(from);
        let b = row(to);
        let layout = &h.state().edit_layout;
        let zoom = h.state().engine.session().edit.zoom;
        let x = layout.timeline[0] + (span.start + span.len() / 2 - zoom.scroll) as f32 / zoom.samples_per_px as f32;
        let y = |r: [f32; 4]| (r[1] + r[3]) / 2.0;
        let (from, to) = (pos2(x, y(a)), pos2(x, y(b)));
        h.hover_at(from);
        h.drag_at(from);
        h.hover_at(from + (to - from) * 0.75);
        h.hover_at(to);
        h.drop_at(to);
        h.run_steps(4);
    };

    drag(&mut h, source_track, rendered);
    let s = h.state().engine.session();
    let (track, clip) = s.find_clip(id).unwrap();
    assert_eq!(track, rendered);
    assert_eq!(clip.range(), span);
    assert_ne!(clip.source(), Some(source));
    assert_eq!(clip.stretch, 1.0);
    let adapted = soundcraft_mix::render_clips(s, rendered, span);

    drag(&mut h, rendered, plain);
    let s = h.state().engine.session();
    let (track, clip) = s.find_clip(id).unwrap();
    assert_eq!(track, plain);
    assert_eq!(clip.range(), span);
    assert_eq!(soundcraft_mix::render_clips(s, plain, span), adapted);
    assert!(!soundcraft_engine::edit::clip_has_elastic_processing(s, clip));
}

#[test]
fn edit_copy_special_percussion_as_midi_is_reachable_and_pastes_velocity_ordered_hits() {
    use soundcraft_model::{ChannelFormat, Clip, ClipContent, TrackKind};

    let mut samples = vec![0.0; 18_000];
    for (at, level) in [(3600, 0.22), (10_200, 0.85)] {
        for i in 0..120 {
            samples[at + i] = if i % 3 == 0 { level } else { -level * 0.75 } * (1.0 - i as f32 / 120.0);
        }
    }
    let (mut h, source_track, source_clip, _) = elastic_harness(samples, 4000, None);
    let midi = h.state_mut().engine.session_mut().add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Copied hits"));
    h.state_mut().run("edit.select", json!({"tracks": [source_track], "start": 4000, "end": 22_000})).unwrap();
    h.run_steps(5);
    h.get_by_label("Edit").click();
    h.run_steps(3);
    let copy_special = h.get_by_label("Copy Special").rect().center();
    h.hover_at(copy_special);
    h.run_steps(16);
    h.get_by_label_contains("Percussion as MIDI").click();
    h.run_steps(5);
    h.state_mut().run("edit.select", json!({"tracks": [midi], "start": 28_800, "end": 28_800})).unwrap();
    soundcraft_ui_egui::menus::invoke_menu(h.state_mut(), "edit.paste", "Edit > Paste");
    h.run_steps(5);
    let session = h.state().engine.session();
    assert!(session.find_clip(source_clip).is_some_and(|(_, clip)| clip.is_audio()));
    let pasted: &Clip = &session.track(midi).unwrap().clips()[0];
    let ClipContent::Midi { ref sequence } = pasted.content else { panic!("MIDI output expected") };
    assert_eq!(sequence.notes.len(), 2);
    assert!(sequence.notes[0].start < sequence.notes[1].start);
    assert!(sequence.notes[0].velocity < sequence.notes[1].velocity);
    assert!(sequence.notes.iter().all(|note| note.channel == 9 && note.pitch == 36));
}

#[test]
fn audio_extraction_dialog_mutes_the_source_and_creates_an_audible_instrument_in_place() {
    use egui::accesskit::Role;
    use soundcraft_model::{ClipContent, TrackKind};
    use soundcraft_time::Range;

    let frames = 14_000;
    let pcm = (0..frames).map(|frame| (std::f32::consts::TAU * 220.0 * frame as f32 / 48_000.0).sin() * 0.5).collect();
    let (mut h, source, clip, _) = elastic_harness(pcm, 4000, None);
    let range = Range::new(4000, 4000 + frames);
    h.state_mut().run("edit.select", json!({"tracks": [source], "start": range.start, "end": range.end})).unwrap();
    soundcraft_ui_egui::menus::invoke_menu(h.state_mut(), "edit.extract_audio_as_midi", "Edit > Extract MIDI from Audio...");
    h.run_steps(5);
    h.get_by_role_and_label(Role::ComboBox, "Original audio").click();
    h.run_steps(3);
    h.get_by_label("Mute source clips").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Extract MIDI").click();
    h.run_steps(8);

    let session = h.state().engine.session();
    assert!(session.find_clip(clip).unwrap().1.muted);
    let instrument = session.tracks.iter().find(|track| track.kind == TrackKind::Instrument).unwrap();
    let converted = &instrument.clips()[0];
    assert_eq!(converted.range(), range);
    let ClipContent::Midi { ref sequence } = converted.content else { panic!("MIDI output expected") };
    assert_eq!(sequence.notes[0].pitch, 57);
    assert!(soundcraft_mix::render_range(session, range, 256)[0].iter().any(|sample| sample.abs() > 0.01));
}

#[test]
fn audio_extraction_dialog_preserves_two_editable_clip_boundaries_and_the_gap() {
    use egui::accesskit::Role;
    use soundcraft_model::{Clip, ClipContent, TrackKind};
    use soundcraft_time::Range;

    let frames = 13_000;
    let pcm = (0..frames).map(|frame| (std::f32::consts::TAU * 220.0 * frame as f32 / 48_000.0).sin() * 0.5).collect();
    let (mut h, track, first, source) = elastic_harness(pcm, 4000, None);
    let s = h.state_mut().engine.session_mut();
    let second = Clip::audio(s.new_clip_id(), "Second source edit", source, 0, 33_000, frames);
    let span = Range::new(4000, second.end());
    soundcraft_engine::edit::place_clip(s, track, second.clone());
    h.state_mut().run("edit.select", json!({"tracks": [track], "start": span.start, "end": span.end})).unwrap();
    soundcraft_ui_egui::menus::invoke_menu(h.state_mut(), "edit.extract_audio_as_midi", "Edit > Extract MIDI from Audio...");
    h.run_steps(5);
    h.get_by_role_and_label(Role::ComboBox, "Output clips").click();
    h.run_steps(3);
    h.get_by_label("One clip per source clip").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Extract MIDI").click();
    h.run_steps(8);

    let session = h.state().engine.session();
    let destination = session.tracks.iter().find(|track| track.kind == TrackKind::Instrument).unwrap();
    let regions = destination.clips();
    assert_eq!(regions.len(), 2);
    assert_eq!(regions[0].range(), Range::new(4000, 4000 + frames));
    assert_eq!(regions[1].range(), second.range());
    for region in regions {
        let ClipContent::Midi { ref sequence } = region.content else { panic!("MIDI output expected") };
        assert_eq!(sequence.notes.len(), 1);
        assert_eq!(sequence.notes[0].pitch, 57);
    }
    assert!(!session.find_clip(first).unwrap().1.muted);
    assert!(!session.find_clip(second.id).unwrap().1.muted);
}

#[test]
fn dragging_audio_onto_an_instrument_converts_in_place_and_audio_onto_audio_still_moves() {
    use soundcraft_model::{ChannelFormat, Clip, ClipContent, FileFormat, Insert, Session, TrackKind};
    use soundcraft_time::Range;

    let mut session = Session::default();
    session.edit.zoom.samples_per_px = 64.0;
    let source_track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Audio melody"));
    let instrument = session.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Target instrument"));
    let audio_track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Audio destination"));
    session.track_mut(instrument).unwrap().instrument = Some(Insert::new("subtractive_synth"));
    let frames = 17_920;
    let pcm = craft_audio::AudioBuffer {
        sample_rate: session.sample_rate.hz(),
        channels: vec![(0..frames).map(|i| (i as f32 * std::f32::consts::TAU * 220.0 / 48_000.0).sin() * 0.5).collect()],
    };
    let source = soundcraft_engine::io::add_source(&mut session, "Synthesized melody", pcm, None, FileFormat::Wav);
    let clip = Clip::audio(session.new_clip_id(), "Original audio", source, 0, 6400, frames);
    let id = clip.id;
    soundcraft_engine::edit::place_clip(&mut session, source_track, clip.clone());
    let mut app = SoundApp::new(soundcraft_engine::Engine::new(session), None, Services::default());
    app.run("edit.tool", json!({"tool": "grabber"})).unwrap();
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(5);
    let drag = |h: &mut Harness<'_, SoundApp>, to: TrackId, target: i64| {
        let layout = &h.state().edit_layout;
        let zoom = h.state().engine.session().edit.zoom;
        let x = |sample| layout.timeline[0] + ((sample - zoom.scroll) as f64 / zoom.samples_per_px) as f32;
        let y = |id: TrackId| {
            let r = layout.rows.iter().find(|(track, _)| *track == id.0).unwrap().1;
            (r[1] + r[3]) / 2.0
        };
        let offset = frames / 2;
        let (from, to) = (pos2(x(clip.start + offset), y(source_track)), pos2(x(target + offset), y(to)));
        h.hover_at(from);
        h.drag_at(from);
        h.hover_at(from + (to - from) * 0.75);
        h.hover_at(to);
        h.drop_at(to);
        h.run_steps(5);
    };
    drag(&mut h, instrument, 33_280);
    let s = h.state().engine.session();
    let converted = &s.track(instrument).unwrap().clips()[0];
    assert_eq!(converted.range(), Range::new(33_280, 33_280 + frames));
    let ClipContent::Midi { ref sequence } = converted.content else { panic!("MIDI output expected") };
    assert_eq!(sequence.notes.iter().map(|n| n.pitch).collect::<Vec<_>>(), [57]);
    assert_eq!(s.find_clip(id).unwrap(), (source_track, &clip));
    let made = converted.id;
    let output = soundcraft_mix::render_range(s, converted.range(), 256);
    assert!(output[0].iter().any(|sample| sample.abs() > 0.01));

    drag(&mut h, audio_track, 12_800);
    let s = h.state().engine.session();
    let (track, moved) = s.find_clip(id).unwrap();
    assert_eq!(track, audio_track);
    assert_eq!(moved.start, 12_800);
    assert_eq!(moved.source(), Some(source));
    assert_eq!(s.find_clip(made).unwrap().0, instrument);
}

#[test]
fn trimming_the_outer_loop_edge_adds_and_removes_partial_repetitions_in_one_undo() {
    use soundcraft_time::Range;

    let period = 5120;
    let anchor = 4000;
    let samples: Vec<_> = (0..period).map(|i| (i as f32 * 0.18).sin() * if i < period / 2 { 0.25 } else { 0.65 }).collect();
    let (mut h, track, clip, _) = elastic_harness(samples.clone(), anchor, None);
    h.state_mut().run("clip.loop", json!({"clip": clip, "count": 4})).unwrap();
    h.state_mut().run("edit.tool", json!({"tool": "trim"})).unwrap();
    h.state_mut().engine.session_mut().edit.zoom.samples_per_px = 64.0;
    h.run_steps(5);

    let drag_edge = |h: &mut Harness<'_, SoundApp>, current: i64, next: i64| {
        let layout = &h.state().edit_layout;
        let r = layout.rows.iter().find(|(id, _)| *id == track.0).unwrap().1;
        let zoom = h.state().engine.session().edit.zoom;
        let x = |sample| layout.timeline[0] + ((sample - zoom.scroll) as f64 / zoom.samples_per_px) as f32;
        let y = (r[1] + r[3]) / 2.0;
        let (from, to) = (pos2(x(current) - 2.0, y), pos2(x(next), y));
        h.hover_at(from);
        h.drag_at(from);
        h.hover_at(from + (to - from) * 0.75);
        h.hover_at(to);
        h.drop_at(to);
        h.run_steps(5);
    };
    let initial = anchor + 4 * period;
    let a = anchor + 2 * period + period / 2;
    let b = anchor + 3 * period + period / 2;
    drag_edge(&mut h, initial, a);
    let check = |h: &Harness<'_, SoundApp>, end, repetitions| {
        let s = h.state().engine.session();
        let clips = s.track(track).unwrap().clips();
        assert_eq!(clips.len(), repetitions);
        assert_eq!(clips.last().unwrap().end(), end);
        let played = soundcraft_mix::render_clips(s, track, Range::new(anchor, end));
        let expected: Vec<_> = samples.iter().copied().cycle().take((end - anchor) as usize).collect();
        assert!(played[0] == expected, "audio playback did not keep the repeated period");
    };
    check(&h, a, 3);
    drag_edge(&mut h, a, b);
    check(&h, b, 4);
    assert!(h.state_mut().engine.undo());
    check(&h, a, 3);
}

#[test]
fn grabbing_a_middle_loop_repetition_moves_every_repeat_as_one_edit() {
    use soundcraft_time::Range;

    let unit = 5120;
    let pcm = (0..unit).map(|frame| (frame as f32 * 0.125).sin() * 0.6).collect();
    let (mut h, track, first, source) = elastic_harness(pcm, 4000, None);
    let s = h.state_mut().engine.session_mut();
    let other = soundcraft_model::Clip::audio(s.new_clip_id(), "Other loop", source, 0, 52_000, unit);
    soundcraft_engine::edit::place_clip(s, track, other.clone());
    for id in [first, other.id] {
        h.state_mut().run("clip.loop", json!({"clip": id, "count": 4})).unwrap();
    }
    h.state_mut().run("edit.select", json!({"track": track, "start": 0, "end": 0})).unwrap();
    h.state_mut().run("edit.tool", json!({"tool": "grabber"})).unwrap();
    h.state_mut().engine.session_mut().edit.zoom.samples_per_px = 64.0;
    h.run_steps(5);
    let before = h.state().engine.session_arc();
    let original = before.find_clip(first).unwrap().1;
    let group = original.loop_id;
    let old = before.track(track).unwrap().clips().iter().filter(|clip| clip.loop_id == group).collect::<Vec<_>>();
    let span = Range::new(original.start, original.start + 4 * unit);
    let expected = soundcraft_mix::render_clips(&before, track, span);
    let layout = &h.state().edit_layout;
    let row = layout.rows.iter().find(|(id, _)| *id == track.0).unwrap().1;
    let zoom = before.edit.zoom;
    let x = layout.timeline[0] + ((old[1].start + unit / 2 - zoom.scroll) as f64 / zoom.samples_per_px) as f32;
    let y = (row[1] + row[3]) * 0.5;
    let from = pos2(x, y);
    let to = pos2(x + 100.0, y);
    h.hover_at(from);
    h.drag_at(from);
    h.hover_at(from + (to - from) * 0.75);
    h.hover_at(to);
    h.drop_at(to);
    h.run_steps(5);

    let after = h.state().engine.session();
    let by = 6400;
    for before in old {
        let moved = after.find_clip(before.id).unwrap().1;
        assert_eq!(moved.start, before.start + by);
        assert_eq!(moved.length, before.length);
    }
    assert_eq!(after.find_clip(other.id).unwrap().1, before.find_clip(other.id).unwrap().1);
    assert!(soundcraft_mix::render_clips(after, track, Range::new(span.start + by, span.end + by)) == expected);
    assert!(h.state_mut().engine.undo());
    assert_eq!(h.state().engine.session(), before.as_ref());
}

#[test]
fn grabbing_a_partial_range_group_moves_its_audio_and_trailing_gap_together() {
    use soundcraft_model::Clip;
    use soundcraft_time::Range;

    let pcm: Vec<_> = (0..5120).map(|frame| (frame as f32 * 0.125).sin() * 0.5).collect();
    let (mut h, track, first, source) = elastic_harness(pcm.clone(), 4000, None);
    let session = h.state_mut().engine.session_mut();
    let destination = Clip::audio(session.new_clip_id(), "Audio at destination", source, 0, 13_500, 5_120);
    soundcraft_engine::edit::place_clip(session, track, destination);
    let range = Range::new(7_072, 11_552);
    h.state_mut().run("edit.select", json!({"track": track, "start": range.start, "end": range.end})).unwrap();
    h.state_mut().run("clip.group", json!({})).unwrap();
    let grouped = h.state().engine.session().edit.selected_clips[0];
    h.state_mut().run("edit.tool", json!({"tool":"grabber"})).unwrap();
    h.state_mut().engine.session_mut().edit.zoom.samples_per_px = 64.0;
    h.run_steps(5);
    let before = h.state().engine.session_arc();
    let layout = &h.state().edit_layout;
    let row = layout.rows.iter().find(|(id, _)| *id == track.0).unwrap().1;
    let zoom = before.edit.zoom;
    let x = layout.timeline[0] + ((range.start + 1_024 - zoom.scroll) as f64 / zoom.samples_per_px) as f32;
    let from = pos2(x, (row[1] + row[3]) * 0.5);
    let to = from + vec2(100.0, 0.0);
    h.hover_at(from);
    h.drag_at(from);
    h.hover_at(from + (to - from) * 0.75);
    h.hover_at(to);
    h.drop_at(to);
    h.run_steps(5);

    let after = h.state().engine.session();
    let shifted = Range::new(range.start + 6_400, range.end + 6_400);
    assert_eq!(after.find_clip(first).unwrap().1.range(), Range::new(4_000, range.start));
    let clip = after.find_clip(grouped).unwrap().1;
    assert_eq!((clip.start, clip.length, clip.source()), (shifted.start, 2_048, Some(source)));
    assert_eq!(after.edit.selection, shifted);
    let mut expected = pcm[3072..].to_vec();
    expected.resize(shifted.len() as usize, 0.0);
    assert_eq!(soundcraft_mix::render_clips(after, track, shifted)[0], expected);
    assert!(h.state_mut().engine.undo());
    assert_eq!(h.state().engine.session(), before.as_ref());
}

#[test]
fn trimming_the_first_repetition_repeats_the_shorter_unit_inside_the_original_loop_span() {
    use soundcraft_time::Range;

    let unit = 5120;
    let shorter = 3520;
    let pcm: Vec<_> = (0..unit).map(|frame| (frame as f32 * 0.125).sin() * 0.5).collect();
    let (mut h, track, first, _) = elastic_harness(pcm.clone(), 4000, None);
    h.state_mut().run("clip.loop", json!({"clip": first, "count": 4})).unwrap();
    h.state_mut().run("edit.tool", json!({"tool": "trim"})).unwrap();
    h.state_mut().engine.session_mut().edit.zoom.samples_per_px = 64.0;
    h.run_steps(5);

    let before = h.state().engine.session_arc();
    let original = before.find_clip(first).unwrap().1;
    let span = Range::new(original.start, original.start + 4 * unit);
    let layout = &h.state().edit_layout;
    let row = layout.rows.iter().find(|(id, _)| *id == track.0).unwrap().1;
    let zoom = before.edit.zoom;
    let x = |sample| layout.timeline[0] + ((sample - zoom.scroll) as f64 / zoom.samples_per_px) as f32;
    let y = (row[1] + row[3]) * 0.5;
    let from = pos2(x(original.end()) - 2.0, y);
    let to = pos2(x(original.start + shorter), y);
    h.hover_at(from);
    h.drag_at(from);
    h.hover_at(from + (to - from) * 0.75);
    h.hover_at(to);
    h.drop_at(to);
    h.run_steps(5);

    let after = h.state().engine.session();
    let repeats = after.track(track).unwrap().clips();
    assert_eq!(repeats.len(), 6);
    assert_eq!(repeats[0].range(), Range::new(span.start, span.start + shorter));
    assert_eq!(repeats[5].range(), Range::new(span.start + 5 * shorter, span.end));
    let expected: Vec<_> = pcm[..shorter as usize].iter().copied().cycle().take(span.len() as usize).collect();
    assert!(soundcraft_mix::render_clips(after, track, span)[0] == expected);
    assert!(h.state_mut().engine.undo());
    assert_eq!(h.state().engine.session(), before.as_ref());
}

#[test]
fn pan_render_commit_prints_each_destination_width_once_with_the_original_route_pcm() {
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Route, Session, SurroundPan, TrackKind, output_fanout};
    use soundcraft_time::Range;

    let mut session = Session::default();
    let source = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Mono panorama"));
    let [first, second] = ["Surround left room", "Surround right room"].map(|name| session.add_bus(name, ChannelFormat::Surround51));
    let data: Vec<_> = (0..2048).map(|frame| if frame < 203 { 0.0 } else { ((frame % 31) as f32 - 15.0) / 32.0 }).collect();
    let file = soundcraft_engine::io::add_source(
        &mut session,
        "Original mono pattern",
        craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![data] },
        None,
        FileFormat::Wav,
    );
    let original = Clip::audio(session.new_clip_id(), "Mono pattern", file, 0, 1024, 2048);
    soundcraft_engine::edit::place_clip(&mut session, source, original.clone());
    session.track_mut(source).unwrap().mixer.surround = Some(SurroundPan { x: -0.7, y: 0.3, ..SurroundPan::default() });
    let mut engine = soundcraft_engine::Engine::new(session);
    engine.execute("edit.select", &json!({"tracks": [source]})).unwrap();
    engine.execute("track.output_assignments", &json!({"track": source, "outputs": ["main", first, second]})).unwrap();
    engine.execute("mix.volume", &json!({"track": source, "db": -6.0206})).unwrap();
    engine.execute("mix.pan", &json!({"track": source, "pan": 0.45})).unwrap();
    let pcm = |session: &Session| {
        let range = Range::new(1024, 3072);
        [
            soundcraft_mix::render_range(session, range, 128),
            soundcraft_mix::render_bus(session, first, range, 128),
            soundcraft_mix::render_bus(session, second, range, 128),
        ]
    };
    let before = pcm(engine.session());
    assert_eq!(before.each_ref().map(Vec::len), [2, 6, 6]);
    assert_ne!(before[0][0], before[0][1]);
    assert_eq!(before[1], before[2]);
    assert!(before[1].iter().filter(|channel| channel.iter().any(|sample| sample.abs() > 0.01)).count() >= 2);

    let mut app = SoundApp::new(engine, None, Services::default());
    app.ui.window = MainWindow::Edit;
    let mut h = Harness::builder().with_size(vec2(1500.0, 950.0)).with_context_setup(soundcraft_ui_egui::framework::install_headless).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    for _ in 0..6 {
        step(&mut h);
    }
    h.get_by_label("Track").click();
    h.run_steps(4);
    h.get_by_label("Commit Mix Automation").hover();
    h.run_steps(6);
    h.get_by_label("Render Volume, Pan and Mute").click();
    h.run_steps(6);
    let session = h.state().engine.session();
    let [dry, stereo, surround] = session.tracks.as_slice() else { panic!("expected exactly one result per destination width") };
    assert_eq!(dry.id, source);
    assert!(dry.inactive);
    assert_eq!(dry.clips(), &[original]);
    assert_eq!(dry.format, ChannelFormat::Mono);
    assert_eq!(stereo.format, ChannelFormat::Stereo);
    assert_eq!(surround.format, ChannelFormat::Surround51);
    assert_eq!(output_fanout::routes(session, stereo).collect::<Vec<_>>(), [Route::Main]);
    assert_eq!(output_fanout::routes(session, surround).collect::<Vec<_>>(), [Route::Bus(first), Route::Bus(second)]);
    for (track, width) in [(stereo, 2), (surround, 6)] {
        let media = track.clips()[0].source().unwrap();
        assert_ne!(media, file);
        assert_eq!(session.pool.get(media).unwrap().buffer.channels.len(), width);
    }
    for (actual, expected) in pcm(session).into_iter().zip(&before) {
        for (actual, expected) in actual.iter().flatten().zip(expected.iter().flatten()) {
            assert!((actual - expected).abs() < 1e-6, "{actual} != {expected}");
        }
    }
    assert!(h.state_mut().engine.undo());
    let restored = h.state().engine.session();
    assert_eq!(restored.tracks.len(), 1);
    assert_eq!(pcm(restored), before);
}
