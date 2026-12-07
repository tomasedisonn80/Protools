use super::automation::{auto_value, automation_id, lane_range, plugin_range};
use super::input::{new_midi_clip, snap};
use super::layout::{lane_rect, pixel_span, rect, sample_at};
use super::{
    Arc, AutoParam, Clip, ClipId, Dialog, EditMode, Gesture, HashSet, Pos2, Range, Rect, Samples, Session, SoundApp, Spot, TrackId, json, ops, pos2,
};

/// The same bounded range drives the preview and the committed fade.
pub(super) fn fade_drag_range(clip: &Clip, fade_in: bool, to: Samples) -> Option<Range> {
    let end = clip.end();
    if clip.length <= 0 || end <= clip.start {
        return None;
    }
    Some(if fade_in {
        Range::new(clip.start, to.clamp(clip.start.saturating_add(1), end))
    } else {
        Range::new(to.clamp(clip.start, end.saturating_sub(1)), end)
    })
}

pub(super) fn fade_drag_preview(clip: &Clip, fade_in: bool, to: Samples) -> Option<soundcraft_model::Fade> {
    let range = fade_drag_range(clip, fade_in, to)?;
    let original = if fade_in { clip.fade_in } else { clip.fade_out };
    Some(soundcraft_model::Fade {
        len: range.end.saturating_sub(range.start),
        shape: if original.len > 0 { original.shape } else { soundcraft_model::FadeShape::SCurve },
        curvature: if original.len > 0 { original.curvature } else { 0.0 },
    })
}

pub(super) fn fade_curve_drag_value(fade: soundcraft_model::Fade, anchor: (f32, f32), height: f32, y: f32) -> f32 {
    fade.curvature_for_midpoint_gain(anchor.1 + (anchor.0 - y) / height.max(1.0))
}

pub(super) fn timeline_range(original: Option<Range>, anchor: Samples, at: Samples) -> Range {
    let at = at.clamp(0, soundcraft_time::MAX_POSITION);
    if let Some(range) = original {
        let min = range.start.saturating_neg().min(0);
        let max = soundcraft_time::MAX_POSITION.saturating_sub(range.end).max(0);
        let delta = at.saturating_sub(anchor).clamp(min, max);
        range.shifted(delta)
    } else {
        Range::new(anchor, at)
    }
}

pub(super) fn release_pos(ctx: &egui::Context, button: egui::PointerButton) -> Option<Pos2> {
    ctx.input(|i| {
        i.events.iter().rev().find_map(|event| match event {
            egui::Event::PointerButton { pos, button: released, pressed: false, .. } if *released == button => Some(*pos),
            _ => None,
        })
    })
}

pub(super) fn pan_from_ruler(app: &mut SoundApp, initial_scroll: Samples, dx: f32) {
    let zoom = app.engine.session().edit.zoom;
    let delta = soundcraft_time::to_samples(f64::from(dx) * zoom.samples_per_px);
    let to = initial_scroll.saturating_sub(delta).clamp(0, soundcraft_time::MAX_POSITION);
    if to != zoom.scroll {
        let _ = app.engine.execute("view.scroll", &json!({"to": to}));
    }
}

fn drag_breakpoint(
    engine: &mut soundcraft_engine::Engine,
    s: &Session,
    target: (TrackId, &AutoParam, &mut Samples),
    row: Option<[f32; 4]>,
    tl: Rect,
    pointer: (Samples, f32),
) {
    let (track, param, from) = target;
    let (at, pointer_y) = pointer;
    if let Some(t) = s.track(track)
        && let Some(row) = row
        && let Some(points) = t.lane(param).map(|l| l.points.as_slice())
        && let Some(i) = points.iter().position(|pt| pt.at == *from)
    {
        let lane = lane_rect(t, rect(row), tl);
        let after = i.checked_sub(1).and_then(|j| points.get(j)).map_or(0, |pt| pt.at.saturating_add(1));
        let before = points.get(i + 1).map_or(Samples::MAX, |pt| pt.at.saturating_sub(1));
        let to = snap(s, at).clamp(after, before.max(after));
        let value = auto_value(lane, lane_range(t, param), pointer_y);
        if to != *from || points.get(i).is_some_and(|pt| (pt.value - value).abs() > 1e-6) {
            let (key, pid) = (format!("breakpoint:{}", track.0), automation_id(param));
            if to != *from {
                let clear = json!({"track": track.0, "param": pid, "start": *from, "end": from.saturating_add(1)});
                let _ = engine.execute_merged("automation.clear", &clear, &key);
            }
            let _ = engine.execute_merged("automation.set_point", &json!({"track": track.0, "param": pid, "at": to, "value": value}), &key);
            *from = to;
        }
    }
}

