//! Window › Video (the picture at the playhead, sized to the movie's aspect, optional timecode
//! burn-in) and Window › Video Universe (the whole Video track as a strip; click to locate).

use crate::SoundApp;
use crate::theme::{Tokens, regular};
use crate::video_track::{MovieKey, Picture, movie_secs, online, picture_at};
use egui::{Align2, Color32, Rect, Sense, pos2, vec2};
use serde_json::json;
use soundcraft_model::{ClipContent, Session, TimelineAxis, Track, TrackKind};
use soundcraft_time::{FrameRate, Range, TimeFormat};

mod timecode_overlay;
pub use timecode_overlay::VideoTimecodeStyle;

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

fn picture_import_rate_control(app: &mut SoundApp, ui: &mut egui::Ui, s: &Session) {
    let text = crate::localization::text;
    let mut matches = soundcraft_engine::cmd::matches_picture_import_rate(s);
    ui.horizontal_wrapped(|ui| {
        if crate::widgets::checkbox(ui, &mut matches, text("Match imported picture rate")).changed() {
            let _ = app.run("video.import_rate", serde_json::json!({"match": matches}));
        }
        if matches {
            let status = soundcraft_engine::cmd::picture_import_rate(s).map_or_else(
                || text("The first movie sets the picture rate.").to_owned(),
                |rate| crate::localized_format!("Import rate: {rate} fps", rate = format!("{rate:.3}")),
            );
            let response = ui.label(&status);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, &status));
            ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
        }
    });
}

fn picture_raster_control(app: &mut SoundApp, ui: &mut egui::Ui, current: Option<(u32, u32)>) {
    let text = crate::localization::text;
    let label = |size| {
        if let Some((width, height)) = size {
            crate::localized_format!("{width} × {height}", width = width, height = height)
        } else {
            text("Automatic").to_owned()
        }
    };
    egui::ComboBox::from_label(text("Picture raster")).selected_text(label(current)).show_ui(ui, |ui| {
        for size in [None, Some((320, 180)), Some((640, 480)), Some((1280, 720)), Some((1920, 1080))] {
            if ui.selectable_label(size == current, label(size)).clicked() && size != current {
                let _ = app.run("video.picture_raster", serde_json::json!({"size":size}));
            }
        }
    });
}

fn picture_pull_control(app: &mut SoundApp, ui: &mut egui::Ui, s: &Session) {
    use soundcraft_engine::cmd::PicturePull;
    let text = crate::localization::text;
    let current = soundcraft_engine::cmd::picture_pull(s);
    let label = |pull| {
        text(match pull {
            PicturePull::Nominal => "Nominal speed",
            PicturePull::Up001 => "0.1% faster",
            PicturePull::Down001 => "0.1% slower",
            PicturePull::FilmTo25 => "24 to 25 fps",
            PicturePull::From25ToFilm => "25 to 24 fps",
        })
    };
    egui::ComboBox::from_label(text("Picture pull")).selected_text(label(current)).show_ui(ui, |ui| {
        for pull in PicturePull::ALL {
            if ui.selectable_label(current == pull, label(pull)).clicked() && current != pull {
                let _ = app.run("video.picture_pull", serde_json::json!({"rate":pull}));
            }
        }
    });
}

fn audio_pull_control(app: &mut SoundApp, ui: &mut egui::Ui, session: &Session) {
    use soundcraft_model::audio_pull::AudioPull;
    let text = crate::localization::text;
    let current = AudioPull::configured(session);
    let label = |pull| {
        text(match pull {
            AudioPull::Nominal => "Nominal audio speed",
            AudioPull::Up001 => "Pull audio up 0.1%",
            AudioPull::Down001 => "Pull audio down 0.1%",
        })
    };
    egui::ComboBox::from_label(text("Audio pull on next Play")).selected_text(label(current)).show_ui(ui, |ui| {
        for pull in AudioPull::ALL {
            if ui.selectable_label(current == pull, label(pull)).clicked() && current != pull {
                let _ = app.run("setup.audio_pull", serde_json::json!({"rate":pull}));
            }
        }
    });
}

fn viewing_color_space_control(app: &mut SoundApp, ui: &mut egui::Ui, current: soundcraft_video::convert::ViewingSpace) {
    use soundcraft_video::convert::ViewingSpace;
    let text = crate::localization::text;
    let label = |space| match space {
        ViewingSpace::Srgb => "sRGB",
        ViewingSpace::DisplayP3 => "Display P3",
    };
    egui::ComboBox::from_label(text("Viewing color space")).selected_text(label(current)).show_ui(ui, |ui| {
        for space in [ViewingSpace::Srgb, ViewingSpace::DisplayP3] {
            if ui.selectable_label(space == current, label(space)).clicked() && space != current {
                let _ = app.run("video.viewer_color_space", serde_json::json!({"space":space}));
            }
        }
    });
}

fn preview_quality_control(app: &mut SoundApp, ui: &mut egui::Ui, current: soundcraft_video::PreviewQuality) {
    use soundcraft_video::PreviewQuality;
    let text = crate::localization::text;
    let label = |quality| {
        text(match quality {
            PreviewQuality::Full => "Full",
            PreviewQuality::Draft => "Draft",
        })
    };
    egui::ComboBox::from_label(text("Picture quality")).selected_text(label(current)).show_ui(ui, |ui| {
        for quality in [PreviewQuality::Full, PreviewQuality::Draft] {
            if ui.selectable_label(quality == current, label(quality)).clicked() && quality != current {
                let _ = app.run("video.preview_quality", serde_json::json!({"quality":quality}));
            }
        }
    });
}

fn picture_processing_control(app: &mut SoundApp, ui: &mut egui::Ui) {
    use crate::localization::text;
    let mut accelerate = app.ui.video_accelerate;
    if ui.checkbox(&mut accelerate, text("Enable GPU Processing")).changed() {
        let _ = app.run(crate::video_track::PROCESSING_COMMAND, json!({"accelerated":accelerate}));
    }
    match app.video.processing(app.ui.video_accelerate) {
        crate::video_track::Processing::Software => {}
        crate::video_track::Processing::Pending => {
            ui.label(text("Waiting for GPU picture processing"));
        }
        crate::video_track::Processing::Accelerated(name) => {
            ui.label(crate::localized_format!("GPU picture processing on {device}", device = name));
        }
        crate::video_track::Processing::Fallback(reason) => {
            ui.label(crate::localized_format!("Using software picture processing ({reason})", reason = text(reason)));
        }
    }
}

