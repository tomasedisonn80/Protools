use super::layout::playlist_track_height;
use super::overlay::playhead_colour;
use super::{Color32, Rect, Samples, Sense, Session, SoundApp, Stroke, StrokeKind, Tokens, Ui, json, pos2, rgb, vec2};
use soundcraft_model::TimelineAxis;

/// The Universe's clip blocks for one document revision and area: each track's clips merged into
/// runs of one colour. A drum edit holds tens of thousands of clips a pixel or less wide here;
/// painting one rect per clip every frame would cost more than all the rest of the window.
#[derive(Clone)]
struct UniverseRuns {
    revision: u64,
    area: Rect,
    content_h: f32,
    pinned_h: f32,
    runs: std::sync::Arc<Vec<(Rect, Color32)>>,
}

/// Each clip covers `[x0, max(x1, x0 + 1)]`; neighbours of one colour that touch or overlap are
/// painted as one rect, which covers exactly the same pixels in the same order.
fn universe_runs(s: &Session, r: Rect) -> (f32, f32, Vec<(Rect, Color32)>) {
    let axis = TimelineAxis::new(s);
    let total = axis.project((s.content_end() + s.sample_rate.samples(10.0)).max(1)) as f32;
    let pinning = soundcraft_engine::cmd::pinned_tracks_visible(s);
    let (refs, rest): (Vec<_>, Vec<_>) = s
        .tracks
        .iter()
        .filter(|t| s.track_shown(t))
        .map(|t| (t, playlist_track_height(t, &s.edit, |_| true) + 1.0))
        .partition(|(t, _)| pinning && t.pinned);
    let pinned_h = refs.iter().map(|(_, h)| h).sum::<f32>();
    let height = pinned_h + rest.iter().map(|(_, h)| h).sum::<f32>();
    let scale = r.height() / height.max(1.0);
    let mut runs = Vec::new();
    let mut top = r.min.y;
    for (t, h) in refs.into_iter().chain(rest) {
        let rh = h * scale;
        let inset = (rh * 0.25).min(0.5);
        let block = |x0: f32, x1: f32, color| (Rect::from_min_max(pos2(x0, top + inset), pos2(x1, top + rh - inset)), color);
        let mut run: Option<(f32, f32, Color32)> = None;
        for c in t.clips() {
            let x0 = r.min.x + axis.project(c.start) as f32 / total * r.width();
            let x1 = (r.min.x + axis.project(c.end()) as f32 / total * r.width()).max(x0 + 1.0);
            let color = rgb(c.color.unwrap_or(t.color));
            run = match run {
                Some((a, b, col)) if col == color && x0 >= a && x0 <= b => Some((a, b.max(x1), col)),
                Some((a, b, col)) => {
                    runs.push(block(a, b, col));
                    Some((x0, x1, color))
                }
                None => Some((x0, x1, color)),
            };
        }
        if let Some((a, b, col)) = run {
            runs.push(block(a, b, col));
        }
        top += rh;
    }
    (height, pinned_h, runs)
}

/// [`Session::content_end`], worked out once per document revision: it walks every clip.
pub(super) fn content_end(app: &SoundApp, ctx: &egui::Context) -> Samples {
    let key = egui::Id::unique("content_end");
    let revision = app.engine.revision;
    if let Some((at, end)) = ctx.memory(|m| m.data.get_temp::<(u64, Samples)>(key))
        && at == revision
    {
        return end;
    }
    let end = app.engine.session().content_end();
    ctx.memory_mut(|m| m.data.insert_temp(key, (revision, end)));
    end
}

