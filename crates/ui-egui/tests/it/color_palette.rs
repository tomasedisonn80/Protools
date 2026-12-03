use egui::vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;
use soundcraft_model::TRACK_COLORS;
use soundcraft_ui_egui::{Services, SoundApp};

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
