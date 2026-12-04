//! Window › Video (the picture at the playhead, sized to the movie's aspect, optional timecode
//! burn-in) and Window › Video Universe (the whole Video track as a strip; click to locate).

use crate::SoundApp;
use crate::theme::{Tokens, mono, regular};
use crate::video_track::{MovieKey, Picture, movie_secs, online, picture_at};
use egui::{Align2, Color32, Rect, Sense, pos2, vec2};
use serde_json::json;
use soundcraft_model::{ClipContent, Session, TrackKind};
use soundcraft_time::{FrameRate, TimeFormat};

pub fn show(app: &mut SoundApp, ctx: &egui::Context) {
    if app.ui.show_video {
        video(app, ctx);
    } else {
        app.video.break_presentation_span();
    }
    if app.ui.show_video_universe {
        universe(app, ctx);
    }
}

fn video_status_text(app: &SoundApp, pic: Option<&Picture<'_>>) -> String {
    match pic {
        Some(Picture { path: Err(why), .. }) => (*why).to_owned(),
        Some(picture) => match app.video.info(picture.key) {
            Some(Ok(i)) => format!("{}x{}  {:.3} fps  {}", i.width, i.height, i.frame_rate, i.codec_detail),
            Some(Err(e)) => e.clone(),
            None => "opening…".into(),
        },
        None => String::new(),
    }
}

fn frame_rate_mismatch(picture: (u32, u32), timecode: FrameRate) -> bool {
    let (num, den) = timecode.rational();
    i64::from(picture.0) * den != i64::from(picture.1) * num
}

fn main_picture_selector(app: &mut SoundApp, ui: &mut egui::Ui, s: &Session) {
    let current = soundcraft_engine::cmd::main_video_track(s);
    let tracks = s.tracks.iter().filter(|track| track.kind == TrackKind::Video);
    if current.is_none() && tracks.clone().nth(1).is_none() {
        return;
    }
    let auto = crate::localization::text("Automatic");
    let label = current.and_then(|id| s.track(id)).map_or(auto, |track| track.name.as_str());
    let mut choice = current;
    egui::ComboBox::from_label(crate::localization::text("Main picture track")).selected_text(label).show_ui(ui, |ui| {
        ui.selectable_value(&mut choice, None, auto);
        for track in tracks {
            ui.selectable_value(&mut choice, Some(track.id), &track.name);
        }
    });
    if choice != current {
        let _ = app.run("video.main_track", json!({"track": choice}));
    }
}

