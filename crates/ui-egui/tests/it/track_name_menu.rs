//! Right-clicking a track's name opens the track menu, in the Edit and in the Mix window.

use egui::{Event, Modifiers, PointerButton, Pos2, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_ui_egui::{MainWindow, Services, SoundApp};

fn right_click(h: &mut Harness<SoundApp>, at: Pos2) {
    h.hover_at(at);
    for pressed in [true, false] {
        h.event(Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE });
    }
    h.run_steps(3);
}

fn harness(engine: Engine) -> Harness<'static, SoundApp> {
    let app = SoundApp::new(engine, None, Services::default());
    let mut h = Harness::builder()
        .with_context_setup(soundcraft_ui_egui::framework::install_headless)
        .with_size(vec2(1400.0, 900.0))
        .with_step_dt(1.0 / 60.0)
        .build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    h
}

/// Right-clicking a track name opens the track menu in both the Edit window and the Mix strip.
#[test]
fn right_click_on_a_track_name_opens_the_track_menu() {
    let mut engine = Engine::default();
    engine.execute("track.new", &json!({"name": "Voice"})).unwrap();
    let mut h = harness(engine);
    let row = h.state().edit_layout.rows[0].1;
    right_click(&mut h, pos2(row[0] + 60.0, row[1] + 10.0));
    assert!(h.query_by_label("Make Inactive").is_some(), "the Edit window's name plate");

    h.key_press(egui::Key::Escape);
    h.state_mut().ui.window = MainWindow::Mix;
    h.run_steps(4);
    assert!(h.query_by_label("Make Inactive").is_none());
    let strip = h.get_by_label_contains("Record enable").rect();
    right_click(&mut h, pos2(strip.center().x, 900.0 - 17.0));
    assert!(h.query_by_label("Make Inactive").is_some(), "the Mix strip's name plate");
}

#[test]
fn duplicate_menu_uses_the_independent_playlist_choices() {
    let mut engine = Engine::default();
    engine.execute("track.new", &json!({"name": "Voice"})).unwrap();
    engine.execute("track.playlist_new", &json!({"track": "Voice", "name": "Take Two"})).unwrap();
    let mut h = harness(engine);
    soundcraft_ui_egui::menus::invoke_menu(h.state_mut(), "track.duplicate", "Track > Duplicate...");
    h.run_steps(4);
    assert_eq!(h.state().dialogs.open_name(), Some("duplicate_tracks"));
    assert_eq!(h.state().engine.session().tracks.len(), 1);
    h.get_by_label("Alternate playlists").click();
    h.step();
    h.get_by_label("Duplicate").click();
    h.run_steps(4);
    let s = h.state().engine.session();
    let source = s.track_by_name("Voice").unwrap();
    let clone = s.track(s.edit.selected_tracks[0]).unwrap();
    assert_ne!(source.id, clone.id);
    assert_eq!(source.playlists.len(), 2);
    assert_eq!(clone.playlists.len(), 1);
    assert_eq!(clone.playlist().unwrap().name, source.playlist().unwrap().name);
}

#[test]
fn track_context_menu_selects_only_siblings_of_the_clicked_track() {
    let mut engine = Engine::default();
    engine
        .execute("track.new", &json!({"rows": [{"name": "Voice"}, {"name": "Double"}, {"name": "Other"}, {"kind": "folder", "name": "Takes"}]}))
        .unwrap();
    engine.execute("track.move_to_folder", &json!({"tracks": ["Voice", "Double"], "folder": "Takes"})).unwrap();
    let ids = [engine.session().track_by_name("Voice").unwrap().id, engine.session().track_by_name("Double").unwrap().id];
    engine.execute("edit.select", &json!({"track": "Other"})).unwrap();
    let mut h = harness(engine);
    let (_, row) = h.state().edit_layout.rows.iter().find(|(id, _)| *id == ids[0].0).copied().unwrap();
    right_click(&mut h, pos2(row[0] + 60.0, row[1] + 10.0));
    h.get_by_label("Select Sibling Tracks").click();
    h.run_steps(3);
    assert_eq!(h.state().engine.session().edit.selected_tracks, ids);
}