/// Universe: the whole session in miniature; the box is the visible area (drag or click to move).
pub(super) fn universe(app: &mut SoundApp, ui: &mut Ui) {
    let max_height = (ui.available_height() * 0.5).max(64.0);
    let height_id = ui.scope_id().with("universe_height");
    let height = ui.data(|data| data.get_temp::<f32>(height_id)).unwrap_or(64.0).clamp(32.0, max_height);
    let background = Tokens::current().universe_bg;
    egui::Panel::top("universe").exact_size(height).frame(egui::Frame::NONE.fill(background)).show(ui, |ui| {
        ui.take_available_space();
        draw_universe(app, ui);
        let panel = ui.max_rect();
        let handle = panel.with_min_y(panel.bottom() - 6.0);
        let response = ui.interact(handle, height_id.with("handle"), Sense::drag());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Splitter, true, crate::localization::text("Resize session overview")));
        let anchor_id = height_id.with("drag_offset");
        if response.drag_started()
            && let Some(origin) = ui.input(|input| input.pointer.press_origin())
        {
            ui.data_mut(|data| data.insert_temp(anchor_id, panel.bottom() - origin.y));
        }
        if (response.dragged() || response.drag_stopped())
            && let Some(pointer) = response.interact_pointer_pos()
        {
            let offset = ui.data(|data| data.get_temp::<f32>(anchor_id)).unwrap_or(0.0);
            ui.data_mut(|data| data.insert_temp(height_id, (pointer.y - panel.top() + offset).clamp(32.0, max_height)));
            ui.ctx().request_repaint();
        }
        if response.drag_stopped() {
            ui.data_mut(|data| data.remove::<f32>(anchor_id));
        }
        if response.hovered() || response.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
            ui.painter().hline(handle.x_range(), handle.center().y, Stroke::new(1.0, Tokens::current().accent));
        }
    });
}

fn draw_universe(app: &mut SoundApp, ui: &mut Ui) {
    let r = ui.max_rect().shrink2(vec2(8.0, 6.0));
    let key = egui::Id::unique("universe_runs");
    let revision = app.engine.revision;
    let overview = match ui.ctx().memory(|m| m.data.get_temp::<UniverseRuns>(key)).filter(|u| u.revision == revision && u.area == r) {
        Some(u) => u,
        None => {
            let (content_h, pinned_h, runs) = universe_runs(app.engine.session(), r);
            let datum = UniverseRuns { revision, area: r, content_h, pinned_h, runs: std::sync::Arc::new(runs) };
            ui.ctx().memory_mut(|m| m.data.insert_temp(key, datum.clone()));
            datum
        }
    };
    let painter = ui.painter().with_clip_rect(r);
    for &(rect, color) in overview.runs.iter() {
        painter.rect_filled(rect, 0.0, color);
    }
    let end = content_end(app, ui.ctx());
    let s = app.engine.session();
    let axis = TimelineAxis::new(s);
    let total = axis.project((end + s.sample_rate.samples(10.0)).max(1)) as f32;
    let vis0 = axis.project(s.edit.zoom.scroll) as f32 / total;
    let tl = super::layout::rect(app.edit_layout.timeline);
    let tlw = tl.width();
    let vis1 = vis0 + (f64::from(tlw.max(100.0)) * s.edit.zoom.samples_per_px) as f32 / total;
    let y = |scroll: f32| r.min.y + (scroll / overview.content_h.max(1.0)).clamp(0.0, 1.0) * r.height();
    let scroll_height = app.edit_layout.scrolling_timeline().height().max(0.0);
    let unpinned = overview.content_h - overview.pinned_h;
    let (y0, y1) = if scroll_height >= unpinned {
        (r.min.y, r.max.y)
    } else {
        let top = overview.pinned_h + app.edit_layout.scroll_y;
        (y(top), y(top + scroll_height))
    };
    let vr = Rect::from_min_max(pos2(r.min.x + vis0.min(1.0) * r.width(), y0), pos2(r.min.x + vis1.min(1.0) * r.width(), y1));
    ui.painter().rect_stroke(vr, 2.0, Stroke::new(1.5, Tokens::current().universe_view), StrokeKind::Outside);
    if app.is_playing() {
        let x = r.min.x + axis.project(app.position()) as f32 / total * r.width();
        let line = [pos2(x, r.min.y), pos2(x, r.max.y)];
        // The Universe paints clips in their raw track colours, some as light as the neutral playback line: a dark
        // edge on each side keeps it readable over all of them.
        ui.painter().line_segment(line, Stroke::new(3.0, Color32::from_black_alpha(160)));
        ui.painter().line_segment(line, Stroke::new(1.0, playhead_colour(&Tokens::current(), app.engine.transport.recording)));
    }
    let resp = ui.interact(r, ui.scope_id().with("universe"), Sense::click_and_drag());
    let button = egui::PointerButton::Primary;
    let pointer_axis_id = resp.id.with("vertical");
    if let Some(p) = resp.interact_pointer_pos()
        && (resp.clicked() || resp.dragged_by(button) || resp.drag_stopped_by(button))
    {
        if resp.drag_started_by(button) {
            let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(p);
            let delta = p - origin;
            let vertical = !vr.y_range().contains(origin.y) || delta.y.abs() > delta.x.abs();
            ui.ctx().data_mut(|d| d.insert_temp(pointer_axis_id, vertical));
        }
        let vertical =
            if resp.clicked() { !vr.y_range().contains(p.y) } else { ui.ctx().data(|d| d.get_temp::<bool>(pointer_axis_id)).unwrap_or(false) };
        if vertical {
            let center = (p.y - r.min.y) / r.height() * overview.content_h - overview.pinned_h;
            let dy = center - scroll_height * 0.5 - app.edit_layout.scroll_y;
            app.edit_layout.scroll_by(dy, scroll_height);
        } else {
            let half = (vis1 - vis0) * 0.5;
            let k = ((p.x - r.min.x) / r.width() - half).clamp(0.0, 1.0);
            let unit = k * total;
            let to = if soundcraft_model::TimelineScale::for_session(s) == soundcraft_model::TimelineScale::Samples {
                unit as i64
            } else {
                axis.unproject(f64::from(unit))
            };
            let _ = app.engine.execute("view.scroll", &json!({"to": to}));
        }
    }
    resp.on_hover_text(crate::localization::text("Click above or below the box to scroll tracks. Drag horizontally to pan time."));
}

