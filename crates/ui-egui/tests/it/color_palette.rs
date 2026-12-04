use egui::{Color32, Shape, accesskit::Role, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;
use soundcraft_model::TRACK_COLORS;
use soundcraft_ui_egui::{MainWindow, Services, SoundApp};

fn harness() -> Harness<'static, SoundApp> {
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    app.run("window.color_palette", json!({"value": true})).unwrap();
    let mut h = Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1400.0, 900.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        app,
    );
    h.run_steps(4);
    h
}

#[test]
fn a_held_swatch_can_be_reused_for_new_track_and_clip_selections() {
    let mut h = harness();
    let s = h.state().engine.session();
    let kick = s.track_by_name("Kick").unwrap();
    let snare = s.track_by_name("Snare").unwrap();
    let tracks = [kick.id, snare.id];
    let clips = [kick.clips()[0].id, snare.clips()[0].id];
    let held = TRACK_COLORS[7];
    let different = [17, 31, 47];
    h.state_mut().run("track.color", json!({"tracks": tracks, "color": different})).unwrap();
    h.state_mut().run("clip.color", json!({"clips": clips, "color": different})).unwrap();
    h.state_mut().run("edit.select", json!({"tracks": [tracks[0]], "clips": [clips[0]]})).unwrap();
    h.get_by_label("Hold Swatch").click();
    h.run_steps(2);
    h.get_by_label_contains("Swatch 8 RGB").click();
    h.run_steps(2);
    assert_eq!(h.state().engine.session().track(tracks[0]).unwrap().color, different);

    for (track, clip) in tracks.into_iter().zip(clips) {
        h.state_mut().run("edit.select", json!({"tracks": [track], "clips": [clip]})).unwrap();
        h.run_steps(2);
        assert_eq!(h.state().engine.session().track(track).unwrap().color, different);
        assert_eq!(h.state().engine.session().find_clip(clip).unwrap().1.color, Some(different));
        h.get_by_label("Apply to Tracks").click();
        h.run_steps(2);
        h.get_by_label("Apply to Clips").click();
        h.run_steps(2);
        assert_eq!(h.state().engine.session().track(track).unwrap().color, held);
        assert_eq!(h.state().engine.session().find_clip(clip).unwrap().1.color, Some(held));
    }

    h.get_by_label("Hold Swatch").click();
    h.run_steps(2);
    assert!(h.query_by_label("Apply to Tracks").is_none());
    h.get_by_label_contains("Swatch 2 RGB").click();
    h.run_steps(2);
    let s = h.state().engine.session();
    assert_eq!(s.track(tracks[1]).unwrap().color, TRACK_COLORS[1]);
    assert_eq!(s.find_clip(clips[1]).unwrap().1.color, Some(held));
}

fn strip_background(h: &Harness<'_, SoundApp>, window: MainWindow) -> Color32 {
    let output = h.output();
    if window == MainWindow::Mix {
        return output
            .shapes
            .iter()
            .find_map(|shape| {
                let Shape::Mesh(mesh) = &shape.shape else { return None };
                let rect = mesh.calc_bounds();
                (mesh.vertices.len() == 4
                    && (rect.width() - soundcraft_ui_egui::mix_window::strip_width(false)).abs() < 1.0
                    && rect.height() >= 560.0)
                    .then(|| mesh.vertices[2].color)
            })
            .expect("painted Mix strip background");
    }
    let row = h.state().edit_layout.rows[0].1;
    output
        .shapes
        .iter()
        .find_map(|shape| {
            let Shape::Rect(rect) = &shape.shape else { return None };
            (rect.rect.min == pos2(row[0], row[1]) && (rect.rect.width() - soundcraft_ui_egui::edit_window::HEADER_W).abs() < 1.0)
                .then_some(rect.fill)
        })
        .expect("painted Edit track background")
}

fn raise_slider(h: &mut Harness<'_, SoundApp>, label: &str) {
    let rail = h.get_by_role_and_label(Role::Slider, label).rect();
    let at = pos2(rail.right() - rail.width() * 0.15, rail.center().y);
    h.hover_at(at);
    h.drag_at(at);
    h.step();
    h.drop_at(at);
    h.run_steps(3);
}

#[test]
fn brightness_and_saturation_repaint_both_windows_and_keep_the_track_color() {
    for window in [MainWindow::Edit, MainWindow::Mix] {
        let mut h = harness();
        let first = h.state().engine.session().tracks[0].id;
        let assigned = [140, 60, 210];
        h.state_mut().ui.window = window;
        h.state_mut().run("track.color", json!({"track": first, "color": assigned})).unwrap();
        h.run_steps(4);

        let before = strip_background(&h, window);
        raise_slider(&mut h, "Tint Brightness");
        let brightness = h.state().ui.track_tint_brightness;
        assert!(brightness > 0.5);
        assert_eq!(h.state().ui.track_tint_saturation, 0.5);
        let brighter = strip_background(&h, window);
        assert_ne!(brighter, before);

        raise_slider(&mut h, "Tint Saturation");
        assert!(h.state().ui.track_tint_saturation > 0.5);
        assert_eq!(h.state().ui.track_tint_brightness, brightness);
        assert_ne!(strip_background(&h, window), brighter);
        assert_eq!(h.state().engine.session().track(first).unwrap().color, assigned);
    }
}
