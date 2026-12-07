use super::drag::drag_plan;
use super::input::midi_clip_span;
use super::layout::{sample_at, x_of};
use super::scroll::{FollowFrame, follow_update};
use super::{Color32, Gesture, Rect, Samples, Sense, SoundApp, Stroke, StrokeKind, Tokens, TrackId, Ui, json, ops, pos2, rgb};

/// The playback cursor is red only while recording; plain playback draws it in its own neutral
/// grey, apart from the insertion colour of the edit cursor that stands beside it.
pub(super) fn playhead_colour(t: &Tokens, recording: bool) -> Color32 {
    if recording { t.playhead } else { t.playback }
}

/// Selection overlay, insertion point and playhead across rulers and tracks.
/// The insertion point stays drawn while playing, beside the moving playhead.
/// While playing, auto-scroll keeps the playhead in view for the follow
/// modes (`page`/`continuous`/`center`) — but any outside view move (a manual
/// pan, scrollbar, universe jump, or programmatic scroll) pauses it, so the
/// timeline can be inspected anywhere during playback. Scrolling back to the
/// playhead, stopping/starting, or re-selecting a scrolling mode resumes the
/// follow. `none` and `after_playback` never scroll during playback.
pub(super) fn overlay(app: &mut SoundApp, ui: &mut Ui, tl: Rect, area: Rect) {
    let t = Tokens::current();
    let mut scroll_to: Option<Samples> = None;
    let s = app.engine.session();
    let painter = ui.painter().with_clip_rect(area);
    paint_beat_triggers(app, &painter, tl, area, &t);
    if s.edit.flag("view.marker.ruler_lines") {
        for m in &s.markers {
            let x = x_of(s, tl, m.start);
            if x > tl.min.x && x < tl.max.x {
                painter.line_segment(
                    [pos2(x, tl.min.y), pos2(x, tl.max.y)],
                    Stroke::new(1.0, m.color.map_or(Color32::from_rgba_unmultiplied(232, 200, 64, 70), |c| rgb(c).gamma_multiply(0.4))),
                );
            }
        }
    }
    let sel = s.edit.selection;
    // The insertion point blinks while playing too, standing still at its place
    // while the playhead (its own colour) moves on, like the incumbent.
    if sel.is_empty() {
        let x = x_of(s, tl, sel.start);
        let now = ui.input(|i| i.time);
        let (id, key) = (ui.scope_id().with("insertion_blink"), (sel.start, s.edit.selected_tracks.clone()));
        let since = ui.ctx().data_mut(|d| {
            let (last, since) = d.get_temp_mut_or_insert_with(id, || (key.clone(), now));
            if *last != key {
                *last = key;
                *since = now;
            }
            *since
        });
        let phase = (now - since) * 2.0;
        if (phase as i64) % 2 == 0 {
            for (index, (id, r)) in app.edit_layout.rows.iter().enumerate() {
                if s.edit.selected_tracks.contains(&TrackId(*id))
                    && let Some(row) = app.edit_layout.visible_row(index, *r)
                {
                    painter.line_segment([pos2(x, row.top()), pos2(x, row.bottom())], Stroke::new(1.0, t.insertion));
                }
            }
        }
        ui.ctx().request_repaint_after_secs(((1.0 - phase.fract()) / 2.0) as f32);
    }
    let mut roll_change: Option<(&'static str, Samples)> = None;
    if !sel.is_empty() && s.edit.pre_post_roll {
        let marker = |at: Samples, label: &str| {
            let x = x_of(s, tl, at);
            if x < tl.min.x || x > tl.max.x {
                return None;
            }
            painter.line_segment([pos2(x, tl.min.y), pos2(x, area.max.y)], Stroke::new(1.0, t.selection.gamma_multiply(0.7)));
            let handle = Rect::from_min_max(pos2(x - 5.0, tl.min.y), pos2(x + 5.0, tl.min.y + 10.0));
            let response = ui.interact(handle, ui.scope_id().with(("roll_marker", label)), Sense::drag());
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
            response.dragged().then(|| sample_at(s, tl, ui.ctx().pointer_latest_pos().map_or(x, |p| p.x)))
        };
        if let Some(at) = marker(sel.start.saturating_sub(s.edit.pre_roll), crate::localization::text("Preroll marker")) {
            roll_change = Some(("options.pre_roll", sel.start.saturating_sub(at).max(0)));
        }
        if let Some(at) = marker(sel.end.saturating_add(s.edit.post_roll), crate::localization::text("Postroll marker")) {
            roll_change = Some(("options.post_roll", at.saturating_sub(sel.end).max(0)));
        }
    }
    if let Some(Gesture::Scrub { last, .. }) = app.gesture {
        let x = x_of(s, tl, last);
        painter.line_segment([pos2(x, area.min.y), pos2(x, area.max.y)], Stroke::new(1.5, playhead_colour(&t, false)));
    }
    if app.is_playing() {
        let x = x_of(s, tl, app.position());
        painter.line_segment([pos2(x, area.min.y), pos2(x, area.max.y)], Stroke::new(1.5, playhead_colour(&t, app.engine.transport.recording)));
        // Session reads first (owned copies), then the layout mutation: the
        // two borrow disjoint fields.
        let pos = app.position();
        let cur = s.edit.zoom.scroll;
        let mode_follow = matches!(s.edit.scrolling.as_str(), "page" | "continuous" | "center");
        let visible = x >= tl.min.x && x <= tl.max.x;
        let layout = &mut app.edit_layout;
        let (hold, follow_to) = follow_update(FollowFrame {
            playing: true,
            mode_follow,
            playhead_visible: visible,
            cur,
            last_scroll: layout.last_scroll,
            last_follow_to: layout.last_follow_to,
            hold: layout.follow_hold,
            pos,
        });
        layout.follow_hold = hold;
        layout.last_scroll = cur;
        layout.last_follow_to = follow_to;
        scroll_to = follow_to;
    }
    // Ghost of a clip move.
    if let Some(Gesture::MoveClips { clips, delta, from_track, to_track, grab_at, midi_drop: None }) = &app.gesture
        && let plan = drag_plan(ui.ctx(), s, app.engine.revision, clips, (*from_track, *to_track), *grab_at)
        && let Some(dest) = &plan.dest
    {
        for &(t, start, len) in &plan.moving {
            let d = ops::lands(dest, t);
            let start = plan
                .groups
                .iter()
                .find(|g| g.0 == d)
                .map_or(start + delta, |(_, first, slots)| ops::nearest_slot(slots, first + delta) + (start - first));
            if let Some(row) = app.edit_layout.track_visible_row(d) {
                let x0 = x_of(s, tl, start);
                let x1 = x_of(s, tl, start + len);
                painter.rect_stroke(
                    Rect::from_min_max(pos2(x0, row.top() + 1.0), pos2(x1, row.bottom() - 1.0)),
                    2.0,
                    Stroke::new(2.0, Color32::WHITE),
                    StrokeKind::Inside,
                );
            }
        }
    }
    if let Some(Gesture::MoveClips { midi_drop: Some((track, range)), .. }) = &app.gesture
        && let Some(row) = app.edit_layout.track_visible_row(*track)
    {
        let ghost = Rect::from_min_max(pos2(x_of(s, tl, range.start), row.top() + 1.0), pos2(x_of(s, tl, range.end), row.bottom() - 1.0));
        painter.rect_stroke(ghost, 2.0, Stroke::new(2.0, Tokens::current().accent), StrokeKind::Inside);
    }
    if let Some(Gesture::RenderMidiClip { clip, landing: Some((track, start)), .. }) = &app.gesture
        && let Some((_, clip)) = s.find_clip(*clip)
        && let Some(row) = app.edit_layout.track_visible_row(*track)
    {
        let ghost =
            Rect::from_min_max(pos2(x_of(s, tl, *start), row.top() + 1.0), pos2(x_of(s, tl, start.saturating_add(clip.length)), row.bottom() - 1.0));
        painter.rect_stroke(ghost, 2.0, Stroke::new(2.0, Tokens::current().accent), StrokeKind::Inside);
    }
    if let Some(Gesture::MidiClip { track, from, to }) = &app.gesture
        && let Some(r) = midi_clip_span(s, *track, *from, *to)
        && let Some(row) = app.edit_layout.track_visible_row(*track)
    {
        let ghost = Rect::from_min_max(pos2(x_of(s, tl, r.start), row.top() + 1.0), pos2(x_of(s, tl, r.end), row.bottom() - 1.0));
        painter.rect_stroke(ghost, 2.0, Stroke::new(2.0, Color32::WHITE), StrokeKind::Inside);
    }
    if let Some(Gesture::TrimStart { to, clip, .. } | Gesture::TrimEnd { to, clip, .. } | Gesture::StretchEdge { to, clip, .. }) = &app.gesture
        && let Some((tid, _)) = s.find_clip(*clip)
        && let Some(row) = app.edit_layout.track_visible_row(tid)
    {
        let x = x_of(s, tl, *to);
        painter.line_segment([pos2(x, row.top()), pos2(x, row.bottom())], Stroke::new(2.0, Color32::WHITE));
    }
    if let Some((command, length)) = roll_change {
        let _ = app.run(command, json!({"length": length}));
    }
    if let Some(at) = scroll_to {
        let _ = app.engine.execute("view.scroll", &json!({"to": at}));
    }
    if matches!(app.gesture, Some(Gesture::Fade { .. })) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeNwSe);
    } else if matches!(app.gesture, Some(Gesture::FadeCurve { .. })) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
    }
}

fn paint_beat_triggers(app: &SoundApp, painter: &egui::Painter, timeline: Rect, area: Rect, tokens: &Tokens) {
    let session = app.engine.session();
    for (sample, on_beat) in crate::ops_windows::timeline_triggers(app) {
        let x = x_of(session, timeline, sample);
        if (timeline.min.x..=timeline.max.x).contains(&x) {
            let stroke = if on_beat { Stroke::new(1.25, tokens.accent) } else { Stroke::new(0.75, tokens.accent.gamma_multiply(0.6)) };
            painter.line_segment([pos2(x, area.min.y), pos2(x, timeline.max.y)], stroke);
        }
    }
}