fn prepare_pointer_drag(app: &mut SoundApp, ctx: &egui::Context, s: &Session, tl: Rect) -> Option<(Pos2, bool)> {
    let scrub = matches!(app.gesture, Some(Gesture::Scrub { .. }));
    let audition_trim = matches!(app.gesture, Some(Gesture::TrimStart { audition: true, .. } | Gesture::TrimEnd { audition: true, .. }));
    let stretching = matches!(app.gesture, Some(Gesture::StretchEdge { .. }));
    let primary = ctx.input(|i| i.pointer.primary_down());
    let cancel_pointer = !ctx.input(|i| i.focused && !i.key_pressed(egui::Key::Escape));
    if let Some(Gesture::RulerPan { origin_x, initial_scroll }) = app.gesture {
        let middle = egui::PointerButton::Middle;
        if cancel_pointer {
            app.gesture = None;
        } else if ctx.input(|i| i.pointer.button_down(middle)) {
            if let Some(p) = ctx.pointer_latest_pos() {
                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                pan_from_ruler(app, initial_scroll, p.x - origin_x);
            }
        } else {
            app.gesture = None;
            if let Some(p) = release_pos(ctx, middle) {
                pan_from_ruler(app, initial_scroll, p.x - origin_x);
            }
        }
        return None;
    }
    let cancel_preview = cancel_pointer || app.is_playing() || app.engine.transport.recording;
    if let Some(Gesture::TimelineRange { anchor, original, preview }) = &mut app.gesture {
        if cancel_preview || s.edit.link_timeline_edit {
            app.gesture = None;
        } else if !primary {
            let range = release_pos(ctx, egui::PointerButton::Primary).map(|p| timeline_range(*original, *anchor, sample_at(s, tl, p.x)));
            app.gesture = None;
            if let Some(range) = range {
                let _ = app.run("edit.select_timeline", json!({"start": range.start, "end": range.end}));
            }
        } else if let Some(p) = ctx.pointer_latest_pos() {
            *preview = timeline_range(*original, *anchor, sample_at(s, tl, p.x));
        }
        return None;
    }
    if (scrub && s.edit.tool != soundcraft_model::Tool::Scrubber) || ((scrub || audition_trim) && cancel_preview) {
        app.cancel_scrub();
        return None;
    }
    if (stretching && cancel_preview) || (cancel_pointer && matches!(app.gesture, Some(Gesture::RenderMidiClip { .. }))) {
        app.gesture = None;
        return None;
    }
    if let Some(Gesture::Scrub { track, anchor, .. }) = app.gesture
        && !primary
    {
        app.cancel_scrub();
        if let Some(p) = release_pos(ctx, egui::PointerButton::Primary) {
            let at = sample_at(s, tl, p.x).max(0);
            let _ = app.engine.execute("transport.locate", &json!({"at": at}));
            let mut select = json!({"start": anchor.unwrap_or(at), "end": at});
            if s.edit.selected_tracks.is_empty() || (anchor.is_none() && !s.edit.selected_tracks.contains(&track)) {
                select["tracks"] = json!([track.0]);
            }
            let _ = app.engine.execute("edit.select", &select);
        }
        return None;
    }
    let p = ctx.pointer_latest_pos();
    let flip = ctx.input(|i| i.modifiers.command);
    if ((audition_trim || stretching) && !primary) || !ctx.input(|i| i.pointer.any_down()) {
        finish_drag(app, ctx, s, tl, p, flip);
        return None;
    }
    Some((p?, flip))
}