#[cfg(test)]
mod universe_tests {
    use super::*;
    use soundcraft_model::{ChannelFormat, Clip, ClipId, SourceId, TrackKind};

    /// The pixel columns each block covers, per colour, as the old one-rect-per-clip painting did.
    fn covered(blocks: &[(Rect, Color32)]) -> Vec<(i32, Color32)> {
        let mut px: Vec<(i32, Color32)> = Vec::new();
        for (r, c) in blocks {
            for x in (r.min.x * 4.0).round() as i32..(r.max.x * 4.0).round() as i32 {
                px.retain(|p| p.0 != x);
                px.push((x, *c));
            }
        }
        px.sort_by_key(|p| p.0);
        px
    }

    fn per_clip(s: &Session, r: Rect) -> Vec<(Rect, Color32)> {
        let total = (s.content_end() + s.sample_rate.samples(10.0)).max(1) as f32;
        let t = &s.tracks[0];
        t.clips()
            .iter()
            .map(|c| {
                let x0 = r.min.x + c.start as f32 / total * r.width();
                let x1 = (r.min.x + c.end() as f32 / total * r.width()).max(x0 + 1.0);
                (Rect::from_min_max(pos2(x0, r.min.y + 0.5), pos2(x1, r.max.y - 0.5)), rgb(c.color.unwrap_or(t.color)))
            })
            .collect()
    }

    #[test]
    fn a_sliced_track_is_a_few_runs_covering_the_same_pixels() {
        let mut s = Session::default();
        let t = s.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
        let mut clips = Vec::new();
        let mut at = 0;
        for i in 0..5000u64 {
            let mut c = Clip::audio(ClipId(i + 1), "hit", SourceId(1), 0, at, 200 + (i % 7) as i64 * 50);
            // A recoloured stretch, and a gap, in the middle.
            if (2000..2100).contains(&i) {
                c.color = Some([200, 40, 40]);
            }
            at = c.end() + if i == 3000 { 2_000_000 } else { 0 };
            clips.push(c);
        }
        s.track_mut(t).unwrap().playlist_mut().unwrap().clips = clips;
        let r = Rect::from_min_size(pos2(8.0, 4.0), vec2(900.0, 56.0));
        let (_, _, runs) = universe_runs(&s, r);
        assert!(runs.len() <= 6, "{} rects for 5000 clips", runs.len());
        assert_eq!(covered(&runs), covered(&per_clip(&s, r)));
    }
}
