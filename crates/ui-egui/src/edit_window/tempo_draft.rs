//! The uncommitted Pencil stroke and its three shaping handles.

use super::tempo_editor::BpmViewport;
use egui::{Key, Modifiers, Pos2, Rect, Sense, Stroke, Ui, Vec2, WidgetInfo, pos2};
use soundcraft_engine::tempo_draw::{MAX_TRACE_POINTS, interpolate, sample};
use soundcraft_time::{MAX_POSITION, TempoEvent};

#[derive(Clone, Debug, Default)]
pub(super) struct Draft {
    pub drawing: bool,
    points: Vec<TempoEvent>,
    offsets: [f64; 3],
}

impl Draft {
    pub fn pending(&self) -> bool {
        !self.drawing && self.points.len() >= 2
    }

    pub fn push(&mut self, mut point: TempoEvent) {
        point.tick = point.tick.clamp(0, MAX_POSITION - 1);
        if self.points.len() >= MAX_TRACE_POINTS - 1 {
            // Make space for both the remaining gesture and its possibly interpolated midpoint.
            let last = self.points.last().copied();
            self.points = self.points.iter().step_by(2).copied().collect();
            if let Some(last) = last
                && self.points.last().is_some_and(|current| current.tick != last.tick)
            {
                self.points.push(last);
            }
        }
        match self.points.binary_search_by_key(&point.tick, |p| p.tick) {
            Ok(index) => self.points[index] = point,
            Err(index) => self.points.insert(index, point),
        }
    }

    fn handles(&self) -> Vec<(usize, TempoEvent)> {
        let (Some(first), Some(last)) = (self.points.first().copied(), self.points.last().copied()) else { return Vec::new() };
        if first == last {
            return vec![(0, first)];
        }
        let tick = first.tick + (last.tick - first.tick) / 2;
        let mut handles = vec![(0, first)];
        if tick > first.tick {
            let right = self.points.partition_point(|point| point.tick < tick);
            let midpoint = TempoEvent { tick, bpm: interpolate(self.points[right - 1], self.points[right], tick) };
            handles.push((1, midpoint));
        }
        handles.push((2, last));
        handles
    }

    pub fn points(&self) -> Vec<TempoEvent> {
        if self.offsets == [0.0; 3] {
            return self.points.clone();
        }
        let handles = self.handles();
        let mut points = self.points.clone();
        for &(_, point) in &handles {
            if let Err(index) = points.binary_search_by_key(&point.tick, |p| p.tick) {
                points.insert(index, point);
            }
        }
        for (pair_index, pair) in handles.windows(2).enumerate() {
            let [(a, start), (b, end)] = pair else { continue };
            let left = TempoEvent { tick: start.tick, bpm: self.offsets[*a] };
            let right = TempoEvent { tick: end.tick, bpm: self.offsets[*b] };
            for point in points.iter_mut().filter(|point| (point.tick > left.tick || pair_index == 0) && point.tick <= right.tick) {
                point.bpm = (point.bpm + interpolate(left, right, point.tick)).clamp(5.0, 1000.0);
            }
        }
        points
    }

    // Returns true when a pointer release or a keyboard action accepts the preview.
    pub fn show(&mut self, ui: &mut Ui, painter: &egui::Painter, row: Rect, viewport: BpmViewport, x_at: impl Fn(i64) -> f32, interval: i64) -> bool {
        let colour = crate::theme::Tokens::current().accent;
        let mut apply = false;
        let location = |point: TempoEvent| pos2(x_at(point.tick), viewport.y_of(row, point.bpm));
        if self.pending() {
            for (index, point) in self.handles() {
                let bpm = (point.bpm + self.offsets[index]).clamp(5.0, 1000.0);
                let center = location(TempoEvent { bpm, ..point });
                if !row.contains(center) {
                    continue;
                }
                let id = ui.scope_id().with(("drawn_tempo_handle", index));
                let label = ["Start tempo handle", "Midpoint tempo handle", "End tempo handle"][index];
                let hit = Rect::from_center_size(center, Vec2::splat(20.0)).intersect(row);
                let response = ui.interact(hit, id, Sense::click_and_drag());
                response.widget_info(|| WidgetInfo::slider(true, bpm, crate::localization::text(label)));
                if response.clicked() || response.drag_started() {
                    response.request_focus();
                }
                if response.dragged() || response.drag_stopped() {
                    if let Some(pointer) = response.interact_pointer_pos() {
                        self.offsets[index] = viewport.bpm_at(row, pointer.y).clamp(5.0, 1000.0) - point.bpm;
                    }
                    apply |= response.drag_stopped();
                }
                if response.has_focus() {
                    ui.memory_mut(|memory| memory.set_focus_lock_filter(id, egui::EventFilter { vertical_arrows: true, ..Default::default() }));
                    let (delta, enter) = ui.input_mut(|input| {
                        let up = input.consume_key(Modifiers::NONE, Key::ArrowUp);
                        let down = input.consume_key(Modifiers::NONE, Key::ArrowDown);
                        (i32::from(up) - i32::from(down), input.consume_key(Modifiers::NONE, Key::Enter))
                    });
                    if delta != 0 {
                        self.offsets[index] = (point.bpm + self.offsets[index] + f64::from(delta)).clamp(5.0, 1000.0) - point.bpm;
                    }
                    apply |= enter;
                }
            }
        }
        let points = self.points();
        if let Ok(events) = sample(&points, interval) {
            let mut steps = Vec::with_capacity(events.len() * 2);
            if let Some(first) = events.first().copied() {
                steps.push(location(first));
            }
            for pair in events.windows(2) {
                steps.push(pos2(x_at(pair[1].tick), viewport.y_of(row, pair[0].bpm)));
                steps.push(location(pair[1]));
            }
            painter.add(egui::Shape::line(steps, Stroke::new(1.7, colour)));
            for point in events {
                painter.circle_filled(location(point), 2.0, colour);
            }
        } else if points.len() >= 2 {
            painter.add(egui::Shape::line(points.iter().copied().map(location).collect(), Stroke::new(1.7, colour)));
        }
        if self.pending() {
            for (index, point) in self.handles() {
                let center: Pos2 = location(TempoEvent { bpm: (point.bpm + self.offsets[index]).clamp(5.0, 1000.0), ..point });
                let id = ui.scope_id().with(("drawn_tempo_handle", index));
                let focused = ui.memory(|memory| memory.has_focus(id));
                painter.circle_stroke(center, if focused { 6.0 } else { 5.0 }, Stroke::new(2.0, colour));
            }
        }
        apply
    }
}