/// Runs before anything is painted, against the last frame's layout.
pub(super) fn drive_drag(app: &mut SoundApp, ctx: &egui::Context) {
    if app.gesture.is_none() || matches!(app.gesture, Some(Gesture::Fader { .. } | Gesture::SendFader { .. } | Gesture::SendPan { .. })) {
        return;
    }
    let (s, tl) = (app.engine.session_arc(), rect(app.edit_layout.timeline));
    let Some((p, flip)) = prepare_pointer_drag(app, ctx, &s, tl) else { return };
    let at = sample_at(&s, tl, p.x).max(0);
    let inside = pos2(p.x.max(tl.min.x).min(tl.max.x), p.y.max(tl.min.y).min(tl.max.y));
    let rows = &app.edit_layout.rows;
    let to_track = app.edit_layout.nearest_track(inside.y);
    let mut invalid_fade = false;
    match &mut app.gesture {
        Some(Gesture::Select { track, tracks, .. }) => {
            if let Some(spanned) = to_track.and_then(|end| track_span(rows, *track, end)) {
                *tracks = spanned;
            }
        }
        Some(Gesture::MoveClips { clips, grab_at, delta, from_track, to_track: tt, midi_drop }) => {
            if let Some(t2) = to_track {
                *tt = t2;
            }
            let track = to_track.filter(|_| tl.contains(p));
            *midi_drop = preview_audio_midi_drop(ctx, &s, clips, *grab_at, (track, at), flip);
            let plan = drag_plan(ctx, &s, app.engine.revision, clips, (*from_track, *tt), *grab_at);
            *delta = move_delta(&plan, &s, *from_track, at - *grab_at, ctx.input(|i| i.modifiers.command));
        }
        Some(Gesture::SeparateMove { clip, range, from_track, to_track: destination, to }) => {
            if let Some(t2) = to_track {
                *destination = t2;
            }
            *to = drag_snap(&s, at, flip).max(0);
            let _ = (clip, range, from_track);
        }
        Some(Gesture::RenderMidiClip { clip, offset, landing }) => {
            *landing = midi_render_landing(&s, *clip, *offset, to_track, at, flip);
            ctx.set_cursor_icon(if landing.is_some() { egui::CursorIcon::Copy } else { egui::CursorIcon::NotAllowed });
        }
        Some(Gesture::TrimStart { clip, to, audition, .. }) => {
            let next = trim_drag_snap(&s, *clip, at, true, flip);
            *to = if *audition { audition_edge(&s, app.player.as_ref(), *clip, *to, next, true) } else { next };
        }
        Some(Gesture::TrimEnd { clip, to, audition, .. }) => {
            let next = trim_drag_snap(&s, *clip, at, false, flip);
            *to = if *audition { audition_edge(&s, app.player.as_ref(), *clip, *to, next, false) } else { next };
        }
        Some(Gesture::StretchEdge { clip, start, to }) => {
            let next = trim_drag_snap(&s, *clip, at, *start, flip);
            if let Some(span) = stretch_span(&s, *clip, next, *start) {
                *to = if *start { span.start } else { span.end };
            }
        }
        Some(Gesture::MidiClip { to, .. }) => *to = at,
        Some(Gesture::Fade { clip, fade_in, to, .. }) => {
            if let Some(range) = s.find_clip(*clip).and_then(|(_, c)| fade_drag_range(c, *fade_in, at)) {
                *to = if *fade_in { range.end } else { range.start };
            } else {
                invalid_fade = true;
            }
        }
        Some(Gesture::FadeCurve { clip, fade_in, curvature, anchor, height }) => {
            if let Some((_, c)) = s.find_clip(*clip).filter(|(_, c)| c.length > 0) {
                let fade = if *fade_in { c.fade_in } else { c.fade_out };
                if fade.len > 0 {
                    *curvature = fade_curve_drag_value(fade, *anchor, *height, p.y);
                } else {
                    invalid_fade = true;
                }
            } else {
                invalid_fade = true;
            }
        }
        Some(Gesture::Scrub { track, last, anchor }) if at != *last => {
            if let Some(player) = &app.player {
                player.scrub(&s, *track, *last, at);
            }
            *last = at;
            if anchor.is_some() {
                app.engine.session_mut().edit.playhead = at;
                app.engine.transport_requests.push(soundcraft_engine::TransportRequest::Scrub(at));
            } else {
                let _ = app.engine.execute("transport.locate", &json!({"at": at}));
            }
        }
        Some(Gesture::Breakpoint { track, param, at: from }) => {
            let row = rows.iter().find(|(id, _)| *id == track.0).map(|(_, row)| *row);
            drag_breakpoint(&mut app.engine, &s, (*track, param, from), row, tl, (at, p.y));
        }
        Some(Gesture::PencilPattern(pattern)) => {
            if let Some(track) = s.track(pattern.track)
                && let Some((_, row)) = rows.iter().find(|(id, _)| *id == pattern.track.0)
            {
                let lane = lane_rect(track, rect(*row), tl);
                super::automation::update_pencil_pattern(pattern, &s, track, lane, tl, p);
                ctx.request_repaint();
            }
        }
        Some(Gesture::Pencil { track, points }) => {
            if let Some(t) = s.track(*track)
                && let Some(param) = AutoParam::parse(&t.view)
                && let Some((_, row)) = rows.iter().find(|(i, _)| *i == t.id.0)
            {
                let lane = lane_rect(t, rect(*row), tl);
                let (lo, hi, _) = param.range();
                let (lo, hi) = if matches!(param, AutoParam::Volume | AutoParam::SendLevel(_)) {
                    (-60.0, 12.0)
                } else if matches!(param, AutoParam::Plugin { .. }) {
                    plugin_range(t, &param)
                } else {
                    (lo, hi)
                };
                let k = ((lane.max.y - 4.0 - p.y) / (lane.height() - 8.0)).clamp(0.0, 1.0);
                if points.last().is_none_or(|(a, _)| pixel_span(&s, *a, at).abs() > 3.0) {
                    points.push((at, lo + (hi - lo) * k));
                }
            }
        }
        _ => {}
    }
    if invalid_fade {
        app.gesture = None;
    }
    if let Some(Gesture::Select { track, anchor, tracks }) = &app.gesture
        && let Some(params) = drag_selection_params(&s, *track, *anchor, at, tracks)
    {
        let _ = app.run("edit.select", params);
    }
    let out = p - inside;
    if out != egui::Vec2::ZERO && matches!(app.gesture, Some(Gesture::Select { .. } | Gesture::MoveClips { .. } | Gesture::RenderMidiClip { .. })) {
        let k = 12.0 * ctx.input(|i| i.stable_dt).min(0.1);
        if out.x != 0.0 {
            let _ = app.engine.execute("view.scroll", &json!({"by_px": out.x * k}));
        }
        let height = app.edit_layout.scrolling_timeline().height();
        app.edit_layout.scroll_by(out.y * k, height);
        ctx.request_repaint();
    }
}