fn draw_video_surface(app: &SoundApp, painter: &egui::Painter, img: Rect, pic: Option<&Picture<'_>>, on: bool) {
    let msg = if !on {
        Some(crate::localization::text("Video Track Offline").to_string())
    } else {
        match pic {
            None => None,
            Some(Picture { path: Err(why), .. }) => Some(crate::localization::text(why).to_string()),
            Some(picture) => match (app.video.current(picture.key), app.video.current_error(picture.key)) {
                (Some(tex), _) => {
                    painter.image(tex.id(), img, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                    None
                }
                (None, Some(e)) => Some(crate::localization::text(e).to_string()),
                (None, None) => match app.video.info(picture.key) {
                    Some(Err(e)) => Some(crate::localization::text(e).to_string()),
                    _ => None,
                },
            },
        }
    };
    if let Some(m) = msg {
        painter.text(img.center(), Align2::CENTER_CENTER, m, regular(12.0), Color32::from_gray(170));
    }
}

fn video(app: &mut SoundApp, ctx: &egui::Context) {
    app.video.poll(ctx);
    let pos = app.position();
    let s = app.engine.session_arc();
    let pic = picture_at(&s, pos);
    let on = online(&s);
    let active_picture = pic.as_ref().filter(|pic| on && pic.path.is_ok());
    if let Some(picture) = active_picture
        && let Ok(path) = picture.path
    {
        app.video.request_frame(ctx, picture.key, path, picture.target.secs_at(pos), picture.fps);
    }
    let rate_mismatch =
        active_picture.and_then(|picture| app.video.nominal_frame_rate(picture.key)).is_some_and(|rate| frame_rate_mismatch(rate, s.frame_rate));
    let aspect = pic
        .as_ref()
        .and_then(|picture| app.video.info(picture.key).and_then(|i| i.as_ref().ok()).map(|i| i.display_aspect() as f32))
        .or_else(|| first_movie_aspect(&s))
        .unwrap_or(16.0 / 9.0)
        .clamp(0.2, 5.0);
    let mut open = true;
    let mut burn = app.ui.video_burn_in;
    let playing = app.is_playing();
    let window = egui::Window::new(crate::localization::text("Video"))
        .id(egui::Id::unique("Video"))
        .open(&mut open)
        .default_size(vec2(480.0, 480.0 / aspect + 28.0))
        .resizable(true)
        .show(ctx, |ui| {
            if playing && on {
                app.video.advance_presentation(pos, active_picture.map(|picture| picture.target));
                if active_picture.is_some() {
                    // The video preview needs presentation opportunities at the display refresh
                    // rate, even when the Edit window meters only ask for 30 updates per second.
                    ctx.request_repaint();
                }
            } else {
                app.video.break_presentation_span();
            }
            main_picture_selector(app, ui, &s);
            ui.horizontal_wrapped(|ui| {
                crate::widgets::checkbox(ui, &mut burn, crate::localization::text("Timecode burn-in"));
                let text = video_status_text(app, pic.as_ref());
                ui.label(egui::RichText::new(text).font(regular(10.5)).color(Color32::from_gray(150)));
                if rate_mismatch {
                    let warning = crate::localized_format!("Frame rate mismatch · session {rate} fps", rate = s.frame_rate.label());
                    ui.label(egui::RichText::new(warning).font(regular(10.5)).color(Tokens::current().meter_yellow));
                }
            });
            ui.horizontal_wrapped(|ui| {
                let count = app.video.missed_frames();
                let status = crate::localized_format!("Missed video frames: {count}", count = count);
                let response = ui.label(&status).on_hover_text(crate::localization::text(
                    "Counts frames that passed their presentation deadline during playback in this window. The count clears when playback starts.",
                ));
                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, &status));
                ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
                if ui.button(crate::localization::text("Reset missed frames")).clicked() {
                    app.video.reset_presentation();
                    ctx.request_repaint();
                }
            });
            let avail = ui.available_rect_before_wrap();
            let (r, _) = ui.allocate_exact_size(avail.size().max(vec2(64.0, 36.0)), Sense::hover());
            let painter = ui.painter_at(r);
            painter.rect_filled(r, 0.0, Color32::BLACK);
            // Fit the picture inside the area, keeping its aspect.
            let (mut w, mut h) = (r.width(), r.width() / aspect);
            if h > r.height() {
                h = r.height();
                w = h * aspect;
            }
            let img = Rect::from_center_size(r.center(), vec2(w, h));
            draw_video_surface(app, &painter, img, pic.as_ref(), on);
            if playing && active_picture.is_some() && ui.is_rect_visible(img) && !ctx.will_discard() {
                app.video.mark_presented(pos);
            }
            if burn {
                let tc = s.format_position(pos, TimeFormat::Timecode);
                let size = (h / 12.0).clamp(10.0, 36.0);
                let galley = painter.layout_no_wrap(tc, mono(size), Color32::WHITE);
                let at = pos2(img.center().x - galley.size().x / 2.0, img.max.y - galley.size().y - size * 0.6);
                painter.rect_filled(Rect::from_min_size(at, galley.size()).expand2(vec2(6.0, 2.0)), 2.0, Color32::from_black_alpha(200));
                painter.galley(at, galley, Color32::WHITE);
            }
        });
    if !open || !window.is_some_and(|window| window.inner.is_some()) {
        app.video.break_presentation_span();
    }
    app.ui.video_burn_in = burn;
    if !open {
        app.ui.show_video = false;
    }
}

/// Timeline position of strip coordinate `x` (the strip spans `left`..`left + width` and samples
/// 0..`end`), clamped to the start of the clip being drawn.
fn strip_position(x: f32, left: f32, width: f32, end: i64, clip_start: i64) -> i64 {
    (((x - left) / width * end as f32) as i64).max(clip_start)
}

fn first_movie_aspect(s: &soundcraft_model::Session) -> Option<f32> {
    s.videos.first().map(|v| v.aspect() as f32)
}

/// Most thumbnails one clip draws in the Video Universe strip: 8 pt each, so more than the
/// widest strip holds.
const MAX_UNIVERSE_THUMBS: usize = 1 << 12;