fn video(app: &mut SoundApp, ctx: &egui::Context) {
    app.video.poll(ctx);
    let pos = app.picture_position();
    let s = app.engine.session_arc();
    let pic = picture_at(&s, pos);
    let raster = soundcraft_engine::cmd::picture_raster(&s);
    let space = soundcraft_engine::cmd::picture_viewing_space(&s);
    let quality = soundcraft_engine::cmd::picture_preview_quality(&s);
    let preview = crate::video_track::PreviewOptions { raster, space, quality, accelerate: app.ui.video_accelerate };
    let on = online(&s);
    let active_picture = pic.as_ref().filter(|pic| on && pic.path.is_ok());
    if let Some(picture) = active_picture
        && let Ok(path) = picture.path
    {
        app.video.request_frame(ctx, picture.key, path, picture.target.secs_at(pos), picture.fps, preview);
    }
    let rate_mismatch =
        active_picture.and_then(|picture| app.video.nominal_frame_rate(picture.key)).is_some_and(|rate| frame_rate_mismatch(rate, s.frame_rate));
    let aspect = raster
        .map(|(width, height)| width as f32 / height as f32)
        .or_else(|| {
            pic.as_ref()
                .and_then(|picture| app.video.info(picture.key).and_then(|i| i.as_ref().ok()).map(|i| i.display_aspect() as f32))
                .or_else(|| first_movie_aspect(&s))
        })
        .unwrap_or(16.0 / 9.0)
        .clamp(0.2, 5.0);
    let mut open = true;
    let mut burn = app.ui.video_burn_in;
    let mut timecode_style = app.ui.video_timecode_style;
    let mut always_on_top = app.ui.video_always_on_top;
    let mut stretch = app.ui.video_stretch_picture;
    let modal_open = app.ui.show_preferences || app.dialogs.open_name().is_some();
    let order = if always_on_top && !modal_open { egui::Order::Foreground } else { egui::Order::Middle };
    let linked = app.picture_link_playing();
    let reference = if linked.is_some() { None } else { app.picture_reference_status() };
    let playing = linked.unwrap_or_else(|| reference.map_or_else(|| app.is_playing(), |(_, locked)| locked.is_some()));
    let window = egui::Window::new(crate::localization::text("Video"))
        .id(egui::Id::unique("Video"))
        .open(&mut open)
        .order(order)
        .default_size(vec2(640.0, 640.0 / aspect + 28.0))
        .min_width(480.0)
        .min_height(520.0)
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
            picture_import_rate_control(app, ui, &s);
            ui.horizontal_wrapped(|ui| {
                crate::widgets::checkbox(ui, &mut burn, crate::localization::text("Timecode burn-in"));
                ui.checkbox(&mut always_on_top, crate::localization::text("Keep Video on top"));
                let text = video_status_text(app, pic.as_ref());
                ui.label(egui::RichText::new(text).font(regular(10.5)).color(Color32::from_gray(150)));
                if rate_mismatch {
                    let warning = crate::localized_format!("Frame rate mismatch · session {rate} fps", rate = s.frame_rate.label());
                    ui.label(egui::RichText::new(warning).font(regular(10.5)).color(Tokens::current().meter_yellow));
                }
            });
            if burn {
                timecode_style.controls(ui);
            }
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
            let text = crate::localization::text;
            egui::ComboBox::from_label(text("Picture scaling")).selected_text(text(if stretch { "Stretch" } else { "Fit" })).show_ui(ui, |ui| {
                ui.selectable_value(&mut stretch, false, text("Fit"));
                ui.selectable_value(&mut stretch, true, text("Stretch"));
            });
            let mut external = app.picture_reference_enabled();
            if ui.checkbox(&mut external, text("Reference Picture to Linear Timecode")).changed() {
                let _ = app.run("video.picture_ltc_reference", json!({"value":external}));
            }
            if let Some((status, locked)) = reference {
                let label = locked.map_or_else(
                    || text(status).to_owned(),
                    |at| crate::localized_format!("Picture reference locked at {address}", address = s.format_position(at, TimeFormat::Timecode)),
                );
                ui.label(label);
            }
            picture_raster_control(app, ui, raster);
            picture_pull_control(app, ui, &s);
            audio_pull_control(app, ui, &s);
            viewing_color_space_control(app, ui, space);
            #[cfg(not(target_arch = "wasm32"))]
            crate::video_output::controls(app, ui);
            preview_quality_control(app, ui, quality);
            picture_processing_control(app, ui);
            ui.horizontal(|ui| {
                let mut frames = soundcraft_engine::cmd::picture_start_buffer(&s);
                let label = ui.label(text("Picture start buffer (frames)"));
                let response =
                    ui.add(egui::DragValue::new(&mut frames).range(0..=soundcraft_engine::cmd::MAX_PICTURE_START_BUFFER)).labelled_by(label.id);
                if response.changed() {
                    let _ = app.run("video.start_buffer", serde_json::json!({"frames":frames}));
                }
            });

            let avail = ui.available_rect_before_wrap();
            // Keep a usable picture even when the controls above use most of a short window.
            let (r, _) = ui.allocate_exact_size(avail.size().max(vec2(320.0, 240.0)), Sense::hover());
            let painter = ui.painter_at(r);
            painter.rect_filled(r, 0.0, Color32::BLACK);
            let img = if stretch {
                r
            } else {
                let h = (r.width() / aspect).min(r.height());
                Rect::from_center_size(r.center(), vec2(h * aspect, h))
            };
            draw_video_surface(app, &painter, img, pic.as_ref(), on);
            if playing && active_picture.is_some() && ui.is_rect_visible(img) && !ctx.will_discard() {
                app.video.mark_presented(pos);
            }
            if burn {
                let tc = s.format_position(pos, TimeFormat::Timecode);
                timecode_style.draw(ui, &painter, img, tc);
            }
        });
    if !open || window.is_none_or(|window| window.inner.is_none()) {
        app.video.break_presentation_span();
    }
    app.ui.video_burn_in = burn;
    app.ui.video_timecode_style = timecode_style;
    app.ui.video_always_on_top = always_on_top;
    app.ui.video_stretch_picture = stretch;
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

fn picture_bounds(track: &Track, selected: Range) -> Option<Range> {
    track
        .clips()
        .iter()
        .filter(|clip| clip.is_video())
        .map(|clip| clip.range())
        .filter(|clip| if selected.is_empty() { clip.contains(selected.start) } else { clip.overlaps(&selected) })
        .reduce(|span, clip| Range::new(span.start.min(clip.start), span.end.max(clip.end)))
}