fn track_span(rows: &[(u64, [f32; 4])], start: TrackId, end: TrackId) -> Option<Vec<TrackId>> {
    let row = |track: TrackId| rows.iter().position(|(id, _)| *id == track.0);
    let (a, b) = (row(start)?, row(end)?);
    Some(rows[a.min(b)..=a.max(b)].iter().map(|(id, _)| TrackId(*id)).collect())
}

fn drag_selection_params(s: &Session, origin: TrackId, anchor: Samples, at: Samples, tracks: &[TrackId]) -> Option<serde_json::Value> {
    let range = Range::new(anchor, snap(s, at));
    (tracks != s.edit.selected_tracks.as_slice() || range != s.edit.selection)
        .then(|| json!({"tracks": tracks, "start": range.start, "end": range.end, "origin_track": origin}))
}

fn finish_drag(app: &mut SoundApp, ctx: &egui::Context, s: &Session, tl: Rect, p: Option<Pos2>, flip: bool) {
    let trim_release = |clip, to, start, audition| {
        if audition { p.map_or(to, |p| trim_drag_snap(s, clip, sample_at(s, tl, p.x).max(0), start, flip)) } else { to }
    };
    if matches!(app.gesture, Some(Gesture::TrimStart { audition: true, .. } | Gesture::TrimEnd { audition: true, .. }))
        && let Some(player) = &app.player
    {
        player.stop_scrub();
    }
    match app.gesture.take() {
        Some(Gesture::Select { track, anchor, tracks }) => {
            // The pointer may release on the frame immediately after the gesture started.
            // Commit its position even when no held frame reached drive_drag.
            if let Some(p) = p {
                let rows = &app.edit_layout.rows;
                let y = p.y.max(tl.min.y).min(tl.max.y);
                let tracks = app.edit_layout.nearest_track(y).and_then(|end| track_span(rows, track, end)).unwrap_or(tracks);
                let at = sample_at(s, tl, p.x).max(0);
                if let Some(params) = drag_selection_params(s, track, anchor, at, &tracks) {
                    let _ = app.run("edit.select", params);
                }
            }
        }
        Some(Gesture::MoveClips { clips, delta, from_track, to_track, grab_at, .. }) => {
            if let [clip] = clips.as_slice()
                && let Some(point) = release_pos(ctx, egui::PointerButton::Primary)
                && crate::panels::hosted_sample::drop_clip(app, ctx, point, *clip)
            {
                return;
            }
            let landing = p.filter(|point| tl.contains(*point)).and_then(|point| {
                let track = app.edit_layout.nearest_track(point.y);
                audio_midi_landing(s, &clips, grab_at, track, sample_at(s, tl, point.x), flip)
            });
            if let ([clip], Some((track, span))) = (clips.as_slice(), landing) {
                let _ = app.run("edit.drop_audio_as_midi", json!({"clip": clip, "track": track, "at": span.start}));
            } else {
                drop_clips(app, clips, delta, from_track, to_track);
            }
        }
        Some(Gesture::SeparateMove { clip, range, from_track, to_track, to }) => {
            if let Some(point) = p.filter(|point| tl.contains(*point)) {
                let track = app.edit_layout.nearest_track(point.y).unwrap_or(to_track);
                let _ = app
                    .run("edit.separate_selection_move", json!({"clip": clip.0, "start": range.start, "end": range.end, "track": track.0, "to": to}));
            }
            let _ = (from_track, to_track);
        }
        Some(Gesture::RenderMidiClip { clip, offset, .. }) => {
            if let Some(p) = p.filter(|point| tl.contains(*point)) {
                let track = app.edit_layout.nearest_track(p.y);
                let at = sample_at(s, tl, p.x);
                if let Some((track, at)) = midi_render_landing(s, clip, offset, track, at, flip) {
                    let _ = app.run("clip.render_midi", json!({"clip": clip, "track": track, "at": at}));
                }
            }
        }
        Some(Gesture::Fade { clip, fade_in, to, .. }) => {
            let to = p.map_or(to, |p| sample_at(s, tl, p.x).max(0));
            if let Some(fade) = s.find_clip(clip).and_then(|(_, c)| fade_drag_preview(c, fade_in, to)) {
                let _ = app.run(
                    "edit.fades_create",
                    json!({"clip": clip.0, "side": if fade_in { "in" } else { "out" }, "length": fade.len, "shape": fade.shape.label(), "curvature": fade.curvature}),
                );
            }
        }
        Some(Gesture::FadeCurve { clip, fade_in, curvature, anchor, height }) => {
            if let Some((_, c)) = s.find_clip(clip).filter(|(_, c)| c.length > 0) {
                let fade = if fade_in { c.fade_in } else { c.fade_out };
                let curvature = p.map_or(curvature, |p| fade_curve_drag_value(fade, anchor, height, p.y));
                if fade.len > 0 && (fade.curvature - curvature).abs() > 1e-6 {
                    let _ = app.run(
                        "edit.fades_create",
                        json!({"clip": clip.0, "side": if fade_in { "in" } else { "out" }, "length": fade.len, "shape": fade.shape.label(), "curvature": curvature}),
                    );
                }
            }
        }
        Some(Gesture::TrimStart { clip, to, audition, .. }) => trim_clip(app, clip, trim_release(clip, to, true, audition), true),
        Some(Gesture::TrimEnd { clip, to, audition, .. }) => trim_clip(app, clip, trim_release(clip, to, false, audition), false),
        Some(Gesture::StretchEdge { clip, start, to }) => {
            let to = trim_release(clip, to, start, true);
            if let Some(span) = stretch_span(s, clip, to, start)
                && s.find_clip(clip).is_some_and(|(_, original)| original.range() != span)
            {
                let _ = app.run("edit.tce_to_timeline", json!({"clip": clip.0, "start": span.start, "end": span.end}));
            }
        }
        Some(Gesture::MidiClip { track, from, to }) => new_midi_clip(app, s, track, from, to),
        Some(Gesture::PencilPattern(mut pattern)) => {
            if let Some(pointer) = p
                && let Some(track) = s.track(pattern.track)
                && let Some((_, row)) = app.edit_layout.rows.iter().find(|(id, _)| *id == pattern.track.0)
            {
                let lane = lane_rect(track, rect(*row), tl);
                super::automation::update_pencil_pattern(&mut pattern, s, track, lane, tl, pointer);
            }
            let (low, high) = super::automation::pencil_pattern_values(&pattern);
            let _ = app.run(
                "automation.draw_pattern",
                json!({
                    "track": pattern.track.0, "param": automation_id(&pattern.param), "shape": pattern.shape.id(),
                    "start": pattern.start.min(pattern.end), "end": pattern.start.max(pattern.end), "low": low, "high": high,
                }),
            );
        }
        Some(Gesture::Pencil { track, points }) => {
            if let Some(param) = s.track(track).and_then(|t| AutoParam::parse(&t.view)) {
                let pid = automation_id(&param);
                for (a, v) in points {
                    let _ = app.run("automation.set_point", json!({"track": track.0, "param": pid, "at": a, "value": v}));
                }
            }
        }
        Some(Gesture::ZoomBox { start }) => {
            let Some(p) = p else { return };
            let a = sample_at(s, tl, start.min(p.x)).max(0);
            let b = sample_at(s, tl, start.max(p.x)).max(0);
            if b > a {
                let _ = app.run("view.zoom_to_range", json!({"start": a, "end": b, "width_px": tl.width()}));
                app.edit_layout.zoom_once = false;
            }
        }
        _ => {}
    }
}

