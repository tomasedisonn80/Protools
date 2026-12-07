use super::layout::displayed_track_height;
use super::tracks::in_edit_window;
use super::universe::content_end;
use super::{Rect, Samples, Sense, SoundApp, Tokens, TrackId, Ui, json, pos2, vec2};
use soundcraft_model::TimelineAxis;

/// Scroll Into View: track `id` to the top, as far as the scroll bar reaches. A track the Edit
/// window doesn't show (hidden, or in a closed folder) leaves the view where it is.
pub(super) fn scroll_into_view(app: &mut SoundApp, id: TrackId, view_h: f32) {
    let s = app.engine.session();
    let (mut top, mut total, mut found) = (0.0, 0.0, false);
    let pinning = soundcraft_engine::cmd::pinned_tracks_visible(s);
    let pinned_target = pinning && s.track(id).is_some_and(|track| track.pinned);
    for t in s.tracks.iter().filter(|t| in_edit_window(s, t) && (pinning && t.pinned) == pinned_target) {
        let height = displayed_track_height(t, &app.playlist_visibility, &s.edit, pinning && t.pinned) + 1.0;
        found |= t.id == id;
        if !found {
            top += height;
        }
        total += height;
    }
    if found {
        let l = &mut app.edit_layout;
        if pinned_target {
            let height = (l.pinned_bottom - l.timeline[1]).max(0.0);
            l.pinned_scroll_y = top.min((total - height).max(0.0));
        } else {
            l.content_h = total;
            l.scroll_by(top - l.scroll_y, view_h);
        }
    }
}

pub(super) fn scroll_and_zoom(app: &mut SoundApp, ui: &Ui, area: Rect, tl: Rect, pinned_content: f32) {
    let (delta, zoom, pointer, scrolling) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.pointer.hover_pos(), i.is_scrolling()));
    let mut swipe = if scrolling { app.edit_layout.swipe } else { egui::Vec2::ZERO };
    if swipe.max_elem() < 6.0 {
        swipe += delta.abs();
    }
    app.edit_layout.swipe = swipe;
    let Some(p) = pointer.filter(|_| tl.is_positive() && ui.rect_contains_pointer(area)) else { return };
    if zoom != 1.0 {
        let _ = app.engine.execute("view.zoom_by", &json!({"factor": zoom, "x": p.x.clamp(tl.min.x, tl.max.x) - tl.min.x}));
    }
    let horizontal = swipe.x > swipe.y;
    if horizontal && delta.x != 0.0 {
        pan(app, -f64::from(delta.x));
    }
    if !horizontal && delta.y != 0.0 {
        let layout = &mut app.edit_layout;
        let scroll = layout.scrolling_timeline();
        let pinned_height = scroll.top() - tl.top();
        if (tl.top()..scroll.top()).contains(&p.y) && pinned_content > pinned_height {
            layout.pinned_scroll_y = (layout.pinned_scroll_y - delta.y).clamp(0.0, pinned_content - pinned_height);
        } else {
            let from = layout.scroll_y;
            layout.scroll_by(-delta.y, scroll.height());
            if app.engine.session().edit.flag("view.wheel_scroll_snaps_to_track") {
                layout.snap_to_track_boundaries(scroll.height(), from);
            }
        }
    }
}

fn pan(app: &mut SoundApp, px: f64) {
    let s = app.engine.session();
    let z = s.edit.zoom;
    let axis = TimelineAxis::new(s);
    let want = (axis.project(z.scroll) + app.edit_layout.scroll_carry + px * z.samples_per_px)
        .clamp(0.0, axis.project(soundcraft_engine::cmd::MAX_POSITION));
    if want.is_nan() {
        return;
    }
    let to = axis.unproject(want);
    app.edit_layout.scroll_carry = want - axis.project(to);
    if to != z.scroll {
        let _ = app.engine.execute("view.scroll", &json!({"to": to}));
    }
}

