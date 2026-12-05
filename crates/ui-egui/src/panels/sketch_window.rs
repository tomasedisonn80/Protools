//! Window › Sketch: a standalone grid of audio cells with quantized scene launching and an
//! ordered, repeatable scene sequence. The sketch is independent of the edit timeline.
use crate::SoundApp;
use crate::theme::Tokens;
use egui::{RichText, ScrollArea, vec2};
use serde_json::json;

/// The small part of a sketch the window draws. Samples stay owned by the engine: cloning a
/// whole sketch each frame would copy every cell's audio.
struct SketchView {
    name: String,
    tempo_bpm: f64,
    quantum_beats: u32,
    tracks: Vec<String>,
    scenes: Vec<SceneView>,
    sequence: Vec<usize>,
    repeats: u32,
}

struct SceneView {
    name: String,
    cells: Vec<Option<CellView>>,
}

struct CellView {
    name: String,
    seconds: f64,
}

impl SketchView {
    fn new(sketch: &soundcraft_engine::scene_sketch::SceneSketch) -> Self {
        Self {
            name: sketch.name.clone(),
            tempo_bpm: sketch.tempo_bpm,
            quantum_beats: sketch.quantum_beats,
            tracks: sketch.tracks.clone(),
            scenes: sketch
                .scenes
                .iter()
                .map(|scene| SceneView {
                    name: scene.name.clone(),
                    cells: scene
                        .cells
                        .iter()
                        .map(|cell| {
                            cell.as_ref()
                                .map(|cell| CellView { name: cell.name.clone(), seconds: cell.samples.len() as f64 / sketch.sample_rate as f64 })
                        })
                        .collect(),
                })
                .collect(),
            sequence: sketch.sequence.clone(),
            repeats: sketch.repeats,
        }
    }
}