fn audition_edge(s: &Session, player: Option<&soundcraft_playback::Player>, id: ClipId, from: Samples, to: Samples, start: bool) -> Samples {
    let shuffle = s.edit.edit_mode == EditMode::Shuffle;
    let Some(edge) = ops::preview_trim_edge(s, id, to, start, shuffle) else { return to };
    if edge != from
        && let Some(player) = player
        && let Some((track, clip)) = s.find_clip(id)
    {
        player.scrub_clip(s, track, clip, from, edge);
    }
    edge
}

fn stretch_span(s: &Session, id: ClipId, to: Samples, start: bool) -> Option<Range> {
    let (track, clip) = s.find_clip(id)?;
    let original = clip.range();
    if original.is_empty() || original.start < 0 {
        return None;
    }
    let others = s.track(track)?.clips().iter().filter(|other| other.id != id);
    if start {
        let limit = others.filter(|other| other.start < clip.start).map(Clip::end).max().unwrap_or(0).clamp(0, original.start);
        Some(Range::new(to.clamp(limit, original.end - 1), original.end))
    } else {
        let limit = others.filter(|other| other.start > clip.start).map(|other| other.start).min().unwrap_or(soundcraft_time::MAX_POSITION);
        Some(Range::new(original.start, to.clamp(original.start + 1, limit.max(original.end))))
    }
}