/// Draw and drag the horizontal timeline scrollbar; its thumb reflects the visible sample range plus trailing space.
pub(super) fn hscrollbar(app: &mut SoundApp, ui: &mut Ui, sb: Rect, tl: Rect) {
    let t = Tokens::current();
    ui.painter().rect_filled(sb, 0.0, t.panel_bg);
    let end = content_end(app, ui.ctx());
    let s = app.engine.session();
    let axis = TimelineAxis::new(s);
    let vis = f64::from(tl.width()) * s.edit.zoom.samples_per_px;
    let minimum = s.sample_rate.samples(f64::from(app.ui.edit_length_seconds.clamp(1, 86_400)));
    let extent = if end > 0 { end.saturating_add(s.sample_rate.samples(30.0)) } else { 0 };
    let scroll = axis.project(s.edit.zoom.scroll);
    let total = axis.project(extent.max(minimum)).max(scroll + vis);
    let frac = (vis / total).clamp(0.02, 1.0) as f32;
    let off = (scroll / total).clamp(0.0, 1.0) as f32;
    let thumb = Rect::from_min_size(pos2(sb.min.x + sb.width() * off, sb.min.y + 3.0), vec2((sb.width() * frac).max(24.0), sb.height() - 6.0));
    ui.painter().rect_filled(thumb, 3.0, t.button_hi);
    let resp = ui.interact(sb, ui.scope_id().with("hscroll"), Sense::drag());
    if resp.dragged() {
        let dx = resp.drag_delta().x / sb.width();
        let by_px = f64::from(dx) * total / s.edit.zoom.samples_per_px;
        pan(app, by_px);
    }
}

/// Zoom Toggle sized to the track area on screen. With Alt held (an Alt-click on the button) it cancels Zoom Toggle
/// instead and keeps the current view.
pub fn zoom_toggle(app: &mut SoundApp) {
    if app.docking_context.as_ref().is_some_and(|c| c.input(|i| i.modifiers.alt)) {
        let _ = app.run("view.zoom_toggle_cancel", json!({}));
        return;
    }
    let [x0, y0, x1, y1] = app.edit_layout.timeline;
    let settings = app.ui.zoom_toggle;
    let _ = app.run(
        "view.zoom_toggle",
        json!({
            "width_px": x1 - x0,
            "height_px": y1 - y0,
            "last_scale": settings.last_scale,
            "collapse_range": settings.collapse_range,
            "waveforms_and_notes": settings.waveforms_and_notes,
            "separate_grid": settings.separate_grid,
            "follow_selection": settings.follow_selection,
        }),
    );
}

/// Zoom Toggle keeps the first fitted track visible, then restores the previous vertical scroll.
pub(super) fn follow_zoom_toggle(app: &mut SoundApp) {
    let l = &mut app.edit_layout;
    let Some(zoom) = &app.engine.session().edit.zoom_toggle else {
        if let Some(scroll) = l.zoom_back.take() {
            l.scroll_y = scroll;
        }
        l.zoom_tracks.clear();
        return;
    };
    let entering = l.zoom_back.is_none();
    l.zoom_back.get_or_insert(l.scroll_y);
    let changed = !l.zoom_tracks.iter().eq(zoom.heights.iter().map(|(id, _)| id));
    if entering || changed {
        l.zoom_tracks.clear();
        l.zoom_tracks.extend(zoom.heights.iter().map(|(id, _)| *id));
        if let Some(&id) = l.zoom_tracks.first() {
            let view_height = l.scrolling_timeline().height();
            scroll_into_view(app, id, view_height);
        } else if let Some(scroll) = l.zoom_back {
            l.scroll_y = scroll;
        }
    }
}

/// One frame's inputs to [`follow_update`].
pub(super) struct FollowFrame {
    pub(super) playing: bool,
    pub(super) mode_follow: bool,
    pub(super) playhead_visible: bool,
    pub(super) cur: Samples,
    pub(super) last_scroll: Samples,
    pub(super) last_follow_to: Option<Samples>,
    pub(super) hold: bool,
    pub(super) pos: Samples,
}

/// Next follow state after observing one frame: `(hold, follow_to)`.
///
/// The view is ours to move only while nothing else moved it: when the
/// session scroll differs from both the last seen value and our own last
/// follow target, something else (a manual pan, scrollbar, universe jump,
/// or programmatic scroll) took over, so the follow pauses (`hold`) and no
/// jump is issued. Stopping, or scrolling back to the playhead, clears the
/// hold. Only `page`/`continuous`/`center` ever issue follow jumps while
/// playing; `none`/`after_playback` leave the view alone.
pub(super) fn follow_update(frame: FollowFrame) -> (bool, Option<Samples>) {
    let FollowFrame { playing, mode_follow, playhead_visible, cur, last_scroll, last_follow_to, hold, pos } = frame;
    if !playing || playhead_visible {
        return (false, None);
    }
    if cur != last_scroll && Some(cur) != last_follow_to {
        return (mode_follow, None);
    }
    if hold || !mode_follow {
        return (hold, None);
    }
    (false, Some(pos))
}
