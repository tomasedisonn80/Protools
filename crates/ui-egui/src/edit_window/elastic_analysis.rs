use super::{Clip, ClipId, Rect, Samples, Session, SoundApp, Stroke, Tokens, Tool, Track, Ui, json, pos2, sample_at, x_of};
use soundcraft_engine::cmd::{ElasticEvent, elastic_event_threshold, elastic_events};

pub(super) fn draw(painter: &egui::Painter, s: &Session, timeline: Rect, lane: Rect, clip: &Clip) {
    let Some(events) = elastic_events(s, clip) else { return };
    let stroke = Stroke::new(1.0, Tokens::current().accent);
    for event in events {
        draw_marker(painter, lane, x_of(s, timeline, event.at), stroke);
    }
}

fn draw_marker(painter: &egui::Painter, lane: Rect, x: f32, stroke: Stroke) {
    if lane.x_range().contains(x) {
        painter.line_segment([pos2(x, lane.top() + 3.0), pos2(x, lane.bottom() - 3.0)], stroke);
        painter.line_segment([pos2(x - 3.0, lane.top() + 3.0), pos2(x + 3.0, lane.top() + 3.0)], stroke);
    }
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
struct EventDrag {
    clip: ClipId,
    event: ElasticEvent,
    offset: Samples,
}

/// Handle marker drags before the track's normal tools. Commit once on release.
pub(super) fn handle_drag(app: &mut SoundApp, ui: &Ui, response: &egui::Response, track: &Track, (timeline, lane): (Rect, Rect)) -> bool {
    let key = response.id.with("elastic_event_drag");
    let s = app.engine.session_arc();
    if response.drag_started_by(egui::PointerButton::Primary)
        && app.gesture.is_none()
        && matches!(s.edit.tool, Tool::Smart | Tool::Grabber)
        && let Some(pointer) = ui.input(|i| i.pointer.press_origin())
        && let Some(drag) = drag_target(&s, track, timeline, pointer.x)
    {
        ui.data_mut(|data| data.insert_temp(key, drag));
    }
    let Some(drag) = ui.data(|data| data.get_temp::<EventDrag>(key)) else {
        if matches!(s.edit.tool, Tool::Smart | Tool::Grabber)
            && let Some(pointer) = response.hover_pos()
            && drag_target(&s, track, timeline, pointer.x).is_some()
        {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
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
            if at != drag.event.at {
                let _ = app.run("clip.edit_elastic_event", json!({"clip": drag.clip, "source": drag.event.source, "at": at}));
            }
        } else {
            let painter = ui.painter().with_clip_rect(lane.intersect(ui.clip_rect()));
            draw_marker(&painter, lane, x_of(&s, timeline, at), Stroke::new(2.0, Tokens::current().accent));
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
    }
    true
}

fn drag_target(s: &Session, track: &Track, timeline: Rect, x: f32) -> Option<EventDrag> {
    let at = sample_at(s, timeline, x);
    let clip = super::input::clip_at(track, at).filter(|clip| !clip.edit_locked && !clip.time_locked)?;
    let event = nearby(&elastic_events(s, clip)?, s, timeline, at)?;
    Some(EventDrag { clip: clip.id, event, offset: event.at - at })
}