/// Grid snapping while dragging; holding Cmd/Ctrl swaps Grid and Slip.
pub(super) fn drag_snap(s: &Session, at: Samples, flip: bool) -> Samples {
    drag_snap_excluding(s, at, flip, &[])
}

/// Grid snapping that ignores boundaries belonging to clips changed by the gesture.
pub(super) fn drag_snap_excluding(s: &Session, at: Samples, flip: bool, excluded: &[ClipId]) -> Samples {
    if s.edit.edit_mode.is_grid() != flip { s.snap_to_grid_excluding(at, excluded) } else { at }
}

/// Snap a trim while preserving the clip edge when the pointer returns to its origin.
pub(super) fn trim_drag_snap(s: &Session, clip: ClipId, at: Samples, start: bool, flip: bool) -> Samples {
    let origin = s.find_clip(clip).map(|(_, clip)| if start { clip.start } else { clip.end() });
    if origin == Some(at) { at } else { drag_snap_excluding(s, at, flip, &[clip]) }
}

/// What a clip drag works out once per target track rather than every frame: where the tracks go
/// (None when the clips can't land there), each destination's earliest clip and Shuffle slots,
/// the clips that move (track, start, length) and the clip Grid snaps.
pub(super) struct DragPlan {
    pub(super) dest: Option<Vec<(TrackId, TrackId)>>,
    pub(super) groups: Vec<(TrackId, Samples, Vec<Samples>)>,
    pub(super) moving: Vec<(TrackId, Samples, Samples)>,
    moving_ids: Vec<ClipId>,
    grabbed: Option<Clip>,
}

