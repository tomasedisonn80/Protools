use craft_audio::AudioBuffer;
use egui::{Color32, Pos2, RawInput, Rect, Shape, vec2};
use serde_json::json;
use soundcraft_model::{Clip, ClipId, Session, SourceAudio, SourceId};
use soundcraft_time::SampleRate;
use soundcraft_ui_egui::{Services, SoundApp, waveform};

const WAVE: Color32 = Color32::from_rgb(12, 12, 14);

/// The lines and meshes `f` paints across a 400×100 band on a 2x screen.
fn paint(samples_per_px: f64, f: impl Fn(&egui::Painter, &Session, Rect)) -> Vec<Shape> {
    let mut s = Session::new("t", SampleRate::HZ_48000);
    s.edit.zoom.samples_per_px = samples_per_px;
    let band = Rect::from_min_size(Pos2::ZERO, vec2(400.0, 100.0));
    let ctx = egui::Context::default();
    ctx.set_pixels_per_point(2.0);
    let mut out = ctx.run_ui(RawInput { screen_rect: Some(band), ..Default::default() }, |ui| f(ui.painter(), &s, band));
    out.textures_delta.clear();
    out.shapes.into_iter().map(|c| c.shape).filter(|s| matches!(s, Shape::Path(_) | Shape::Mesh(_))).collect()
}

fn draw(samples: Vec<f32>, samples_per_px: f64) -> Vec<Shape> {
    let clip = Clip::audio(ClipId(1), "c", SourceId(1), 0, 0, samples.len() as i64);
    let audio = SourceAudio::new(AudioBuffer { sample_rate: 48_000, channels: vec![samples] });
    paint(samples_per_px, |p, s, band| waveform::draw(waveform::Canvas { painter: p, s, tl: band }, &clip, &audio, 1, band, WAVE))
}

#[test]
fn a_take_draws_its_overview_while_it_records() {
    let blocks = vec![vec![(-0.5, 0.5); 100]];
    let shapes = paint(128.0, |p, s, band| waveform::draw_live(waveform::Canvas { painter: p, s, tl: band }, 1280.0, 128.0, &blocks, band, WAVE));
    let [Shape::Mesh(mesh)] = shapes.as_slice() else { panic!("{shapes:?}") };
    let span = |f: fn(&Pos2) -> f32| mesh.vertices.iter().map(|v| f(&v.pos)).fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(v), b.max(v)));
    let ((left, right), (top, bottom)) = (span(|p| p.x), span(|p| p.y));
    assert!((left - 10.0).abs() <= 1.0 && (right - 110.0).abs() <= 1.0, "drawn from {left} to {right}");
    assert!((top - 27.0).abs() <= 1.0 && (bottom - 73.0).abs() <= 1.0, "drawn from {top} to {bottom}");
}

#[test]
fn at_the_sample_level_the_waveform_is_a_line_through_the_samples() {
    let x: Vec<f32> = (0..200).map(|i| (i as f32 * 0.3).sin() * 0.8).collect();
    let shapes = draw(x.clone(), 0.25);
    let [Shape::Path(line)] = shapes.as_slice() else { panic!("{shapes:?}") };
    assert!(line.points.len() > 100);
    for p in &line.points {
        let i = (p.x / 4.0).round() as usize;
        assert!((p.x - i as f32 * 4.0).abs() < 1e-3 && (p.y - (50.0 - x[i] * 46.0)).abs() < 1e-3, "{p:?}");
    }
}

#[test]
fn zoomed_out_a_one_sample_spike_stays_a_point_wide() {
    let mut x = vec![0.0f32; 4800];
    x[1600] = 1.0;
    let shapes = draw(x, 8.0);
    let [Shape::Mesh(mesh)] = shapes.as_slice() else { panic!("{shapes:?}") };
    let tall: Vec<f32> = mesh.vertices.iter().filter(|v| v.pos.y < 40.0).map(|v| v.pos.x).collect();
    let (left, right) = tall.iter().fold((f32::MAX, f32::MIN), |(a, b), &x| (a.min(x), b.max(x)));
    assert!(right - left <= 1.0 && (199.0..=201.0).contains(&left), "spike drawn from {left} to {right}");
    assert!(mesh.vertices.iter().any(|v| v.pos.y < 5.0 && v.color == WAVE));
}

/// Waveform meshes drawn in a track's row, from `below` its top, once the app has settled.
fn waveforms(ctx: &egui::Context, app: &mut SoundApp, name: &str, below: f32) -> usize {
    let mut shapes = Vec::new();
    for _ in 0..2 {
        let raw = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0))), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
        });
        out.textures_delta.clear();
        shapes = out.shapes;
    }
    let id = app.engine.session().track_by_name(name).unwrap().id.0;
    let row = app.edit_layout.rows.iter().find(|(i, _)| *i == id).unwrap().1;
    let [x0, _, x1, _] = app.edit_layout.timeline;
    let lane = Rect::from_min_max(egui::pos2(x0, row[1] + below), egui::pos2(x1, row[3]));
    shapes.iter().filter(|c| matches!(&c.shape, Shape::Mesh(m) if m.vertices.iter().any(|v| lane.contains(v.pos)))).count()
}

#[test]
fn blocks_hide_waveforms_and_playlist_lanes_show_them() {
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    app.engine.execute("track.playlist_duplicate", &json!({"track": "Bass"})).unwrap();
    app.engine.execute("track.view", &json!({"tracks": ["Bass"], "view": "playlists"})).unwrap();
    app.engine.execute("track.view", &json!({"tracks": ["Snare"], "view": "blocks"})).unwrap();
    let main = app.engine.session().track_by_name("Bass").unwrap().height.points();
    let ctx = egui::Context::default();
    soundcraft_ui_egui::framework::install_headless(&ctx);
    assert!(waveforms(&ctx, &mut app, "Kick", 0.0) > 0);
    assert_eq!(waveforms(&ctx, &mut app, "Snare", 0.0), 0);
    assert!(waveforms(&ctx, &mut app, "Bass", main) > 0, "the alternate playlist's lane");
}