pub fn show(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_sketch;
    if !open {
        return;
    }
    if app.engine.scene_recording.is_some() {
        let _ = app.run("scene.record_pump", json!({}));
    }
    let sketch = app.engine.sketch.as_ref().map(SketchView::new);
    let launch = app.engine.scene_launch.clone();
    let recording = app.engine.scene_recording.as_ref().map(|recording| (recording.scene, recording.track));
    let mut path = app.ui.sketch_path.clone();
    let mut media_path = app.ui.sketch_media_path.clone();
    egui::Window::new(crate::localization::text("Sketch"))
        .id(egui::Id::unique("Sketch"))
        .open(&mut open)
        .default_size(vec2(680.0, 460.0))
        .min_width(520.0)
        .show(ctx, |ui| {
            let t = Tokens::current();
            ui.horizontal(|ui| {
                if ui.button(crate::localization::text("New Sketch")).clicked() {
                    let _ = app.run("scene.new", json!({}));
                }
                if ui.button(crate::localization::text("Open Sketch")).clicked() {
                    let _ = app.run("scene.open", json!({"path": path.as_str()}));
                }
                if ui.button(crate::localization::text("Save Sketch")).clicked() {
                    let _ = app.run("scene.save", json!({"path": path.as_str()}));
                }
                match &app.engine.sketch_path {
                    Some(file) => {
                        ui.label(RichText::new(crate::localization::text("Saved")).color(t.text_dim));
                        ui.label(RichText::new(file).color(t.text_dim).small());
                    }
                    None => {
                        ui.label(RichText::new(crate::localization::text("Not saved")).color(t.text_dim));
                    }
                }
            });
            ui.horizontal(|ui| {
                let label = ui.label(crate::localization::text("Sketch File"));
                ui.add(egui::TextEdit::singleline(&mut path).desired_width(360.0).hint_text("sketch.scsketch")).labelled_by(label.id);
            });
            ui.horizontal(|ui| {
                let label = ui.label(crate::localization::text("Cell Audio File"));
                ui.add(egui::TextEdit::singleline(&mut media_path).desired_width(360.0).hint_text("loop.wav")).labelled_by(label.id);
            });
            let Some(sketch) = sketch else {
                ui.add_space(12.0);
                ui.label(crate::localization::text("Create a sketch to play clip cells outside the edit timeline."));
                return;
            };
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(RichText::new(&sketch.name).strong().size(15.0));
                ui.label(
                    RichText::new(format!(
                        "{} BPM · {} tracks · {} scenes · quantum {} beats",
                        sketch.tempo_bpm,
                        sketch.tracks.len(),
                        sketch.scenes.len(),
                        sketch.quantum_beats
                    ))
                    .color(t.text_dim),
                );
            });
            if let Some((scene, track)) = &recording {
                ui.horizontal(|ui| {
                    let track = sketch.tracks.get(*track).map(String::as_str).unwrap_or("Cell");
                    ui.label(RichText::new(format!("Recording {track} into Scene {}", scene + 1)).color(t.accent));
                    if ui.button("Stop Cell Recording").clicked() {
                        let _ = app.run("scene.record_stop", json!({}));
                    }
                });
            }
            if let Some(launch) = &launch {
                let what = match &launch.sequence {
                    Some(sequence) => format!("Sequence · {} scenes · {} passes", sequence.order.len(), sequence.repeats),
                    None => launch.scene.map_or_else(|| "Cell".into(), |scene| format!("Scene {}", scene + 1)),
                };
                ui.label(RichText::new(format!("Playing {what} from sample {}", launch.at)).color(t.accent));
            }
            ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                for (scene_index, scene) in sketch.scenes.iter().enumerate() {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&scene.name).strong());
                        if ui.button(format!("Launch Scene {}", scene_index + 1)).clicked() {
                            let _ = app.run("scene.launch_scene", json!({"scene":scene_index}));
                        }
                        if ui.button(format!("Add Scene {} to Sequence", scene_index + 1)).clicked() {
                            let _ = app.run("scene.sequence_add", json!({"scene":scene_index}));
                        }
                    });
                    for (track_index, track) in sketch.tracks.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(track).color(t.text_dim));
                            match &scene.cells[track_index] {
                                Some(cell) => {
                                    ui.label(RichText::new(format!("{} · {:.2}s", cell.name, cell.seconds)).color(t.text));
                                    if ui.button(format!("Launch Scene {} {track}", scene_index + 1)).clicked() {
                                        let _ = app.run("scene.launch_cell", json!({"scene":scene_index,"track":track_index}));
                                    }
                                    if ui.button(format!("Place Scene {} {track} at Cursor", scene_index + 1)).clicked() {
                                        let _ = app.run("scene.place_cell", json!({"scene":scene_index,"track":track_index}));
                                    }
                                    if ui.button(format!("Replace Audio Scene {} {track}", scene_index + 1)).clicked() {
                                        let _ =
                                            app.run("scene.import_cell", json!({"path":media_path.as_str(),"scene":scene_index,"track":track_index}));
                                    }
                                }
                                None => {
                                    ui.label(RichText::new(crate::localization::text("Empty cell")).color(t.text_dim));
                                    if ui.button(format!("Add Cell Clip Scene {} {track}", scene_index + 1)).clicked() {
                                        let _ = app.run("scene.add_tone", json!({"scene":scene_index,"track":track_index,"seconds":1.0}));
                                    }
                                    if ui.button(format!("Import Audio Scene {} {track}", scene_index + 1)).clicked() {
                                        let _ =
                                            app.run("scene.import_cell", json!({"path":media_path.as_str(),"scene":scene_index,"track":track_index}));
                                    }
                                    if ui.button(format!("Record into Cell Scene {} {track}", scene_index + 1)).clicked() {
                                        let _ = app.run("scene.record_start", json!({"scene":scene_index,"track":track_index}));
                                    }
                                }
                            }
                        });
                    }
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                let order = if sketch.sequence.is_empty() {
                    "Sequence: empty".to_owned()
                } else {
                    format!("Sequence: {}", sketch.sequence.iter().map(|scene| (scene + 1).to_string()).collect::<Vec<_>>().join(", "))
                };
                ui.label(RichText::new(order).color(t.text));
                if ui.button("Sequence Repeat -").clicked() {
                    let count = sketch.repeats.saturating_sub(1).max(1);
                    let _ = app.run("scene.sequence_repeat", json!({"count":count}));
                }
                ui.label(format!("Sequence Repeats: {}", sketch.repeats));
                if ui.button("Sequence Repeat +").clicked() {
                    let count = sketch.repeats.saturating_add(1).min(128);
                    let _ = app.run("scene.sequence_repeat", json!({"count":count}));
                }
                if ui.button(crate::localization::text("Clear Sequence")).clicked() {
                    let _ = app.run("scene.sequence_clear", json!({}));
                }
                if ui.button(crate::localization::text("Play Scene Sequence")).clicked() {
                    let _ = app.run("scene.play_sequence", json!({}));
                }
            });
            if let Some(sequence) = launch.and_then(|launch| launch.sequence) {
                ui.label(
                    RichText::new(format!("Sequence plays {} passes and is {} samples long.", sequence.repeats, sequence.length)).color(t.text_dim),
                );
            }
        });
    app.ui.sketch_path = path;
    app.ui.sketch_media_path = media_path;
    app.ui.show_sketch = open;
}