/// The [`DragPlan`] for `clips` grabbed at `grab_at` on track `from` and dragged onto `to`, kept
/// until the document, the Edit mode or the target changes.
pub(super) fn drag_plan(
    ctx: &egui::Context,
    s: &Session,
    revision: u64,
    clips: &[ClipId],
    (from, to): (TrackId, TrackId),
    grab_at: Samples,
) -> Arc<DragPlan> {
    type Key = (u64, EditMode, Vec<ClipId>, TrackId, TrackId, Samples);
    let id = egui::Id::unique("clip_drag_plan");
    let key: Key = (revision, s.edit.edit_mode, clips.to_vec(), from, to, grab_at);
    if let Some((k, plan)) = ctx.data(|d| d.get_temp::<(Key, Arc<DragPlan>)>(id))
        && k == key
    {
        return plan;
    }
    let dest = if to == from { Some(Vec::new()) } else { ops::destinations(s, clips, from, to) };
    let groups = match &dest {
        Some(d) if s.edit.edit_mode == EditMode::Shuffle => {
            ops::shuffle_groups(s, clips, d).into_iter().map(|(t, first)| (t, first, ops::shuffle_slots(s, t, clips))).collect()
        }
        _ => Vec::new(),
    };
    let ids: HashSet<ClipId> = clips.iter().copied().collect();
    let movable = |c: &&Clip| ids.contains(&c.id) && !ops::locked(c);
    let moving: Vec<_> = s.tracks.iter().flat_map(|t| t.clips().iter().filter(movable).map(|c| (t.id, c.start, c.length))).collect();
    let moving_ids: Vec<_> = s.tracks.iter().flat_map(|t| t.clips().iter().filter(movable).map(|c| c.id)).collect();
    let mine: Vec<&Clip> = s.track(from).map(|t| t.clips().iter().filter(movable).collect()).unwrap_or_default();
    let grabbed = mine.iter().rev().find(|c| c.range().contains(grab_at)).or_else(|| mine.iter().min_by_key(|c| c.start)).map(|c| (*c).clone());
    let plan = Arc::new(DragPlan { dest, groups, moving, moving_ids, grabbed });
    ctx.data_mut(|d| d.insert_temp(id, (key, Arc::clone(&plan))));
    plan
}

/// How far a Grabber drag by `raw` from track `from` takes the clips in the current Edit mode.
/// Shuffle lands the earliest clip bound for the target track on a slot there, as
/// `edit.move_clips` does; Grid snaps the grabbed clip.
fn move_delta(plan: &DragPlan, s: &Session, from: TrackId, raw: Samples, flip: bool) -> Samples {
    let track_changed = plan.dest.as_ref().is_some_and(|dest| ops::lands(dest, from) != from);
    if raw == 0 && !track_changed {
        return 0;
    }
    let mode = s.edit.edit_mode;
    if mode == EditMode::Shuffle {
        let to = plan.dest.as_ref().map_or(from, |d| ops::lands(d, from));
        plan.groups
            .iter()
            .find(|g| g.0 == to)
            .map_or(raw, |(_, first, slots)| ops::nearest_slot(slots, first.saturating_add(raw)).saturating_sub(*first))
    } else if mode.is_grid() != flip
        && let Some(c) = &plan.grabbed
    {
        ops::grid_delta(s, c, raw, mode == EditMode::GridRelative, &plan.moving_ids)
    } else {
        raw
    }
}

/// The dragged clips with one from the grabbed track first: `edit.move_clips` sends that track to
/// the target and the others along with it.
fn grabbed_first(s: &Session, clips: &[ClipId], from: TrackId) -> Vec<ClipId> {
    let mut v = clips.to_vec();
    v.sort_by_key(|c| s.find_clip(*c).is_none_or(|(t, _)| t != from));
    v
}

fn drop_clips(app: &mut SoundApp, clips: Vec<ClipId>, delta: Samples, from: TrackId, to: TrackId) {
    let s = app.engine.session();
    if let [clip] = clips.as_slice() {
        let source = s.find_clip(*clip).map(|(_, clip)| clip.clone()).filter(|clip| clip.is_audio());
        if let Some(clip) = source
            && s.track(to).is_some_and(|track| track.format.channels() == 1)
            && let Some(selected) = s.edit.selected_tracks.iter().copied().find(|track| *track != to)
            && s.track(selected).is_some_and(|track| track.format.channels() == 1)
            && s.pool.get(clip.source().unwrap_or(soundcraft_model::SourceId(u64::MAX))).is_some_and(|audio| audio.buffer.channels.len() == 2)
        {
            let tracks = [to, selected];
            let _ = app.run("edit.spread_channels", json!({"clip": clip.id, "tracks": tracks.map(|track| track.0), "at": clip.start + delta}));
            return;
        }
    }
    let spot = Spot::clips(s, grabbed_first(s, &clips, from), (to != from).then_some(to), delta);
    spot_or_run(app, spot);
}

