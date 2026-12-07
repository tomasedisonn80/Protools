use super::{Clip, ClipId, Rect, Samples, Session, SoundApp, Stroke, Tokens, Tool, Track, Ui, json, pos2, sample_at, x_of};
use soundcraft_engine::cmd::{ElasticEvent, WarpMap, elastic_event_threshold, elastic_events, warp_map};

pub(super) fn draw(painter: &egui::Painter, s: &Session, timeline: Rect, lane: Rect, clip: &Clip) {
    let map = warp_map(s, clip).ok();
    if let Some(events) = elastic_events(s, clip) {
        for event in events.into_iter().filter(|event| !is_anchor(map.as_ref(), event.source)) {
            draw_marker(painter, lane, x_of(s, timeline, event.at), Stroke::new(1.0, Tokens::current().accent), EditKind::Analysis);
        }
    }
    if let Some(map) = map {
        for pin in map.anchors {
            draw_marker(painter, lane, x_of(s, timeline, pin.target), Stroke::new(1.4, Tokens::current().meter_yellow), EditKind::Warp);
        }
    }
}

fn draw_marker(painter: &egui::Painter, lane: Rect, x: f32, stroke: Stroke, kind: EditKind) {
    if lane.x_range().contains(x) {
        painter.line_segment([pos2(x, lane.top() + 3.0), pos2(x, lane.bottom() - 3.0)], stroke);
        match kind {
            EditKind::Analysis => {
                painter.line_segment([pos2(x - 3.0, lane.top() + 3.0), pos2(x + 3.0, lane.top() + 3.0)], stroke);
            }
            EditKind::Warp | EditKind::Range => {
                let top = lane.top() + 2.0;
                let points = vec![pos2(x, top), pos2(x + 4.0, top + 4.0), pos2(x, top + 8.0), pos2(x - 4.0, top + 4.0)];
                painter.add(egui::Shape::convex_polygon(points, stroke.color, Stroke::NONE));
            }
        }
    }
}

fn is_anchor(map: Option<&WarpMap>, address: Samples) -> bool {
    let Some(map) = map else { return false };
    let source = address.saturating_sub(map.source_offset);
    map.anchors.binary_search_by_key(&source, |pin| pin.source).is_ok()
}

fn nearby(events: &[ElasticEvent], s: &Session, timeline: Rect, at: Samples) -> Option<ElasticEvent> {
    let cursor = x_of(s, timeline, at);
    events.iter().copied().min_by_key(|event| event.at.abs_diff(at)).filter(|event| (x_of(s, timeline, event.at) - cursor).abs() <= 6.0)
}

pub(super) fn menu(app: &mut SoundApp, ui: &mut Ui, id: soundcraft_model::ClipId, timeline: Rect, at: Samples) {
    let s = app.engine.session_arc();
    let Some((_, clip)) = s.find_clip(id).filter(|(_, clip)| clip.range().contains(at)) else { return };
    if ui.button(crate::localization::text("Analyze Elastic Events")).clicked() {
        let _ = app.run("clip.analyze_elastic_events", json!({"clip": id}));
        ui.close();
    }
    let Some(events) = elastic_events(&s, clip) else { return };
    if ui.button(crate::localization::text("Reset Analysis")).clicked() {
        let _ = app.run("clip.reset_elastic_analysis", json!({"clip": id}));
        ui.close();
    }
    if let Some(threshold) = elastic_event_threshold(&s, clip) {
        ui.menu_button(crate::localization::text("Event Confidence"), |ui| {
            for (value, label) in [(0.0, "All Events"), (0.4, "At Least 40%"), (0.6, "At Least 60%"), (0.8, "At Least 80%")] {
                if ui.selectable_label(threshold == value, crate::localization::text(label)).clicked() {
                    let _ = app.run("clip.elastic_event_confidence", json!({"clip": id, "threshold": value}));
                    ui.close();
                }
            }
        });
    }
    let editable = !clip.edit_locked && !clip.time_locked;
    if let Some(event) = nearby(&events, &s, timeline, at) {
        let map = warp_map(&s, clip).ok();
        if is_anchor(map.as_ref(), event.source) {
            return;
        }
        if ui.add_enabled(editable && event.at > clip.start, egui::Button::new(crate::localization::text("Promote to Warp Anchor"))).clicked() {
            let _ = app.run("clip.promote_elastic_event", json!({"clip": id, "source": event.source}));
            ui.close();
        }
        if ui.add_enabled(editable, egui::Button::new(crate::localization::text("Remove Analysis Event"))).clicked() {
            let _ = app.run("clip.edit_elastic_event", json!({"clip": id, "source": event.source}));
            ui.close();
        }
    } else if ui.add_enabled(editable, egui::Button::new(crate::localization::text("Add Analysis Event"))).clicked() {
        let _ = app.run("clip.edit_elastic_event", json!({"clip": id, "at": at}));
        ui.close();
    }
}

#[derive(Clone, Copy)]
enum EditKind {
    Analysis,
    Warp,
    Range,
}