#[cfg(test)]
mod tests {
    use super::show;
    use crate::{Services, SoundApp};
    use egui_kittest::{Harness, kittest::Queryable};
    use serde_json::json;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("soundcraft-sketch-ui-{}-{name}.scsketch", std::process::id()))
    }

    fn scratch_media() -> PathBuf {
        std::env::temp_dir().join(format!("soundcraft-sketch-ui-{}-loop.wav", std::process::id()))
    }

    fn harness(engine: soundcraft_engine::Engine) -> Harness<'static, SoundApp> {
        let mut app = SoundApp::new(engine, None, Services::default());
        app.ui.show_sketch = true;
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(egui::vec2(900.0, 700.0))
            .build_ui_state(|ui, app: &mut SoundApp| show(app, ui.ctx()), app);
        h.run_steps(3);
        h
    }

    fn click(h: &mut Harness<SoundApp>, label: &str) {
        h.get_by_role_and_label(egui::accesskit::Role::Button, label).click();
        h.run_steps(2);
    }

    fn type_path(h: &mut Harness<SoundApp>, path: &std::path::Path) {
        h.state_mut().ui.sketch_path.clear();
        h.run_steps(1);
        h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Sketch File").focus();
        h.step();
        h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Sketch File").type_text(&path.display().to_string());
        h.run_steps(3);
        assert_eq!(h.state().ui.sketch_path, path.display().to_string(), "the path field reached the app state");
    }

    fn type_media(h: &mut Harness<SoundApp>, path: &std::path::Path) {
        h.state_mut().ui.sketch_media_path.clear();
        h.run_steps(1);
        h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Cell Audio File").focus();
        h.step();
        h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Cell Audio File").type_text(&path.display().to_string());
        h.run_steps(3);
        assert_eq!(h.state().ui.sketch_media_path, path.display().to_string(), "the audio path field reached the app state");
    }

    #[test]
    fn importing_an_audio_file_from_the_window_fills_a_cell_and_survives_reopen() {
        let media = scratch_media();
        let sketch_path = scratch("media-roundtrip");
        let _ = std::fs::remove_file(&media);
        let _ = std::fs::remove_file(&sketch_path);
        let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.5; 480], vec![0.25; 480]] };
        std::fs::write(&media, craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap()).unwrap();
        let mut h = harness(soundcraft_engine::Engine::default());
        click(&mut h, "New Sketch");
        type_media(&mut h, &media);
        click(&mut h, "Import Audio Scene 1 Drums");
        let cell = h.state().engine.sketch.as_ref().unwrap().cell(0, 0).unwrap();
        assert_eq!(cell.samples.len(), 480);
        assert!((cell.samples[0] - 0.375).abs() < 1e-6, "the imported stereo file reached the cell as a mono mix");

        type_path(&mut h, &sketch_path);
        click(&mut h, "Save Sketch");
        click(&mut h, "New Sketch");
        assert!(h.state().engine.sketch.as_ref().unwrap().cell(0, 0).is_none());
        type_path(&mut h, &sketch_path);
        click(&mut h, "Open Sketch");
        assert_eq!(h.state().engine.sketch.as_ref().unwrap().cell(0, 0).unwrap().samples.len(), 480);
        let _ = std::fs::remove_file(media);
        let _ = std::fs::remove_file(sketch_path);
    }

    #[test]
    fn recording_generated_input_into_an_empty_cell_is_stopped_then_relaunched() {
        let mut h = harness(soundcraft_engine::Engine::default());
        click(&mut h, "New Sketch");
        let before = h.state().engine.session().tracks.iter().flat_map(|track| track.clips()).count();
        click(&mut h, "Record into Cell Scene 1 Drums");
        assert!(h.state().engine.scene_recording.is_some());
        assert!(h.state().engine.sketch.as_ref().unwrap().cell(0, 0).is_none(), "a running pass has not committed the cell yet");
        std::thread::sleep(std::time::Duration::from_millis(30));
        h.run_steps(2);
        click(&mut h, "Stop Cell Recording");
        assert!(h.state().engine.scene_recording.is_none());
        let cell = h.state().engine.sketch.as_ref().unwrap().cell(0, 0).unwrap();
        assert!(!cell.samples.is_empty(), "the pass captured generated input after it started");
        assert!(cell.name.starts_with("Recorded 1 Drums"));

        click(&mut h, "Launch Scene 1 Drums");
        assert!(h.state().engine.scene_playback().is_some());
        h.state_mut().run("transport.stop", json!({})).unwrap();
        click(&mut h, "Launch Scene 1 Drums");
        assert!(h.state().engine.scene_playback().is_some(), "the stopped take can be launched again");
        let after = h.state().engine.session().tracks.iter().flat_map(|track| track.clips()).count();
        assert_eq!(after, before, "the recorded take stayed local to the cell");
    }

    #[test]
    fn a_sketch_is_created_clipped_saved_and_reopened_from_its_own_file() {
        let path = scratch("roundtrip");
        let _ = std::fs::remove_file(&path);
        let mut h = harness(soundcraft_engine::Engine::default());
        click(&mut h, "New Sketch");
        click(&mut h, "Add Cell Clip Scene 1 Drums");
        assert!(h.state().engine.sketch.as_ref().unwrap().cell(0, 0).is_some());

        type_path(&mut h, &path);
        click(&mut h, "Save Sketch");
        assert!(path.exists(), "the sketch window saved its independent file");
        click(&mut h, "New Sketch");
        assert!(h.state().engine.sketch.as_ref().unwrap().cell(0, 0).is_none());
        click(&mut h, "Open Sketch");
        let sketch = h.state().engine.sketch.as_ref().unwrap();
        assert_eq!(sketch.name, "Untitled Sketch");
        let reopened = sketch.cell(0, 0).expect("the cell survived the independent file round trip");
        assert_eq!(reopened.samples.len(), 48_000, "the cell's recorded samples survived");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn launching_a_cell_from_the_sketch_window_quantizes_and_keeps_the_edit_timeline_untouched() {
        let mut engine = soundcraft_engine::Engine::default();
        engine.execute("scene.new", &json!({"name":"Launch"})).unwrap();
        engine.execute("scene.add_tone", &json!({"scene":0,"track":0,"seconds":0.25})).unwrap();
        engine.transport.position = 1;
        let before = engine.session_arc();
        let quantum = engine.sketch.as_ref().unwrap().quantum_samples();
        let mut h = harness(engine);
        click(&mut h, "Launch Scene 1 Drums");
        let engine = &h.state().engine;
        assert_eq!(engine.scene_launch.as_ref().unwrap().at, quantum);
        assert_eq!(engine.session(), before.as_ref());
        assert!(
            engine.transport_requests.iter().any(|request| matches!(request, soundcraft_engine::TransportRequest::PlayFrom(at) if *at == quantum))
        );
        assert!(engine.scene_playback().is_some());
    }

    #[test]
    fn launching_a_scene_starts_two_populated_cells_together_and_skips_the_empty_track() {
        let mut engine = soundcraft_engine::Engine::default();
        engine.execute("scene.new", &json!({"name":"Row"})).unwrap();
        for track in 0..2 {
            engine.execute("scene.add_tone", &json!({"scene":0,"track":track,"seconds":0.25})).unwrap();
        }
        let mut h = harness(engine);
        click(&mut h, "Launch Scene 1");
        let engine = &h.state().engine;
        let launch = engine.scene_launch.as_ref().unwrap();
        assert_eq!(launch.cells.len(), 2);
        let preview = engine.scene_playback().unwrap();
        assert_eq!(preview.tracks.iter().filter(|track| !track.clips().is_empty()).count(), 2);
        assert!(preview.tracks[2].clips().is_empty());
        let starts = preview.tracks.iter().flat_map(|track| track.clips()).map(|clip| clip.start).collect::<Vec<_>>();
        assert_eq!(starts, vec![launch.at, launch.at]);
    }

    #[test]
    fn arranging_and_repeating_scenes_survives_reopen_and_plays_the_saved_order() {
        let path = scratch("sequence");
        let _ = std::fs::remove_file(&path);
        let mut engine = soundcraft_engine::Engine::default();
        engine.execute("scene.new", &json!({"name":"Set"})).unwrap();
        for scene in 0..3 {
            engine.execute("scene.add_tone", &json!({"scene":scene,"track":0,"seconds":0.25})).unwrap();
        }
        let mut h = harness(engine);
        for scene in [1, 2, 1, 3] {
            click(&mut h, &format!("Add Scene {scene} to Sequence"));
        }
        click(&mut h, "Sequence Repeat +");
        assert_eq!(h.state().engine.sketch.as_ref().unwrap().sequence, vec![0, 1, 0, 2]);
        assert_eq!(h.state().engine.sketch.as_ref().unwrap().repeats, 2);

        type_path(&mut h, &path);
        click(&mut h, "Save Sketch");
        click(&mut h, "New Sketch");
        click(&mut h, "Open Sketch");
        let sketch = h.state().engine.sketch.as_ref().unwrap();
        assert_eq!(sketch.sequence, vec![0, 1, 0, 2]);
        assert_eq!(sketch.repeats, 2);
        click(&mut h, "Play Scene Sequence");
        let launch = h.state().engine.scene_launch.as_ref().unwrap();
        let sequence = launch.sequence.as_ref().unwrap();
        assert_eq!(sequence.order, vec![0, 1, 0, 2, 0, 1, 0, 2]);
        assert_eq!(sequence.repeats, 2);
        let preview = h.state().engine.scene_playback().unwrap();
        let span = h.state().engine.sketch.as_ref().unwrap().bar_samples() * i64::from(h.state().engine.sketch.as_ref().unwrap().scene_bars);
        let start = launch.at;
        let expected = [
            ("Scene 1 Drums", start),
            ("Scene 2 Drums", start + span),
            ("Scene 1 Drums", start + span * 2),
            ("Scene 3 Drums", start + span * 3),
            ("Scene 1 Drums", start + span * 4),
            ("Scene 2 Drums", start + span * 5),
            ("Scene 1 Drums", start + span * 6),
            ("Scene 3 Drums", start + span * 7),
        ];
        let actual = preview.tracks[0].clips().iter().map(|clip| (clip.name.as_str(), clip.start)).collect::<Vec<_>>();
        assert_eq!(actual, expected, "the repeated scene follows the saved order at each scene's own offset");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn placing_a_cell_at_a_nonzero_cursor_makes_a_normal_clip_and_leaves_the_cell_playable() {
        let mut engine = soundcraft_engine::Engine::default();
        engine.execute("track.new", &json!({"kind":"audio"})).unwrap();
        engine.execute("scene.new", &json!({"name":"Place"})).unwrap();
        engine.execute("scene.add_tone", &json!({"scene":0,"track":0,"seconds":0.25})).unwrap();
        engine.session_mut().edit.selection = soundcraft_time::Range::new(12_345, 23_456);
        let mut h = harness(engine);
        click(&mut h, "Place Scene 1 Drums at Cursor");
        let engine = &h.state().engine;
        let clip = engine.session().tracks.iter().flat_map(|track| track.clips()).next().unwrap();
        assert_eq!(clip.start, 12_345);
        let clip_id = clip.id;
        assert!(engine.sketch.as_ref().unwrap().cell(0, 0).is_some());
        h.state_mut().run("edit.move_clips", json!({"clips":[clip_id],"by":480})).unwrap();
        let moved = h.state().engine.session().tracks.iter().flat_map(|track| track.clips()).next().unwrap();
        assert_eq!(moved.start, 12_825, "the placed clip edits like any timeline clip");
        click(&mut h, "Launch Scene 1 Drums");
        assert!(h.state().engine.scene_playback().is_some());
    }
}