fn universe(app: &mut SoundApp, ctx: &egui::Context) {
    app.video.poll(ctx);
    let s = app.engine.session_arc();
    let pos = app.position();
    let mut open = true;
    let mut locate = None;
    let mut set_range = None;
    let mut fit = None;
    let [left, _, right, _] = app.edit_layout.timeline;
    let width = right - left;
    let width = if width.is_finite() && width > 0.0 { width } else { ctx.content_rect().width() };
    egui::Window::new(crate::localization::text("Video Universe"))
        .id(egui::Id::unique("Video Universe"))
        .open(&mut open)
        .default_size(vec2(640.0, 90.0))
        .resizable(true)
        .show(ctx, |ui| {
            let avail = ui.available_rect_before_wrap();
            let (r, resp) = ui.allocate_exact_size(vec2(avail.width().max(120.0), 64.0), Sense::click_and_drag());
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Group, true, crate::localization::text("Video overview")));
            let painter = ui.painter_at(r);
            painter.rect_filled(r, 0.0, Color32::from_rgb(14, 14, 15));
            let end = s.content_end().max(s.sample_rate.samples(10.0)).max(1);
            let x_at = |at: i64| r.min.x + r.width() * (at as f32 / end as f32);
            let at_x = |x: f32| strip_position(x.clamp(r.min.x, r.max.x), r.min.x, r.width(), end, 0);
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
            let anchor_id = resp.id.with("range_anchor");
            if resp.drag_started_by(egui::PointerButton::Primary)
                && let Some(origin) = ui.input(|i| i.pointer.press_origin())
            {
                ui.data_mut(|data| data.insert_temp(anchor_id, at_x(origin.x)));
            }
            let mut selected = if s.edit.link_timeline_edit { s.edit.selection } else { s.edit.timeline_selection };
            if (resp.dragged_by(egui::PointerButton::Primary) || resp.drag_stopped_by(egui::PointerButton::Primary))
                && let Some(anchor) = ui.data(|data| data.get_temp::<i64>(anchor_id))
                && let Some(pointer) = resp.interact_pointer_pos().or_else(|| ui.input(|i| i.pointer.latest_pos()))
            {
                let at = at_x(pointer.x);
                let start = anchor.min(at);
                let end = anchor.max(at);
                let scene = |at| track.clips().iter().find(|clip| clip.is_video() && clip.range().contains(at));
                selected = Range::new(scene(start).map_or(start, |clip| clip.start.max(0)), scene(end).map_or(end, |clip| clip.end()));
                if resp.drag_stopped_by(egui::PointerButton::Primary) {
                    set_range = Some(selected);
                }
            }
            if resp.drag_stopped() {
                ui.data_mut(|data| data.remove::<i64>(anchor_id));
            }
            if resp.clicked()
                && let Some(pointer) = resp.interact_pointer_pos()
            {
                let at = at_x(pointer.x);
                if resp.double_clicked() {
                    fit = picture_bounds(track, Range::new(at, at));
                }
                if fit.is_none() {
                    locate = Some(at);
                }
            }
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
            let axis = TimelineAxis::new(&s);
            let ve = axis.unproject(axis.project(vs) + spp * f64::from(width));
            let view = Rect::from_min_max(pos2(x_at(vs), r.min.y + 1.0), pos2(x_at(ve), r.max.y - 1.0)).intersect(r);
            if view.is_positive() {
                painter.rect_stroke(view, 0.0, egui::Stroke::new(1.0, Color32::from_rgb(230, 200, 80)), egui::StrokeKind::Inside);
            }
            if !selected.is_empty() {
                let t = Tokens::current();
                let area = Rect::from_min_max(pos2(x_at(selected.start), r.min.y), pos2(x_at(selected.end), r.max.y)).intersect(r);
                if area.is_positive() {
                    painter.rect_filled(area, 0.0, t.accent.gamma_multiply(0.25));
                    painter.rect_stroke(area, 0.0, egui::Stroke::new(2.0, t.accent), egui::StrokeKind::Inside);
                }
            }
            let px = x_at(pos);
            painter.line_segment([pos2(px, r.min.y), pos2(px, r.max.y)], egui::Stroke::new(1.5, Color32::from_rgb(240, 240, 240)));
            ui.horizontal_wrapped(|ui| {
                let mut start = selected.start;
                let mut end = selected.end;
                let label = ui.label(crate::localization::text("Range start (samples)"));
                let changed = ui.add(egui::DragValue::new(&mut start).range(0..=end)).labelled_by(label.id).changed();
                let label = ui.label(crate::localization::text("Range end (samples)"));
                if ui.add(egui::DragValue::new(&mut end).range(start..=soundcraft_time::MAX_POSITION)).labelled_by(label.id).changed() || changed {
                    set_range = Some(Range::new(start, end));
                }
                let bounds = picture_bounds(track, Range::new(start, end));
                if ui.add_enabled(bounds.is_some(), egui::Button::new(crate::localization::text("Fit Picture to Edit"))).clicked() {
                    fit = bounds;
                }
            });
        });
    if let Some(range) = set_range {
        let _ = app.run("edit.select_timeline", json!({"start": range.start, "end": range.end}));
    }
    if let Some(at) = locate {
        let _ = app.run("transport.locate", json!({"at": at}));
        let _ = app.run("edit.select", json!({"start": at, "end": at}));
    }
    if let Some(range) = fit
        && app.run("view.zoom_to_range", json!({"start": range.start, "end": range.end, "width_px": width})).is_ok()
    {
        app.ui.status = crate::localization::text("Picture fitted to the Edit timeline").to_owned();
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
    fn keeping_video_on_top_preserves_its_layer_when_the_big_counter_gains_focus() {
        use egui::{Event, Id, Key, LayerId, Modifiers, Order, PointerButton, pos2, vec2};
        use egui_kittest::{Harness, kittest::Queryable};

        let mut app = crate::SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        app.ui.show_video = true;
        app.ui.show_big_counter = true;
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(vec2(1600.0, 900.0))
            .build_ui_state(
                |ui, app| {
                    crate::panels::floating(app, ui.ctx());
                    super::show(app, ui.ctx());
                },
                app,
            );
        h.run_steps(3);

        let video = Id::unique("Video");
        let counter = Id::unique("Big Counter");
        let counter_layer = LayerId::new(Order::Middle, counter);
        h.ctx.move_to_top(counter_layer);
        h.run_steps(2);
        let area = |h: &Harness<'_, crate::SoundApp>, id| h.ctx.memory(|m| m.area_rect(id).unwrap());
        let video_rect = area(&h, video);
        let counter_rect = area(&h, counter);
        let grab = counter_rect.min + vec2(25.0, 12.0);
        let to = pos2(video_rect.right() - 140.0, video_rect.top() + 88.0);
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        h.event(Event::PointerMoved(grab));
        h.run_steps(1);
        h.event(button(grab, true));
        h.run_steps(1);
        h.event(Event::PointerMoved(to));
        h.run_steps(1);
        h.event(button(to, false));
        h.run_steps(2);

        let counter_rect = area(&h, counter);
        let overlap = video_rect.intersect(counter_rect);
        assert!(overlap.is_positive());
        let above_picture = overlap.center();
        let focus = pos2(counter_rect.right() - 36.0, counter_rect.top() + 12.0);
        assert!(counter_rect.contains(focus) && !video_rect.contains(focus));
        let focus_counter = |h: &mut Harness<'_, crate::SoundApp>| {
            h.event(Event::PointerMoved(focus));
            h.run_steps(1);
            h.event(button(focus, true));
            h.run_steps(1);
            h.event(button(focus, false));
            h.run_steps(2);
            assert_eq!(h.ctx.layer_id_at(focus), Some(counter_layer));
        };
        let toggle = |h: &mut Harness<'_, crate::SoundApp>| {
            h.get_by_role_and_label(egui::Role::CheckBox, "Keep Video on top").focus();
            h.run_steps(2);
            h.key_press(Key::Space);
            h.run_steps(2);
        };

        toggle(&mut h);
        focus_counter(&mut h);
        assert_eq!(h.ctx.layer_id_at(above_picture), Some(LayerId::new(Order::Foreground, video)));
        toggle(&mut h);
        focus_counter(&mut h);
        assert_eq!(h.ctx.layer_id_at(above_picture), Some(counter_layer));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn dragging_across_two_video_scenes_sets_the_timeline_range_on_the_same_picture_track() {
        use egui::{Event, Modifiers, PointerButton, pos2, vec2};
        use egui_kittest::{Harness, kittest::Queryable};
        use serde_json::json;

        struct Scenes(std::path::PathBuf);
        impl Drop for Scenes {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let directory = Scenes(std::env::temp_dir().join(format!("sc-video-overview-{}", std::process::id())));
        std::fs::create_dir_all(&directory.0).unwrap();
        let mut engine = soundcraft_engine::Engine::default();
        for (name, at, frames) in [("Scene A", 96_000, 4), ("Scene B", 192_000, 6)] {
            let path = directory.0.join(format!("{name}.mov"));
            std::fs::write(&path, soundcraft_video::synth::mjpeg_mov(frames).unwrap()).unwrap();
            engine.execute("file.import_video", &json!({"path": path, "at": at})).unwrap();
        }
        let track = engine.session().tracks[0].id;
        let clips = engine.session().tracks[0].clips().to_vec();
        let [left, right] = clips.as_slice() else { panic!("expected two scenes on one track") };
        let end = engine.session().sample_rate.samples(10.0);
        engine.execute("video.main_track", &json!({"track":track})).unwrap();
        engine.session_mut().edit.link_timeline_edit = false;
        let unchanged_edit = engine.session().edit.selection;

        let mut app = crate::SoundApp::new(engine, None, crate::Services::default());
        app.ui.show_video_universe = true;
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(vec2(960.0, 720.0))
            .build_ui_state(|ui, app| super::show(app, ui.ctx()), app);
        h.run_steps(3);
        let strip = h.get_by_role_and_label(egui::Role::Group, "Video overview").rect();
        let pos = |at| pos2(strip.left() + strip.width() * (at as f32 / end as f32), strip.center().y);
        let from = pos(right.start + right.length / 2);
        let to = pos(left.start + left.length / 2);
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        h.event(Event::PointerMoved(from));
        h.run_steps(1);
        h.event(button(from, true));
        h.run_steps(1);
        h.event(Event::PointerMoved(to));
        h.run_steps(1);
        h.event(button(to, false));
        h.run_steps(2);

        let s = h.state().engine.session();
        assert_eq!(s.edit.timeline_selection, super::Range::new(left.start, right.end()));
        assert_eq!(s.edit.selection, unchanged_edit);
        assert_eq!(s.track(track).unwrap().clips(), clips);
        assert_eq!(soundcraft_engine::cmd::main_video_track(s), Some(track));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn overview_fits_an_offscreen_clip_then_several_adjacent_clips_to_edit_width() {
        use super::{Range, TimelineAxis};
        use egui::{Event, Key, Modifiers, PointerButton, pos2, vec2};
        use egui_kittest::{Harness, kittest::Queryable};
        use serde_json::json;

        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Scratch(soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-picture-fit-edit").unwrap());
        let path = dir.0.join("Scene.mov");
        std::fs::write(&path, soundcraft_video::synth::mjpeg_mov(8).unwrap()).unwrap();
        let mut engine = soundcraft_engine::Engine::default();
        let start = 192_000;
        engine.execute("file.import_video", &json!({"path":path,"at":start,"import_audio":false})).unwrap();
        let track = engine.session().tracks[0].id;
        let length = engine.session().tracks[0].clips()[0].length;
        for index in 1..3 {
            engine.execute("file.import_video", &json!({"path":path,"at":start + index * length,"track":track.0,"import_audio":false})).unwrap();
        }
        let clips = engine.session().track(track).unwrap().clips().to_vec();
        let end = engine.session().sample_rate.samples(10.0);
        engine.execute("view.zoom_set", &json!({"samples_per_px":2})).unwrap();
        engine.session_mut().edit.link_timeline_edit = false;
        let mut app = crate::SoundApp::new(engine, None, crate::Services::default());
        app.ui.show_video_universe = true;
        const EDIT_WIDTH: f32 = 515.0;
        app.edit_layout.timeline = [213.0, 80.0, 213.0 + EDIT_WIDTH, 655.0];
        let mut h = Harness::builder()
            .with_step_dt(1.0 / 60.0)
            .with_context_setup(crate::framework::install_headless)
            .with_size(vec2(960.0, 720.0))
            .build_ui_state(|ui, app| super::show(app, ui.ctx()), app);
        h.run_steps(3);

        let strip = h.get_by_role_and_label(egui::Role::Group, "Video overview").rect();
        let pos = |at| pos2(strip.left() + strip.width() * (at as f32 / end as f32), strip.center().y);
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let first = pos(start + length / 2);
        h.event(Event::PointerMoved(first));
        h.run_steps(1);
        for _ in 0..2 {
            h.event(button(first, true));
            h.run_steps(1);
            h.event(button(first, false));
            h.run_steps(1);
        }
        let visible = |h: &Harness<'_, crate::SoundApp>| {
            let s = h.state().engine.session();
            let zoom = s.edit.zoom;
            let axis = TimelineAxis::new(s);
            Range::new(zoom.scroll, axis.unproject(axis.project(zoom.scroll) + zoom.samples_per_px * f64::from(EDIT_WIDTH)))
        };
        assert_eq!(visible(&h), Range::new(start, start + length));

        let last = pos(start + length * 2 + length / 2);
        h.event(button(first, true));
        h.run_steps(1);
        h.event(Event::PointerMoved(last));
        h.run_steps(1);
        h.event(button(last, false));
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Button, "Fit Picture to Edit").focus();
        h.run_steps(1);
        h.key_press(Key::Space);
        h.run_steps(2);
        assert_eq!(visible(&h), Range::new(start, start + 3 * length));
        assert_eq!(h.state().engine.session().track(track).unwrap().clips(), clips);
        assert_eq!(h.state().ui.status, "Picture fitted to the Edit timeline");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn draft_picture_shows_the_same_frame_with_fewer_pixels_without_moving_edits() {
        use egui_kittest::{Harness, kittest::Queryable};
        use serde_json::json;
        use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};
        use soundcraft_video::PreviewQuality;
        use std::sync::Arc;

        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let file = Fixture(std::env::temp_dir().join(format!("sc-draft-picture-{}.mp4", std::process::id())));
        // An original high-resolution preview with frame-specific colors.
        let bytes = soundcraft_video::synth::h264_mp4_with(4, 1, 80, 45, 24, &|i, _, _| soundcraft_video::synth::frame_color(i)).unwrap();
        std::fs::write(&file.0, &bytes).unwrap();
        let mut engine = soundcraft_engine::Engine::default();
        engine.execute("file.import_video", &json!({"path":file.0,"import_audio":false})).unwrap();
        let at = 3_000;
        let session = engine.session_mut();
        let audio = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Reference cue"));
        let source = soundcraft_engine::io::add_source(
            session,
            "Cue",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.7, 0.0]] },
            None,
            FileFormat::Wav,
        );
        let id = session.new_clip_id();
        soundcraft_engine::edit::place_clip(session, audio, Clip::audio(id, "Cue", source, 0, at, 2));
        let tracks = session.tracks.clone();
        engine.execute("edit.select", &json!({"start":at})).unwrap();
        let mut app = crate::SoundApp::new(engine, None, crate::Services::default());
        app.ui.show_video = true;
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
            |ui, state: &mut (crate::SoundApp, Option<Arc<soundcraft_video::Frame>>)| {
                let (app, frame) = state;
                let s = app.engine.session_arc();
                if let Some(picture) = super::picture_at(&s, at)
                    && app.video.current(picture.key).is_none()
                    && let Ok(path) = picture.path
                {
                    let quality = soundcraft_engine::cmd::picture_preview_quality(&s);
                    let preview = crate::video_track::PreviewOptions { quality, ..Default::default() };
                    *frame = app.video.deliver_test_preview(ui.ctx(), picture.key, path, picture.target.secs_at(at), preview);
                }
                super::show(app, ui.ctx());
            },
            (app, None),
        );
        h.run_steps(3);
        let full = h.state().1.as_ref().unwrap().clone();
        assert_eq!((full.width, full.height), (1280, 720));
        h.get_by_role_and_label(egui::Role::ComboBox, "Picture quality").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        h.get_by_label("Draft").click();
        h.run_steps(4);
        let draft = h.state().1.as_ref().unwrap();
        assert_eq!((draft.width, draft.height), (640, 360));
        assert_eq!((draft.index, draft.time), (full.index, full.time));
        assert_eq!(draft.rgba.len() * 4, full.rgba.len());
        assert_eq!(h.state().0.position(), at);
        assert_eq!(h.state().0.engine.session().tracks, tracks);
        assert_eq!(soundcraft_engine::cmd::picture_preview_quality(h.state().0.engine.session()), PreviewQuality::Draft);
        assert_eq!(std::fs::read(&file.0).unwrap(), bytes);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn video_viewer_encodes_a_generated_color_chart_in_srgb_and_display_p3() {
        use egui_kittest::{Harness, kittest::Queryable};
        use serde_json::json;
        use soundcraft_video::convert::ViewingSpace;

        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let file = Fixture(std::env::temp_dir().join(format!("sc-viewed-colors-{}.mp4", std::process::id())));
        // Original SDR chart with BT.601 red, green, blue and white patches.
        let chart = [[81, 90, 240], [145, 54, 34], [41, 240, 110], [235, 128, 128]];
        let bytes = soundcraft_video::synth::h264_mp4_with(2, 1, 4, 1, 24, &|_, x, _| chart[x]).unwrap();
        std::fs::write(&file.0, &bytes).unwrap();
        let mut engine = soundcraft_engine::Engine::default();
        engine.execute("file.import_video", &json!({"path":file.0,"import_audio":false})).unwrap();
        let mut app = crate::SoundApp::new(engine, None, crate::Services::default());
        app.ui.show_video = true;
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
            |ui, state: &mut (crate::SoundApp, Option<[[u8; 3]; 4]>)| {
                let (app, sampled) = state;
                let s = app.engine.session_arc();
                if let Some(picture) = super::picture_at(&s, 0)
                    && app.video.current(picture.key).is_none()
                    && let Ok(path) = picture.path
                {
                    let space = soundcraft_engine::cmd::picture_viewing_space(&s);
                    let options = crate::video_track::PreviewOptions { space, ..Default::default() };
                    if let Some(picture) = app.video.deliver_test_preview(ui.ctx(), picture.key, path, 0.0, options) {
                        *sampled = Some([8, 24, 40, 56].map(|x| {
                            let i = (picture.width as usize * 8 + x) * 4;
                            [picture.rgba[i], picture.rgba[i + 1], picture.rgba[i + 2]]
                        }));
                    }
                }
                super::show(app, ui.ctx());
            },
            (app, None),
        );
        let compare = |seen: [[u8; 3]; 4], expected: [[u8; 3]; 4]| {
            for (actual, reference) in seen.into_iter().flatten().zip(expected.into_iter().flatten()) {
                assert!(actual.abs_diff(reference) <= 3, "{seen:?} differs from {expected:?}");
            }
        };
        h.run_steps(3);
        compare(h.state().1.unwrap(), [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]]);
        h.get_by_role_and_label(egui::Role::ComboBox, "Viewing color space").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        h.get_by_label("Display P3").click();
        h.run_steps(4);
        assert_eq!(soundcraft_engine::cmd::picture_viewing_space(h.state().0.engine.session()), ViewingSpace::DisplayP3);
        compare(h.state().1.unwrap(), [[234, 51, 35], [117, 251, 76], [0, 0, 245], [255, 255, 255]]);
        assert_eq!(std::fs::read(&file.0).unwrap(), bytes);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn picture_pull_shifts_the_decoded_frame_without_moving_the_audio_cue() {
        use egui_kittest::{Harness, kittest::Queryable};
        use serde_json::json;
        use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};
        use soundcraft_video::Movie;

        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let movie = Fixture(std::env::temp_dir().join(format!("sc-picture-pull-window-{}.mp4", std::process::id())));
        let bytes = soundcraft_video::synth::h264_mp4_with(1210, 1, 2, 1, 24, &|i, _, _| soundcraft_video::synth::frame_color(i)).unwrap();
        std::fs::write(&movie.0, &bytes).unwrap();
        let mut decoder = Movie::open(bytes).unwrap();
        let mut engine = soundcraft_engine::Engine::default();
        engine.execute("file.import_video", &json!({"path":movie.0,"import_audio":false})).unwrap();
        let cue = 2_400_000;
        let s = engine.session_mut();
        let audio = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Reference cue"));
        let source = soundcraft_engine::io::add_source(
            s,
            "Cue",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.7, 0.0]] },
            None,
            FileFormat::Wav,
        );
        let id = s.new_clip_id();
        soundcraft_engine::edit::place_clip(s, audio, Clip::audio(id, "Cue", source, 0, cue, 2));
        let tracks = s.tracks.clone();
        engine.execute("edit.select", &json!({"start":cue})).unwrap();

        let mut app = crate::SoundApp::new(engine, None, crate::Services::default());
        app.ui.show_video = true;
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(1200.0, 800.0))
            .build_ui_state(|ui, app| super::show(app, ui.ctx()), app);
        h.run_steps(3);
        let frame_seconds = |app: &crate::SoundApp| {
            let pos = app.position();
            let s = app.engine.session();
            let picture = super::picture_at(s, pos).unwrap();
            let estimate = picture.target.secs_at(pos);
            assert_eq!(crate::video_track::movie_secs(s, 0, 0, pos), estimate);
            estimate
        };
        let nominal = decoder.frame_at(frame_seconds(h.state())).unwrap();
        let choose = |h: &mut Harness<'_, crate::SoundApp>, name| {
            h.get_by_role_and_label(egui::Role::ComboBox, "Picture pull").focus();
            h.run_steps(2);
            h.key_press(egui::Key::Enter);
            h.run_steps(2);
            h.get_by_label(name).click();
            h.run_steps(3);
        };
        choose(&mut h, "0.1% slower");
        let slower = decoder.frame_at(frame_seconds(h.state())).unwrap();
        assert_eq!((nominal.index, slower.index), (1200, 1198));
        assert_ne!(nominal.rgba, slower.rgba);
        assert_eq!(h.state().position(), cue);
        assert_eq!(h.state().engine.session().tracks, tracks);
        choose(&mut h, "Nominal speed");
        assert_eq!(decoder.frame_at(frame_seconds(h.state())).unwrap().index, nominal.index);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn audio_pull_moves_the_pcm_cue_against_fixed_picture_until_cleared() {
        use egui_kittest::{Harness, kittest::Queryable};
        use serde_json::json;
        use soundcraft_video::Movie;

        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let fixture = Fixture(std::env::temp_dir().join(format!("sc-audio-pull-{}", std::process::id())));
        std::fs::create_dir_all(&fixture.0).unwrap();
        let picture_path = fixture.0.join("Picture.mp4");
        let audio_path = fixture.0.join("Cue.wav");
        // Original indexed picture and a short generated PCM marker at exactly one second.
        let picture_bytes = soundcraft_video::synth::h264_mp4_with(36, 1, 4, 2, 24, &|i, _, _| soundcraft_video::synth::frame_color(i)).unwrap();
        std::fs::write(&picture_path, &picture_bytes).unwrap();
        let mut cue = vec![0.0; 64_000];
        cue[48_000..48_012].fill(0.8);
        let pcm = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![cue] };
        let audio_bytes = craft_audio::encode(&pcm, &craft_audio::EncodeOptions::default()).unwrap();
        std::fs::write(&audio_path, &audio_bytes).unwrap();
        let mut engine = crate::Engine::default();
        engine.execute("file.import_video", &json!({"path":picture_path,"import_audio":false})).unwrap();
        engine.execute("file.import_audio", &json!({"path":audio_path,"at":0,"preserve_native":true})).unwrap();
        engine.execute("edit.select", &json!({"start":0})).unwrap();
        let tracks = engine.session().tracks.clone();
        let (player, mut callback) = crate::Player::callback_fixture(engine.session_arc());
        let mut app = crate::SoundApp::new(engine, Some(player), crate::Services::default());
        app.ui.show_video = true;
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(1200.0, 800.0))
            .build_ui_state(|ui, app| super::show(app, ui.ctx()), app);
        h.run_steps(3);
        let mut movie = Movie::open(picture_bytes.clone()).unwrap();
        for (choice, key, expected_cue) in
            [("Pull audio up 0.1%", "up_0_1", 47_952), ("Pull audio down 0.1%", "down_0_1", 48_048), ("Nominal audio speed", "nominal", 48_000)]
        {
            h.get_by_role_and_label(egui::Role::ComboBox, "Audio pull on next Play").focus();
            h.run_steps(2);
            h.key_press(egui::Key::Enter);
            h.run_steps(2);
            h.get_by_label(choice).click();
            h.run_steps(3);
            let app = h.state_mut();
            assert_eq!(app.run("setup.audio_pull", json!({})).unwrap()["rate"], key);
            app.run("edit.select", json!({"start":0})).unwrap();
            app.run("transport.play", json!({})).unwrap();
            app.handle_transport(0.0);
            let mut output = vec![0.0; 48_128 * 2];
            for chunk in output[..48_000 * 2].chunks_mut(320 * 2) {
                callback(chunk);
            }
            app.handle_transport(0.0);
            let picture_pos = app.picture_position();
            assert_eq!(picture_pos, 48_000);
            let picture = super::picture_at(app.engine.session(), picture_pos).unwrap();
            assert_eq!(movie.frame_at(picture.target.secs_at(picture_pos)).unwrap().index, 24);
            callback(&mut output[48_000 * 2..]);
            let heard = output.chunks_exact(2).position(|frame| frame[0].abs() > 0.25).expect("generated audio marker");
            assert!(heard.abs_diff(expected_cue) <= 2, "{key}: PCM marker at {heard}, expected about {expected_cue}");
            app.run("transport.stop", json!({})).unwrap();
            app.handle_transport(0.0);
            callback(&mut [0.0; 128]);
        }
        assert_eq!(h.state().engine.session().tracks, tracks);
        assert_eq!(std::fs::read(picture_path).unwrap(), picture_bytes);
        assert_eq!(std::fs::read(audio_path).unwrap(), audio_bytes);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn video_window_presents_two_source_sizes_at_the_chosen_picture_raster() {
        use egui_kittest::{Harness, kittest::Queryable};
        use serde_json::json;

        struct Pictures(std::path::PathBuf);
        impl Drop for Pictures {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let folder = Pictures(soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-video-preview-raster").unwrap());
        let mut engine = soundcraft_engine::Engine::default();
        for (name, start, width, height) in [("Standard", 0, 4, 3), ("Wide", 48_000, 16, 9)] {
            let path = folder.0.join(format!("{name}.mp4"));
            // Original generated picture from the in-tree H.264 fixture writer.
            let bytes = soundcraft_video::synth::h264_mp4_with(4, 1, width, height, 24, &|_, _, _| [235, 128, 128]).unwrap();
            std::fs::write(&path, bytes).unwrap();
            engine.execute("file.import_video", &json!({"path":path,"at":start,"import_audio":false})).unwrap();
        }
        let sources = engine.session().videos.clone();
        let mut app = crate::SoundApp::new(engine, None, crate::Services::default());
        app.ui.show_video = true;
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
            |ui, app: &mut crate::SoundApp| {
                let s = app.engine.session_arc();
                let pos = app.position();
                if let Some(picture) = super::picture_at(&s, pos)
                    && app.video.current(picture.key).is_none()
                    && let Ok(path) = picture.path
                {
                    app.video.deliver_test_frame_at_raster(
                        ui.ctx(),
                        picture.key,
                        path,
                        picture.target.secs_at(pos),
                        soundcraft_engine::cmd::picture_raster(&s),
                    );
                }
                super::show(app, ui.ctx());
            },
            app,
        );
        let preview_size = |app: &crate::SoundApp| {
            let picture = super::picture_at(app.engine.session(), app.position()).unwrap();
            app.video.current(picture.key).unwrap().size()
        };
        h.run_steps(3);
        assert_eq!(preview_size(h.state()), [64, 48]);
        h.get_by_role_and_label(egui::Role::ComboBox, "Picture raster").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        h.get_by_label("320 × 180").click();
        h.run_steps(4);
        assert_eq!(preview_size(h.state()), [320, 180]);
        h.state_mut().run("edit.select", json!({"start":48_000})).unwrap();
        h.run_steps(3);
        assert_eq!(preview_size(h.state()), [320, 180]);
        assert_eq!(h.state().engine.session().videos, sources);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn video_window_enables_picture_rate_matching_and_reports_the_reference() {
        use egui_kittest::{Harness, kittest::Queryable};
        use serde_json::json;

        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let file = Fixture(std::env::temp_dir().join(format!("sc-video-import-fps-window-{}.mp4", std::process::id())));
        // Original numbered-luma source at an exact 24 frames per second.
        std::fs::write(&file.0, soundcraft_video::synth::h264_mp4(4, 1).unwrap()).unwrap();
        let mut engine = soundcraft_engine::Engine::default();
        engine.session_mut().frame_rate = FrameRate::Fps25;
        engine.execute("file.import_video", &json!({"path":file.0, "import_audio":false})).unwrap();
        let mut app = crate::SoundApp::new(engine, None, crate::Services::default());
        app.ui.show_video = true;
        let mut h = Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(1200.0, 800.0))
            .build_ui_state(|ui, app| super::show(app, ui.ctx()), app);
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::CheckBox, "Match imported picture rate").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Space);
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::Status, "Import rate: 24.000 fps");
        let s = h.state().engine.session();
        assert!(soundcraft_engine::cmd::matches_picture_import_rate(s));
        assert_eq!(s.frame_rate, FrameRate::Fps25);
    }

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
    fn video_fit_preserves_differing_picture_aspects_and_stretch_fills_the_same_viewport() {
        use egui::Shape;
        use egui_kittest::{Harness, kittest::Queryable};
        use serde_json::json;

        struct Pictures(std::path::PathBuf);
        impl Drop for Pictures {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let folder = Pictures(soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-video-fitting").unwrap());
        let mut engine = soundcraft_engine::Engine::default();
        let movies = [("Wide", 0, 16, 9), ("Standard", 48_000, 4, 3)];
        for (name, at, width, height) in movies {
            let path = folder.0.join(format!("{name}.mp4"));
            let bytes = soundcraft_video::synth::h264_mp4_with(2, 1, width, height, 24, &|i, _, _| soundcraft_video::synth::frame_color(i)).unwrap();
            std::fs::write(&path, bytes).unwrap();
            engine.execute("file.import_video", &json!({"path":path,"at":at,"import_audio":false})).unwrap();
        }
        let mut app = crate::SoundApp::new(engine, None, crate::Services::default());
        app.ui.show_video = true;
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
            |ui, app: &mut crate::SoundApp| {
                let s = app.engine.session_arc();
                let pos = app.position();
                if let Some(picture) = super::picture_at(&s, pos)
                    && app.video.current(picture.key).is_none()
                    && let Ok(path) = picture.path
                {
                    app.video.deliver_test_frame(ui.ctx(), picture.key, path, picture.target.secs_at(pos));
                }
                super::show(app, ui.ctx());
            },
            app,
        );
        h.run_steps(3);

        let geometry = |h: &Harness<'_, crate::SoundApp>| {
            let app = h.state();
            let picture = super::picture_at(app.engine.session(), app.position()).unwrap();
            let texture = app.video.current(picture.key).unwrap().id();
            h.output()
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    Shape::Mesh(mesh) if mesh.texture_id == texture => Some((mesh.calc_bounds(), shape.clip_rect)),
                    _ => None,
                })
                .unwrap()
        };
        let choose = |h: &mut Harness<'_, crate::SoundApp>, name| {
            h.get_by_role_and_label(egui::Role::ComboBox, "Picture scaling").focus();
            h.run_steps(2);
            h.key_press(egui::Key::Enter);
            h.run_steps(2);
            h.get_by_label(name).click();
            h.run_steps(2);
        };
        let (wide, viewport) = geometry(&h);
        assert!(viewport.width() > viewport.height());
        assert!((wide.aspect_ratio() - 16.0 / 9.0).abs() < 0.001);

        h.state_mut().run("edit.select", json!({"start":48_000})).unwrap();
        h.run_steps(2);
        let (standard, area) = geometry(&h);
        assert_eq!(area, viewport);
        assert!((standard.aspect_ratio() - 4.0 / 3.0).abs() < 0.001);
        assert!(standard.width() < area.width());
        assert!((standard.center().x - area.center().x).abs() < 0.01);

        choose(&mut h, "Stretch");
        assert_eq!(geometry(&h), (viewport, viewport));
        h.state_mut().run("edit.select", json!({"start":0})).unwrap();
        h.run_steps(2);
        assert_eq!(geometry(&h), (viewport, viewport));
        choose(&mut h, "Fit");
        assert_eq!(geometry(&h), (wide, viewport));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn timecode_appearance_controls_keep_the_position_value_and_restore_the_rendered_style() {
        use egui::{Key, Rect, Shape, vec2};
        use egui_kittest::{Harness, kittest::Queryable};
        use serde_json::json;
        use soundcraft_time::TimeFormat;

        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Scratch(soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "sc-timecode-appearance").unwrap());
        let path = dir.0.join("Picture.mov");
        std::fs::write(&path, soundcraft_video::synth::mjpeg_mov(8).unwrap()).unwrap();
        let mut engine = soundcraft_engine::Engine::default();
        let timeline_at = 4_000;
        let s = engine.session_mut();
        s.frame_rate = FrameRate::Fps24;
        s.timecode_start = s.sample_rate.samples(3600.0);
        engine.execute("file.import_video", &json!({"path":path,"import_audio":false})).unwrap();
        engine.execute("edit.select", &json!({"start":timeline_at})).unwrap();
        let expected = engine.session().format_position(timeline_at, TimeFormat::Timecode);
        assert_eq!(expected, "01:00:00:02");
        let start_viewer = |app| {
            Harness::builder().with_context_setup(crate::framework::install_headless).with_size(vec2(1200.0, 800.0)).build_ui_state(
                |ui, app: &mut crate::SoundApp| {
                    let s = app.engine.session_arc();
                    let pos = app.position();
                    if let Some(picture) = super::picture_at(&s, pos)
                        && app.video.current(picture.key).is_none()
                        && let Ok(path) = picture.path
                    {
                        app.video.deliver_test_frame(ui.ctx(), picture.key, path, picture.target.secs_at(pos));
                    }
                    super::show(app, ui.ctx());
                },
                app,
            )
        };
        let mut app = crate::SoundApp::new(engine, None, crate::Services::default());
        app.ui.show_video = true;
        let mut h = start_viewer(app);
        h.run_steps(3);
        h.get_by_role_and_label(egui::Role::CheckBox, "Timecode burn-in").click();
        h.run_steps(2);

        let rendered = |h: &Harness<'_, crate::SoundApp>| {
            let app = h.state();
            let picture = super::picture_at(app.engine.session(), app.position()).unwrap();
            let texture = app.video.current(picture.key).unwrap().id();
            // The picture selector also paints a thumbnail with the same texture; the viewer's main
            // surface is the largest mesh carrying it.
            let picture_rect = h
                .output()
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    Shape::Mesh(mesh) if mesh.texture_id == texture => Some(mesh.calc_bounds()),
                    _ => None,
                })
                .max_by(|a, b| a.width().total_cmp(&b.width()));
            let overlay = h.output().shapes.iter().find_map(|shape| match &shape.shape {
                Shape::Text(text) if text.galley.job.text == expected => {
                    let rect = Rect::from_min_size(text.pos, text.galley.size());
                    // The appearance editor previews the same text in its own window; the burned-in
                    // overlay is the one inside the picture.
                    picture_rect.is_some_and(|picture| picture.contains_rect(rect)).then(|| {
                        let format = &text.galley.job.sections[0].format;
                        (rect, format.font_id.size, format.color)
                    })
                }
                _ => None,
            });
            (picture_rect.unwrap(), overlay.unwrap())
        };
        let (picture, (before, _, old_color)) = rendered(&h);
        assert!(before.center().y > picture.center().y);
        h.get_by_label("Timecode appearance").click();
        h.run_steps(2);

        let choose = |h: &mut Harness<'_, crate::SoundApp>, title, choice| {
            h.get_by_role_and_label(egui::Role::ComboBox, title).focus();
            h.run_steps(1);
            h.key_press(Key::Enter);
            h.run_steps(2);
            h.get_by_label(choice).click();
            h.run_steps(2);
        };
        choose(&mut h, "Timecode position", "Top left");
        choose(&mut h, "Timecode size", "Large");
        let (_, (_, large_size, _)) = rendered(&h);
        choose(&mut h, "Timecode size", "Small");
        choose(&mut h, "Timecode foreground", "Amber");
        h.get_by_role_and_label(egui::Role::SpinButton, "Timecode opacity (%)").set_value_accesskit(65.0);
        h.run_steps(2);
        let saved = serde_json::to_value(&h.state().ui).unwrap();
        let style = &saved["video_timecode_style"];
        assert_eq!(style["position"], "top_left");
        assert_eq!(style["size"], "small");
        assert_eq!(style["foreground"], "amber");
        assert_eq!(style["opacity_percent"], 65);

        let (picture, (overlay, size, color)) = rendered(&h);
        assert!(
            overlay.right() < picture.center().x && overlay.center().y < picture.center().y,
            "top-left overlay {overlay:?} should sit inside picture {picture:?}"
        );
        assert!(size < large_size);
        assert_ne!(color, old_color);
        assert!(color.r() > color.g() && color.g() > color.b());
        assert!(color.a() < old_color.a());
        h.get_by_role_and_label(egui::Role::Label, &format!("Timecode {expected}"));

        let engine = soundcraft_engine::Engine::new(h.state().engine.session().clone());
        let mut reopened = crate::SoundApp::new(engine, None, crate::Services::default());
        reopened.ui = serde_json::from_value(saved).unwrap();
        let mut second = start_viewer(reopened);
        second.run_steps(3);
        let (picture, (overlay, restored_size, restored_color)) = rendered(&second);
        assert!(overlay.right() < picture.center().x && overlay.center().y < picture.center().y);
        assert_eq!((restored_size, restored_color), (size, color));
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
