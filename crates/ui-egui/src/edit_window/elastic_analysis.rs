use super::{Clip, Rect, Samples, Session, SoundApp, Stroke, Tokens, Ui, json, pos2, x_of};
use soundcraft_engine::cmd::{ElasticEvent, elastic_events};

pub(super) fn draw(painter: &egui::Painter, s: &Session, timeline: Rect, lane: Rect, clip: &Clip) {
    let Some(events) = elastic_events(s, clip) else { return };
    let stroke = Stroke::new(1.0, Tokens::current().accent);
    for event in events {
        let x = x_of(s, timeline, event.at);
        if !lane.x_range().contains(x) {
            continue;
        }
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
