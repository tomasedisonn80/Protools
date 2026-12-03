use egui::{Color32, Event, Modifiers, PointerButton, Shape, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_model::{Clip, EditMode, FileFormat, Tool};
use soundcraft_ui_egui::{Services, SoundApp};

#[test]
fn selecting_the_folded_overview_and_clearing_edits_the_tracks_it_represents() {
    let mut engine = Engine::default();
    engine
        .execute("track.new", &json!({"rows": [{"kind": "folder", "name": "Band"}, {"name": "Lead"}, {"name": "Harmony"}, {"name": "Other"}]}))
        .unwrap();
    engine.execute("track.move_to_folder", &json!({"tracks": ["Lead", "Harmony"], "folder": "Band"})).unwrap();
    engine.execute("track.folder_toggle", &json!({"track": "Band", "open": false})).unwrap();
    let s = engine.session_mut();
    s.edit.tool = Tool::Selector;
    s.edit.edit_mode = EditMode::Slip;
    s.edit.set_flag(soundcraft_engine::edit::SNAP_TO_GRID, false);
    s.edit.zoom.samples_per_px = 20.0;
    let wave = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![vec![0.1; 4000]] };
    let src = soundcraft_engine::io::add_source(s, "Signal.wav", wave, None, FileFormat::Wav);
    let colors = [[210, 55, 88], [83, 191, 149], [200, 85, 15]];
    for (name, color) in ["Lead", "Harmony", "Other"].into_iter().zip(colors) {
        let id = s.track_by_name(name).unwrap().id;
        let clip = Clip::audio(s.new_clip_id(), "Signal", src, 0, 0, 4000);
        let track = s.track_mut(id).unwrap();
        track.color = color;
        track.playlist_mut().unwrap().clips.push(clip);
    }
    let folder = s.track_by_name("Band").unwrap().id;
    let app = SoundApp::new(engine, None, Services::default());
    let mut h = Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(vec2(1400.0, 900.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(&ui.ctx().clone());
            app.ui(ui);
        },
        app,
    );
    h.run_steps(4);
    assert!(h.query_by_label("Clip overview for Band").is_some());
    let (_, row) = h.state().edit_layout.rows.iter().find(|(id, _)| *id == folder.0).copied().unwrap();
    let [left, _, _, _] = h.state().edit_layout.timeline;
    for [r, g, b] in &colors[..2] {
        let color = Color32::from_rgb(*r, *g, *b);
        assert!(h.output().shapes.iter().any(|item| matches!(&item.shape, Shape::Rect(rect)
            if rect.fill == color && rect.rect.min.x >= left && (row[1]..row[3]).contains(&rect.rect.center().y))));
    }
    let y = (row[1] + row[3]) * 0.5;
    let start = pos2(left + 40.0, y);
    let end = pos2(left + 120.0, y);
    h.event(Event::PointerMoved(start));
    h.event(Event::PointerButton { pos: start, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.step();
    h.event(Event::PointerMoved(end));
    h.step();
    h.event(Event::PointerButton { pos: end, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(3);
    let edit = &h.state().engine.session().edit;
    let selection = edit.selection;
    assert_eq!((selection.start, selection.end), (800, 2400));
    assert_eq!(edit.selected_tracks, [folder]);
    let undo = h.state().engine.undo_history().len();
    soundcraft_ui_egui::menus::invoke_menu(h.state_mut(), "edit.clear", "Edit > Clear");
    let s = h.state().engine.session();
    for name in ["Lead", "Harmony"] {
        let clips = s.track_by_name(name).unwrap().clips();
        assert_eq!(clips.len(), 2);
        assert!(clips.iter().all(|clip| !clip.range().overlaps(&selection)));
    }
    assert_eq!(s.track_by_name("Other").unwrap().clips()[0].length, 4000);
    assert_eq!(h.state().engine.undo_history().len(), undo + 1);
}