fn preview_audio_midi_drop(
    ctx: &egui::Context,
    s: &Session,
    clips: &[ClipId],
    grab_at: Samples,
    (track, at): (Option<TrackId>, Samples),
    flip: bool,
) -> Option<(TrackId, Range)> {
    let landing = audio_midi_landing(s, clips, grab_at, track, at, flip)?;
    ctx.set_cursor_icon(egui::CursorIcon::Copy);
    Some(landing)
}

fn audio_midi_landing(s: &Session, clips: &[ClipId], grab_at: Samples, track: Option<TrackId>, at: Samples, flip: bool) -> Option<(TrackId, Range)> {
    let [id] = clips else { return None };
    let track = track?;
    if !s.track(track)?.kind.is_midi() {
        return None;
    }
    let (_, clip) = s.find_clip(*id)?;
    let offset = grab_at.saturating_sub(clip.start);
    let start = drag_snap(s, at.saturating_sub(offset).max(0), flip).max(0);
    soundcraft_engine::cmd::audio_midi_drop_range(s, *id, track, start).map(|range| (track, range))
}

fn midi_render_landing(s: &Session, id: ClipId, offset: Samples, track: Option<TrackId>, at: Samples, flip: bool) -> Option<(TrackId, Samples)> {
    let (source, clip) = s.find_clip(id)?;
    let target = s.track(track?)?;
    let format = soundcraft_engine::cmd::midi_render_format(s, clip, source)?;
    if target.kind != soundcraft_model::TrackKind::Audio || target.inactive || target.frozen || target.format != format {
        return None;
    }
    let at = drag_snap(s, at.saturating_sub(offset).max(0), flip).max(0);
    Some((target.id, at))
}

fn trim_clip(app: &mut SoundApp, clip: ClipId, to: Samples, start: bool) {
    if let Some((current, neighbor)) = soundcraft_engine::cmd::overlap_trim_edges(app.engine.session(), clip, start) {
        if to != current {
            let _ = app.run("edit.trim_overlap", json!({"clip": clip, "edge": if start { "start" } else { "end" }, "by": to - current}));
        }
        let _ = neighbor;
        return;
    }
    if soundcraft_engine::cmd::is_clip_group_trim_member(app.engine.session(), clip) {
        let edge = if start { "start" } else { "end" };
        let _ = app.run("clip.trim_group", json!({"clip": clip, "edge": edge, "to": to}));
        return;
    }
    if soundcraft_engine::cmd::is_loop_resize_edge(app.engine.session(), clip, start) {
        let edge = if start { "start" } else { "end" };
        let _ = app.run("clip.resize_loop", json!({"clip": clip, "edge": edge, "to": to}));
        return;
    }
    if !start && soundcraft_engine::cmd::is_loop_period_edge(app.engine.session(), clip) {
        let _ = app.run("clip.set_loop_period", json!({"clip": clip, "to": to}));
        return;
    }
    let spot = Spot::trim(app.engine.session(), clip, start, to);
    spot_or_run(app, spot);
}

/// Spot mode can place clips at a stopped external address or ask for an exact position.
pub(super) fn spot_or_run(app: &mut SoundApp, spot: Option<Spot>) {
    let Some(mut spot) = spot else { return };
    if app.engine.session().edit.edit_mode == EditMode::Spot {
        if !matches!(spot.target, crate::dialogs::spot::Target::Clips { .. }) || !app.engine.session().edit.flag("options.auto_spot_clips") {
            app.dialogs.set(Dialog::Spot(spot));
            return;
        }
        let Some(at) = app.external_spot_position() else {
            app.ui.status = crate::localization::text("Waiting for a stopped external timecode position").into();
            app.dialogs.set(Dialog::Spot(spot));
            return;
        };
        spot.start = at;
    }
    if let Some((id, params)) = spot.command(app.engine.session()) {
        let _ = app.run(&id, params);
    }
}
