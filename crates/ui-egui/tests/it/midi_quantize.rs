//! The MIDI Editor's Quantize button snaps to the grid the editor shows.
use egui::{accesskit::Role, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_ui_egui::{Services, SoundApp};

fn quantize_on(grid: &str, strength: Option<f64>, roll_grid: Option<&str>) -> i64 {
    let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, Services::default());
    app.run("track.new", json!({"name": "Grid Check", "kind": "midi"})).unwrap();
    let clip = app.run("midi.new_clip", json!({"track": "Grid Check", "start": 0, "end": 96_000})).unwrap()["clip"].clone();
    app.run("midi.note_add", json!({"clip": clip, "pitch": 60, "start_ticks": 300, "length_ticks": 240})).unwrap();
    app.run("edit.select", json!({"clips": [clip]})).unwrap();
    app.run("view.grid", json!({"value": grid})).unwrap();
    app.ui.show_midi_editor = true;
    let mut h =
        Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1600.0, 1000.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
    h.run_steps(5);
    let timeline_grid = h.state().engine.session().edit.grid;
    if let Some(roll_grid) = roll_grid {
        h.get_by_role_and_label(Role::ComboBox, "Piano roll grid").click();
        h.run_steps(3);
        h.get_by_label(roll_grid).click();
        h.run_steps(3);
        h.state_mut().ui.show_midi_editor = false;
        h.run_steps(3);
        h.state_mut().ui.show_midi_editor = true;
        h.run_steps(3);
    }
    if let Some(strength) = strength {
        h.get_by_role_and_label(Role::SpinButton, "Quantize strength").set_value_accesskit(strength);
        h.run_steps(2);
    }
    h.get_by_label("Quantize").click();
    h.run_steps(3);
    assert_eq!(h.state().engine.session().edit.grid, timeline_grid);
    let notes = h.state_mut().run("midi.notes", json!({"clip": clip})).unwrap();
    assert_eq!(notes["notes"][0]["length"], 240, "{notes}");
    notes["notes"][0]["start"].as_i64().unwrap()
}

#[test]
fn quantize_follows_a_quarter_note_grid() {
    assert_eq!(quantize_on("1/4", None, None), 0);
}

#[test]
fn quantize_follows_a_sixteenth_note_grid() {
    assert_eq!(quantize_on("1/16", None, None), 240);
}

#[test]
fn toolbar_strength_scales_the_note_onset_correction() {
    let full = quantize_on("1/16", Some(100.0), None);
    let half = quantize_on("1/16", Some(50.0), None);
    assert_eq!(300 - half, (300 - full) / 2);
    assert!(full < half);
}

#[test]
fn the_roll_keeps_its_own_grid_when_reopened() {
    let eighth = quantize_on("1/8", None, None);
    let local_sixteenth = quantize_on("1/8", None, Some("1/16 note"));
    assert_eq!(local_sixteenth, quantize_on("1/16", None, None));
    assert_ne!(local_sixteenth, eighth);
}