#[test]
fn overlapped_crossfades_show_the_outgoing_clip_too() {
    let mut app = SoundApp::new(soundcraft_engine::demo::demo_engine(), None, Services::default());
    app.engine.execute("edit.fades_create", &json!({"tracks": ["Bass"], "start": {"seconds": 18.2}, "end": {"seconds": 18.7}})).unwrap();
    app.engine.execute("view.zoom_set", &json!({"samples_per_px": 64})).unwrap();
    app.engine.execute("view.scroll", &json!({"to": {"seconds": 18.0}})).unwrap();
    let ctx = egui::Context::default();
    soundcraft_ui_egui::framework::install_headless(&ctx);
    let plain = waveforms(&ctx, &mut app, "Bass", 0.0);
    app.engine.execute("view.waveform_overlapped_crossfades", &json!({"value": true})).unwrap();
    assert_eq!(waveforms(&ctx, &mut app, "Bass", 0.0), plain + 1);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_session_waveform_refines_in_place_while_the_edit_tools_stay_available() {
    use soundcraft_engine::{Engine, edit, io};
    use soundcraft_model::{ChannelFormat, FileFormat, TrackKind};

    let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Progressive-Waveform").unwrap();
    let document = root.join("Waveform.scraft");
    let cache = root.join(".soundcraft-waveform-peaks");
    let mut s = Session::new("Waveform", SampleRate::HZ_48000);
    s.edit.zoom.samples_per_px = 256.0;
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Generated overview"));
    let samples: Vec<f32> = (0..65_536)
        .map(|i| {
            if i % 109 == 57 {
                0.875
            } else if i % 2 == 0 {
                0.125
            } else {
                -0.125
            }
        })
        .collect();
    let source =
        io::add_source(&mut s, "Needle and floor", AudioBuffer { sample_rate: 48_000, channels: vec![samples.clone()] }, None, FileFormat::Wav);
    let clip = Clip::audio(s.new_clip_id(), "Needle and floor", source, 4096, 0, samples.len() as i64);
    let initial = (clip.id, clip.start, clip.length);
    edit::place_clip(&mut s, track, clip);
    Engine::new(s).execute("session.save_as", &json!({"path": document})).unwrap();

    let mut app = SoundApp::new(Engine::default(), None, Services::default());
    let ctx = egui::Context::default();
    soundcraft_ui_egui::framework::install_headless(&ctx);
    let raw = || RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0))), ..Default::default() };
    for _ in 0..4 {
        let mut output = ctx.run_ui(raw(), |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
        });
        output.textures_delta.clear();
    }
    app.run("session.open", json!({"path": document})).unwrap();
    // Hold the actual worker job to give the editor a repeatable cold-cache interval.
    let delayed = app.engine.next_session_waveform().expect("a cold cache queues detailed peaks");
    assert!(!cache.exists());
    let positions =
        |app: &SoundApp| app.engine.session().track(track).unwrap().clips().iter().map(|clip| (clip.id, clip.start, clip.length)).collect::<Vec<_>>();

    let render = |app: &mut SoundApp| {
        let mut out = ctx.run_ui(raw(), |ui| app.ui(ui));
        out.textures_delta.clear();
        let row = app.edit_layout.rows.iter().find(|(id, _)| *id == track.0).unwrap().1;
        let [x0, _, x1, _] = app.edit_layout.timeline;
        let lane = Rect::from_min_max(Pos2::new(x0, row[1]), Pos2::new(x1, row[3])).expand(1.0);
        out.shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Mesh(mesh) if !mesh.vertices.is_empty() && mesh.vertices.iter().all(|v| lane.contains(v.pos)) => {
                    Some(mesh.vertices.iter().map(|v| v.pos).collect::<Vec<_>>())
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    render(&mut app);
    let coarse = render(&mut app);
    assert!(!coarse.is_empty(), "coarse waveform is visible");
    let audio = app.engine.session().pool.get(source).unwrap();
    assert_eq!(audio.channel(0).unwrap(), samples);
    assert!(app.engine.session_waveform(audio).is_empty());
    assert_eq!(positions(&app), [initial]);

    app.run("edit.separate", json!({"tracks": [track.0], "at": 24_576})).unwrap();
    assert_eq!(positions(&app).len(), 2, "Separate works before detail is ready");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(positions(&app), [initial]);

    let built = std::thread::spawn(move || delayed.build().unwrap()).join().unwrap();
    app.engine.install_session_waveform(built);
    let precise = render(&mut app);
    assert!(!precise.is_empty());
    assert_ne!(precise, coarse, "detailed peaks replaced the waveform mesh in the same clip");
    assert_eq!(positions(&app), [initial]);
    assert!(!app.engine.is_dirty());
    assert!(cache.exists());

    // On a second cold open the normal frame loop schedules and publishes a fresh waveform.
    std::fs::remove_dir_all(&cache).unwrap();
    app.run("session.open", json!({"path": document})).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let mut output = ctx.run_ui(raw(), |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
        });
        output.textures_delta.clear();
        let audio = app.engine.session().pool.get(source).unwrap();
        if !app.engine.session_waveform(audio).is_empty() {
            assert_eq!(app.engine.session_waveform(audio)[0], craft_audio::peaks::Peaks::build(&samples));
            break;
        }
        assert!(std::time::Instant::now() < deadline, "normal application frame did not receive detailed peaks");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(positions(&app), [initial]);
    std::fs::remove_dir_all(root).unwrap();
}