/// Left edges of the thumbnails of a clip starting at `clip_x` (each `tw` wide) that lie in
/// `shown_min..shown_max`. The index and position are worked out in `f64`: an `f32` this far from
/// the origin (a clip starting a billion points left) cannot step by a thumbnail's width.
fn thumb_xs(clip_x: f32, shown_min: f32, shown_max: f32, tw: f32) -> impl Iterator<Item = f32> {
    let (origin, tw) = (f64::from(clip_x), f64::from(tw));
    // Nothing of the clip is in view when the shown span is empty (or inverted).
    let empty = shown_max <= shown_min;
    let first = ((f64::from(shown_min) - origin) / tw).floor().max(0.0);
    let count = if empty { 0 } else { ((f64::from(shown_max) - origin) / tw - first).ceil().max(0.0) as usize };
    (0..count.min(MAX_UNIVERSE_THUMBS)).map(move |i| (origin + (first + i as f64) * tw) as f32)
}

fn universe(app: &mut SoundApp, ctx: &egui::Context) {
    app.video.poll(ctx);
    let s = app.engine.session_arc();
    let pos = app.position();
    let mut open = true;
    let mut locate = None;
    egui::Window::new(crate::localization::text("Video Universe"))
        .id(egui::Id::unique("Video Universe"))
        .open(&mut open)
        .default_size(vec2(640.0, 90.0))
        .resizable(true)
        .show(ctx, |ui| {
            let avail = ui.available_rect_before_wrap();
            let (r, resp) = ui.allocate_exact_size(vec2(avail.width().max(120.0), 64.0), Sense::click_and_drag());
            let painter = ui.painter_at(r);
            painter.rect_filled(r, 0.0, Color32::from_rgb(14, 14, 15));
            let end = s.content_end().max(s.sample_rate.samples(10.0)).max(1);
            let x_at = |at: i64| r.min.x + r.width() * (at as f32 / end as f32);
            let on = online(&s);
            let track = soundcraft_engine::cmd::main_video_track(&s)
                .and_then(|id| s.track(id))
                .or_else(|| s.tracks.iter().find(|track| track.kind == TrackKind::Video));
            let Some(track) = track else {
                painter.text(
                    r.center(),
                    Align2::CENTER_CENTER,
                    crate::localization::text("No Video track — File › Import › Video…"),
                    regular(11.0),
                    Color32::from_gray(150),
                );
                return;
            };
            let ppp = ctx.pixels_per_point();
            for c in track.clips() {
                let ClipContent::Video { source, offset } = c.content else { continue };
                let Some(v) = s.video(source) else { continue };
                let key = MovieKey::new(source, &v.path);
                let cr = Rect::from_min_max(pos2(x_at(c.start), r.min.y + 4.0), pos2(x_at(c.end()).max(x_at(c.start) + 2.0), r.max.y - 4.0));
                painter.rect_filled(cr, 0.0, Color32::from_rgb(30, 30, 34));
                if !on || v.offline.is_some() {
                    continue;
                }
                let tw = (cr.height() * v.aspect() as f32).max(8.0);
                let hpx = ((cr.height() * ppp / 16.0).ceil() * 16.0).clamp(16.0, 256.0) as u32;
                // Only the thumbnails inside the strip, counted rather than stepped: a clip starting
                // far left of it has an edge so large that adding a thumbnail's width wouldn't move it.
                let shown = cr.intersect(r);
                for x in thumb_xs(cr.min.x, shown.min.x, shown.max.x, tw) {
                    let secs = movie_secs(&s, c.start, offset, strip_position(x, r.min.x, r.width(), end, c.start)).max(0.0);
                    if let Some(tex) = app.video.thumb(ctx, key, &v.path, secs, hpx) {
                        let tr = Rect::from_min_size(pos2(x, cr.min.y), vec2(tw, cr.height()));
                        let vis = tr.intersect(cr);
                        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2((vis.width() / tw).clamp(0.0, 1.0), 1.0));
                        painter.image(tex.id(), vis, uv, Color32::WHITE);
                    }
                }
            }
            // The Edit window's visible range and the playhead.
            let spp = s.edit.zoom.samples_per_px.max(1e-6);
            let vs = s.edit.zoom.scroll.max(0);
            let ve = vs.saturating_add((spp * f64::from(ui.ctx().content_rect().width())) as i64);
            let view = Rect::from_min_max(pos2(x_at(vs), r.min.y + 1.0), pos2(x_at(ve).min(r.max.x), r.max.y - 1.0));
            painter.rect_stroke(view, 0.0, egui::Stroke::new(1.0, Color32::from_rgb(230, 200, 80)), egui::StrokeKind::Inside);
            let px = x_at(pos);
            painter.line_segment([pos2(px, r.min.y), pos2(px, r.max.y)], egui::Stroke::new(1.5, Color32::from_rgb(240, 240, 240)));
            if (resp.clicked() || resp.dragged())
                && let Some(p) = resp.interact_pointer_pos()
            {
                locate = Some((((p.x - r.min.x) / r.width()).clamp(0.0, 1.0) * end as f32) as i64);
            }
        });
    if let Some(at) = locate {
        let _ = app.run("transport.locate", json!({"at": at}));
        let _ = app.run("edit.select", json!({"start": at, "end": at}));
    }
    if !open {
        app.ui.show_video_universe = false;
    }
}

