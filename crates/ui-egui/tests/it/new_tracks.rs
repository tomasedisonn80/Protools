//! New Tracks opens from the Tracks list's + button. Blank Edit and Mix space can create tracks directly.

use egui::accesskit::Role;
use egui::{Event, Modifiers, PointerButton, Pos2, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{Queryable, by};
use serde_json::json;
use soundcraft_model::{ChannelFormat, TrackKind};
use soundcraft_ui_egui::{MainWindow, Services, SoundApp};

fn harness(tracks: usize) -> Harness<'static, SoundApp> {
    let mut engine = soundcraft_engine::Engine::default();
    if tracks > 0 {
        engine.execute("track.new", &serde_json::json!({"count": tracks})).unwrap();
    }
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

fn click(h: &mut Harness<SoundApp>, at: Pos2, modifiers: Modifiers) {
    h.hover_at(at);
    h.event(Event::ModifiersChanged(modifiers));
    for pressed in [true, false] {
        h.event(Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers });
    }
    h.step();
    h.event(Event::ModifiersChanged(Modifiers::NONE));
}

#[test]
fn the_tracks_list_plus_button_opens_new_tracks() {
    let mut h = harness(0);
    h.get_by_label_contains("New Tracks").click();
    h.run_steps(2);
    assert_eq!(h.state().dialogs.open_name(), Some("new_tracks"));
}

#[test]
fn double_click_below_the_last_track_reuses_the_last_creation_settings() {
    for in_timeline in [true, false] {
        let mut h = harness(0);
        h.state_mut().run("track.new", json!({"kind": "aux", "format": "stereo"})).unwrap();
        h.run_steps(4);
        let row = h.state().edit_layout.rows[0].1;
        let x = if in_timeline { h.state().edit_layout.timeline[0] + 100.0 } else { row[0] + 60.0 };
        let at = pos2(x, row[3] + 60.0);
        click(&mut h, at, Modifiers::NONE);
        assert_eq!(h.state().dialogs.open_name(), None, "one click only clears the selection");
        assert!(h.state().engine.session().edit.selected_tracks.is_empty());
        click(&mut h, at, Modifiers::NONE);
        assert_eq!(h.state().dialogs.open_name(), None);
        let tracks = &h.state().engine.session().tracks;
        assert_eq!(tracks.len(), 2);
        assert_eq!((tracks[1].kind, tracks[1].format), (TrackKind::Aux, ChannelFormat::Stereo));
    }
}

#[test]
fn shift_double_click_right_of_the_last_strip_creates_audio_with_the_last_width() {
    let mut h = harness(0);
    h.state_mut().run("track.new", json!({"kind": "aux", "format": "stereo"})).unwrap();
    h.state_mut().ui.window = MainWindow::Mix;
    h.run_steps(4);
    let at = pos2(800.0, 400.0);
    click(&mut h, at, Modifiers::SHIFT);
    click(&mut h, at, Modifiers::SHIFT);
    assert_eq!(h.state().dialogs.open_name(), None);
    let tracks = &h.state().engine.session().tracks;
    assert_eq!(tracks.len(), 2);
    assert_eq!((tracks[1].kind, tracks[1].format), (TrackKind::Audio, ChannelFormat::Stereo));
}

#[test]
fn the_new_tracks_name_field_is_wide_enough_to_read_a_name() {
    let mut h = harness(0);
    h.get_by_label_contains("New Tracks").click();
    h.run_steps(4);
    assert_eq!(h.state().dialogs.open_name(), Some("new_tracks"));
    // The field's text run carries the same value as the field itself.
    let width = h.get(by().role(Role::TextInput).value("Audio")).rect().width();
    assert!(width >= 200.0, "the Name field is only {width}px wide");
}