#[derive(Clone, Copy)]
struct EventDrag {
    clip: ClipId,
    source: Samples,
    at: Samples,
    offset: Samples,
    kind: EditKind,
}

/// Handle marker drags before the track's normal tools. Commit once on release.
pub(super) fn handle_drag(app: &mut SoundApp, ui: &Ui, response: &egui::Response, track: &Track, (timeline, lane): (Rect, Rect)) -> bool {
    let key = response.id.with("elastic_event_drag");
    let s = app.engine.session_arc();
    if response.drag_started_by(egui::PointerButton::Primary)
        && app.gesture.is_none()
        && matches!(s.edit.tool, Tool::Smart | Tool::Grabber)
        && let Some(pointer) = ui.input(|i| i.pointer.press_origin())
        && let Some(mut drag) = drag_target(&s, track, timeline, pointer.x)
    {
        if ui.input(|i| i.modifiers.alt)
            && let Some(source) = range_source(&s, track, drag)
        {
            drag.source = source;
            drag.kind = EditKind::Range;
        }
        ui.data_mut(|data| data.insert_temp(key, drag));
    }
    let Some(drag) = ui.data(|data| data.get_temp::<EventDrag>(key)) else {
        if matches!(s.edit.tool, Tool::Smart | Tool::Grabber)
            && let Some(pointer) = response.hover_pos()
            && let Some(drag) = drag_target(&s, track, timeline, pointer.x)
        {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            if range_source(&s, track, drag).is_some() {
                egui::Tooltip::for_widget(response).show(|ui| ui.label(crate::localization::text("Alt-drag to warp within the time selection")));
            }
            return true;
        }
        return false;
    };
    let released = response.drag_stopped_by(egui::PointerButton::Primary);
    let canceled = crate::framework::escape_pressed(ui.ctx()) || !ui.input(|i| i.pointer.primary_down()) && !released;
    if released || canceled {
        ui.data_mut(|data| data.remove::<EventDrag>(key));
    }
    if !canceled
        && let Some(clip) = track.clips().iter().find(|clip| clip.id == drag.clip && clip.end() > clip.start)
        && let Some(pointer) = ui.ctx().pointer_latest_pos()
    {
        let at = sample_at(&s, timeline, pointer.x).saturating_add(drag.offset).clamp(clip.start, clip.end() - 1);
        if released {
            if at != drag.at {
                let (command, params) = match drag.kind {
                    EditKind::Analysis => ("clip.edit_elastic_event", json!({"clip": drag.clip, "source": drag.source, "at": at})),
                    EditKind::Warp => ("clip.warp_interior", json!({"clip": drag.clip, "source": drag.source, "target": at})),
                    EditKind::Range => ("clip.warp_selection", json!({"clip": drag.clip, "source": drag.source, "target": at})),
                };
                let _ = app.run(command, params);
            }
        } else {
            let painter = ui.painter().with_clip_rect(lane.intersect(ui.clip_rect()));
            let t = Tokens::current();
            let color = match drag.kind {
                EditKind::Analysis => t.accent,
                EditKind::Warp | EditKind::Range => t.meter_yellow,
            };
            draw_marker(&painter, lane, x_of(&s, timeline, at), Stroke::new(2.0, color), drag.kind);
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
    }
    true
}

fn range_source(s: &Session, track: &Track, drag: EventDrag) -> Option<Samples> {
    let range = s.edit.selection;
    let clip = track.clips().iter().find(|clip| clip.id == drag.clip)?;
    if !s.edit.selected_tracks.contains(&track.id)
        || range.start <= clip.start
        || range.end >= clip.end()
        || drag.at <= range.start
        || drag.at >= range.end
    {
        return None;
    }
    match drag.kind {
        EditKind::Analysis => drag.source.checked_sub(warp_map(s, clip).ok()?.source_offset),
        EditKind::Warp | EditKind::Range => Some(drag.source),
    }
}

fn drag_target(s: &Session, track: &Track, timeline: Rect, x: f32) -> Option<EventDrag> {
    let at = sample_at(s, timeline, x);
    let clip = super::input::clip_at(track, at).filter(|clip| !clip.edit_locked && !clip.time_locked)?;
    let map = warp_map(s, clip).ok();
    let analysis = elastic_events(s, clip).and_then(|events| {
        let mut events = events;
        events.retain(|event| !is_anchor(map.as_ref(), event.source));
        nearby(&events, s, timeline, at).map(|event| EventDrag {
            clip: clip.id,
            source: event.source,
            at: event.at,
            offset: event.at - at,
            kind: EditKind::Analysis,
        })
    });
    let warp = map.and_then(|map| {
        map.anchors
            .into_iter()
            .min_by_key(|pin| pin.target.abs_diff(at))
            .filter(|pin| (x_of(s, timeline, pin.target) - x).abs() <= 6.0)
            .map(|pin| EventDrag { clip: clip.id, source: pin.source, at: pin.target, offset: pin.target - at, kind: EditKind::Warp })
    });
    [warp, analysis].into_iter().flatten().min_by_key(|item| item.at.abs_diff(at))
}