#[cfg(test)]
mod tests {
    use super::{frame_rate_mismatch, strip_position, thumb_xs};
    use soundcraft_time::FrameRate;

    #[test]
    fn frame_rate_mismatch_compares_fractional_rates_and_ignores_drop_frame_numbering() {
        assert!(frame_rate_mismatch((24, 1), FrameRate::Fps25));
        assert!(!frame_rate_mismatch((2_400, 100), FrameRate::Fps24));
        assert!(!frame_rate_mismatch((48_000, 2_002), FrameRate::Fps23_976));
        assert!(frame_rate_mismatch((23_976, 1_000), FrameRate::Fps23_976));
        assert!(frame_rate_mismatch((24_000, 1_001), FrameRate::Fps24));
        assert!(!frame_rate_mismatch((60_000, 2_002), FrameRate::Fps29_97Drop));
        assert!(!frame_rate_mismatch((60_000, 1_001), FrameRate::Fps59_94Drop));
        assert!(frame_rate_mismatch((60, 1), FrameRate::Fps59_94));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn matching_the_timecode_rate_clears_the_warning_and_keeps_the_picture() {
        use egui_kittest::{Harness, kittest::Queryable};
        use serde_json::json;
        use std::time::{Duration, Instant};

        const WARNING: &str = "Frame rate mismatch · session 25 fps";
        let path = std::env::temp_dir().join(format!("soundcraft-rate-mismatch-{}.mp4", std::process::id()));
        struct TestMovie(std::path::PathBuf);
        impl Drop for TestMovie {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let file = TestMovie(path);
        let movie = soundcraft_video::synth::h264_mp4(6, 2).unwrap();
        std::fs::write(&file.0, movie).unwrap();
        let mut engine = soundcraft_engine::Engine::default();
        engine.execute("file.import_video", &json!({"path": file.0.to_string_lossy(), "at": 0})).unwrap();
        engine.execute("setup.session", &json!({"frame_rate": "25"})).unwrap();
        engine.execute("view.ruler", &json!({"ruler": "timecode", "visible": true})).unwrap();
        let key = super::picture_at(engine.session(), 0).unwrap().key;
        let mut app = crate::SoundApp::new(engine, None, crate::Services::default());
        crate::menus::invoke_menu(&mut app, "window.video", "Window > Video");
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(960.0, 720.0))
            .build_ui_state(|ui, app| super::show(app, &ui.ctx().clone()), app);
        let wait_for_frame = |h: &mut Harness<'_, crate::SoundApp>, previous| {
            let deadline = Instant::now() + Duration::from_secs(4);
            while h.state().video.frames_shown <= previous && Instant::now() < deadline {
                h.step();
                std::thread::sleep(Duration::from_millis(2));
            }
            assert!(h.state().video.frames_shown > previous, "the movie worker should present a frame");
        };
        wait_for_frame(&mut h, 0);
        h.run_steps(2);
        h.get_by_label(WARNING);
        let texture = h.state().video.current(key).unwrap().id();
        let shown = h.state().video.frames_shown;

        h.state_mut().run("setup.session", json!({"frame_rate": "24"})).unwrap();
        h.run_steps(2);
        assert!(h.query_by_label(WARNING).is_none());
        assert_eq!(h.state().video.current(key).unwrap().id(), texture);
        assert_eq!(h.state().video.frames_shown, shown);

        h.state_mut().run("edit.select", json!({"start": 4_000})).unwrap();
        wait_for_frame(&mut h, shown);
        assert!(h.query_by_label(WARNING).is_none());
        assert_eq!(h.state().video.current(key).unwrap().id(), texture);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn choosing_the_lower_main_picture_track_changes_the_preview_without_reordering_lanes() {
        use egui_kittest::{Harness, kittest::Queryable};

        struct Pictures(std::path::PathBuf);
        impl Drop for Pictures {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Pictures(std::env::temp_dir().join(format!("sc-main-picture-{}", std::process::id())));
        std::fs::create_dir_all(&dir.0).unwrap();
        let lower_file = dir.0.join("Lower picture.mp4");
        let upper_file = dir.0.join("Upper picture.mov");
        std::fs::write(&lower_file, soundcraft_video::synth::h264_mp4(6, 2).unwrap()).unwrap();
        std::fs::write(&upper_file, soundcraft_video::synth::mjpeg_mov(4).unwrap()).unwrap();
        let mut engine = soundcraft_engine::Engine::default();
        engine.execute("file.import_video", &super::json!({"path": lower_file})).unwrap();
        let lower = super::picture_at(engine.session(), 0).unwrap().key;
        engine.execute("file.import_video", &super::json!({"path": upper_file})).unwrap();
        let upper = super::picture_at(engine.session(), 0).unwrap().key;
        let tracks = engine.session().tracks.clone();

        let mut app = crate::SoundApp::new(engine, None, crate::Services::default());
        crate::menus::invoke_menu(&mut app, "window.video", "Window > Video");
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(960.0, 720.0)).build_ui_state(
            |ui, app: &mut crate::SoundApp| {
                let s = app.engine.session_arc();
                if let Some(picture) = super::picture_at(&s, 0)
                    && app.video.current(picture.key).is_none()
                    && let Ok(path) = picture.path
                {
                    app.video.deliver_test_frame(ui.ctx(), picture.key, path, 0.0);
                }
                super::show(app, ui.ctx());
            },
            app,
        );
        h.run_steps(2);
        assert!(h.state().video.current(upper).is_some());
        let open_choice = |h: &mut Harness<'_, crate::SoundApp>| {
            h.get_by_role_and_label(egui::Role::ComboBox, "Main picture track").focus();
            h.run_steps(2);
            h.key_press(egui::Key::Enter);
            h.run_steps(2);
        };
        open_choice(&mut h);
        h.get_by_label("Lower picture").click();
        h.run_steps(2);
        assert!(h.state().video.current(lower).is_some());
        assert!(h.state().video.current(upper).is_none());
        assert_eq!(h.state().engine.session().tracks, tracks);

        open_choice(&mut h);
        h.get_by_label("Automatic").click();
        h.run_steps(2);
        assert!(h.state().video.current(upper).is_some());
        assert_eq!(h.state().engine.session().tracks, tracks);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_slow_video_presenter_counts_expired_frames_and_clears_with_the_keyboard_or_on_play() {
        use egui::accesskit::{Live, Role};
        use egui_kittest::{
            Harness,
            kittest::{NodeT, Queryable},
        };
        use serde_json::json;
        use soundcraft_time::Samples;

        struct TestMovie(std::path::PathBuf);
        impl Drop for TestMovie {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        // Original fixture generated by SoundCraft's 24 fps H.264 test movie writer.
        let movie = TestMovie(std::env::temp_dir().join(format!("soundcraft-missed-frames-{}.mp4", std::process::id())));
        std::fs::write(&movie.0, soundcraft_video::synth::h264_mp4(16, 2).unwrap()).unwrap();
        let path = movie.0.to_str().unwrap();
        let mut engine = soundcraft_engine::Engine::default();
        engine.execute("file.import_video", &json!({"path": path, "at": 0})).unwrap();
        let key = super::picture_at(engine.session(), 0).unwrap().key;
        let samples_per_frame = engine.session().sample_rate.samples(1.0 / 24.0);
        let mut app = crate::SoundApp::new(engine, None, crate::Services::default());
        crate::menus::invoke_menu(&mut app, "window.video", "Window > Video");
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(960.0, 720.0)).build_ui_state(
            |ui, app: &mut (crate::SoundApp, Option<f64>)| {
                if let Some(secs) = app.1.take() {
                    app.0.video.deliver_test_frame(ui.ctx(), key, path, secs);
                }
                super::show(&mut app.0, ui.ctx());
            },
            (app, Some(0.0)),
        );
        let report = |h: &Harness<'_, (crate::SoundApp, Option<f64>)>, count| {
            let label = format!("Missed video frames: {count}");
            let status = h.get_by_role_and_label(Role::Status, &label);
            assert_eq!(status.accesskit_node().live(), Live::Polite);
            assert_eq!(h.state().0.video.missed_frames(), count);
        };
        let paint_at = |h: &mut Harness<'_, (crate::SoundApp, Option<f64>)>, at: Samples, decoded: Option<f64>| {
            h.state_mut().0.engine.transport.position = at * samples_per_frame;
            h.state_mut().1 = decoded.map(|f| f / 24.0);
            h.run_steps(2);
        };

        h.state_mut().0.run("transport.play", json!({})).unwrap();
        h.state_mut().0.handle_transport(0.0);
        paint_at(&mut h, 0, None);
        paint_at(&mut h, 1, None);
        report(&h, 0); // Frame 1 is still eligible.
        paint_at(&mut h, 3, Some(1.0));
        report(&h, 2); // Frame 1 arrived late and frame 2 was skipped by the presenter.
        paint_at(&mut h, 3, Some(3.0));
        paint_at(&mut h, 4, None);
        report(&h, 2); // Drawing frame 3 in its interval satisfied its deadline.

        h.get_by_role_and_label(Role::Button, "Reset missed frames").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        report(&h, 0);
        paint_at(&mut h, 5, None);
        report(&h, 1);
        h.state_mut().0.run("transport.locate", json!({"at": 9 * samples_per_frame})).unwrap();
        h.state_mut().0.handle_transport(0.0);
        h.run_steps(2);
        report(&h, 1);
        h.state_mut().0.run("transport.stop", json!({})).unwrap();
        h.state_mut().0.handle_transport(0.0);
        h.run_steps(2);
        report(&h, 1);
        h.state_mut().0.run("transport.play", json!({})).unwrap();
        h.state_mut().0.handle_transport(0.0);
        h.run_steps(2);
        report(&h, 0);
    }

    #[test]
    fn thumbnails_of_a_clip_far_left_of_the_strip_are_evenly_spaced() {
        // 2^30 points left of the strip with 8 pt thumbnails: f32 steps of `first + i` here are 16 apart
        let xs: Vec<f32> = thumb_xs(-1_073_741_824.0, 0.0, 80.0, 8.0).collect();
        assert_eq!(xs.len(), 10);
        assert!(xs.windows(2).all(|w| w[1] - w[0] == 8.0), "{xs:?}");
        assert_eq!(xs[0], 0.0);
        // a clip inside the strip starts at its own edge
        assert_eq!(thumb_xs(10.0, 10.0, 34.0, 8.0).collect::<Vec<_>>(), vec![10.0, 18.0, 26.0]);
        // a clip ending left of the strip (the shown span is empty or inverted) draws none
        assert_eq!(thumb_xs(-10.0, 0.0, -1.0, 8.0).count(), 0);
        assert_eq!(thumb_xs(-10.0, 0.0, 0.0, 8.0).count(), 0);
    }

    // A 1024 px strip over 1_024_000 samples: 1000 samples per point, exact in f32.
    const LEFT: f32 = 100.0;
    const WIDTH: f32 = 1024.0;
    const END: i64 = 1_024_000;

    #[test]
    fn strip_position_is_the_timeline_position_for_clips_after_zero() {
        // A clip at 48_000 has its left edge at x = 148.
        assert_eq!(strip_position(148.0, LEFT, WIDTH, END, 48_000), 48_000);
        assert_eq!(strip_position(248.0, LEFT, WIDTH, END, 48_000), 148_000);
        let s = soundcraft_model::Session::default();
        let at = strip_position(148.0, LEFT, WIDTH, END, 48_000);
        assert_eq!(crate::video_track::movie_secs(&s, 48_000, 0, at), 0.0, "the clip's left edge shows the movie's first picture");
    }

    #[test]
    fn strip_position_is_unchanged_for_clips_at_or_before_zero() {
        assert_eq!(strip_position(100.0, LEFT, WIDTH, END, 0), 0);
        assert_eq!(strip_position(200.0, LEFT, WIDTH, END, 0), 100_000);
        // A clip at -48_000 starts left of the strip; positions before it clamp to its start.
        assert_eq!(strip_position(0.0, LEFT, WIDTH, END, -48_000), -48_000);
        assert_eq!(strip_position(52.0, LEFT, WIDTH, END, -48_000), -48_000);
        assert_eq!(strip_position(200.0, LEFT, WIDTH, END, -48_000), 100_000);
    }
}
