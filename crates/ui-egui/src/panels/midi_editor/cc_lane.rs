//! Piano-roll envelope for one clip, MIDI channel and control-change number.

use super::{Part, Roll, SoundApp};
use crate::localization::text;
use crate::theme::Tokens;
use egui::{Pos2, Rect, Sense, Stroke, Ui, pos2};
use serde_json::json;
use soundcraft_midi::{CtrlEvent, CtrlKind};
use soundcraft_model::ClipId;
use std::collections::BTreeMap;

const MAX_POINTS: usize = 4096;

#[derive(Clone, Debug)]
pub(super) struct CcLane {
    pub(super) open: bool,
    controller: u8,
    channel: u8,
    gesture: Option<CcGesture>,
}

impl Default for CcLane {
    fn default() -> Self {
        Self { open: false, controller: 1, channel: 1, gesture: None }
    }
}

impl CcLane {
    pub(super) fn cancel(&mut self) {
        self.gesture = None;
    }
}

#[derive(Clone, Debug)]
struct CcGesture {
    clip: ClipId,
    edit: CcEdit,
}

#[derive(Clone, Debug)]
enum CcEdit {
    Draw { points: BTreeMap<i64, u8>, last: (i64, u8) },
    Move { index: usize, original: CtrlEvent },
}

fn to_pos(grid: &Roll<'_>, part: &Part<'_>, plot: Rect, tick: i64, value: u8) -> Pos2 {
    pos2(grid.part_x(part, tick), plot.bottom() - plot.height() * f32::from(value) / 127.0)
}

fn point_at(grid: &Roll<'_>, part: &Part<'_>, plot: Rect, pos: Pos2) -> (i64, u8) {
    let tick = grid.snap((pos.x - grid.part_x(part, 0)) / grid.px_per_tick).clamp(0, part.length - 1);
    let value = ((plot.bottom() - pos.y) / plot.height() * 127.0).round().clamp(0.0, 127.0) as u8;
    (tick, value)
}

/// Connect the sampled pointer positions on the local musical grid, including both endpoints.
fn stroke_points(points: &mut BTreeMap<i64, u8>, from: (i64, u8), to: (i64, u8), step: i64) -> bool {
    let lo = from.0.min(to.0).div_euclid(step);
    let hi = from.0.max(to.0).div_euclid(step);
    if hi.abs_diff(lo) >= MAX_POINTS as u64 {
        return false;
    }
    if from.0 != to.0 {
        for index in lo..=hi {
            let tick = index.saturating_mul(step);
            if (from.0.min(to.0)..=from.0.max(to.0)).contains(&tick) {
                let fraction = (tick - from.0) as f64 / (to.0 - from.0) as f64;
                let value = (f64::from(from.1) + (f64::from(to.1) - f64::from(from.1)) * fraction).round() as u8;
                points.insert(tick, value);
            }
        }
    }
    points.insert(to.0, to.1);
    points.len() <= MAX_POINTS
}

pub(super) fn show(app: &mut SoundApp, ui: &mut Ui, grid: &Roll<'_>, part: &Part<'_>, pencil: bool) {
    let lane = &mut app.midi.cc_lane;
    let mut header =
        ui.new_child(egui::UiBuilder::new().id_salt("midi_cc_header").max_rect(grid.vel).layout(egui::Layout::top_down(egui::Align::Min)));
    let controls = header.horizontal(|ui| {
        let controller = ui.label(text("Controller number"));
        let changed_cc = ui.add(egui::DragValue::new(&mut lane.controller).range(0..=127)).labelled_by(controller.id).changed();
        let channel = ui.label(text("MIDI channel"));
        let changed_channel = ui.add(egui::DragValue::new(&mut lane.channel).range(1..=16)).labelled_by(channel.id).changed();
        ui.label(part.label());
        changed_cc || changed_channel
    });
    if controls.inner || lane.gesture.as_ref().is_some_and(|gesture| gesture.clip != part.clip.id) {
        lane.cancel();
    }

    let plot = Rect::from_min_max(
        pos2(grid.part_x(part, 0), controls.response.rect.bottom() + 4.0),
        pos2(grid.part_x(part, part.length), grid.vel.bottom() - 5.0),
    );
    if !plot.is_positive() {
        return;
    }
    let locked = part.clip.edit_locked || part.clip.time_locked;
    let response = ui.interact(plot, ui.scope_id().with("midi_cc_points"), Sense::click_and_drag());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Canvas, !locked, text("MIDI controller points")));
    let painter = ui.painter().with_clip_rect(grid.vel);
    let theme = Tokens::current();
    painter.rect_filled(plot, 0.0, theme.panel_bg2);
    let controller = lane.controller;
    let channel = lane.channel - 1;
    let events = || {
        part.sequence.ctrls.iter().enumerate().filter(|(_, cc)| {
            cc.channel == channel && cc.kind == CtrlKind::Cc(controller) && (0..part.length).contains(&cc.tick) && (0..=127).contains(&cc.value)
        })
    };
    let hit = |pos: Pos2| events().rev().find(|(_, cc)| to_pos(grid, part, plot, cc.tick, cc.value as u8).distance(pos) <= 6.0);
    let mut previous: Option<Pos2> = None;
    for (_, event) in events() {
        let pos = to_pos(grid, part, plot, event.tick, event.value as u8);
        if let Some(last) = previous {
            let elbow = pos2(pos.x, last.y);
            painter.line_segment([last, elbow], Stroke::new(1.0, theme.accent));
            painter.line_segment([elbow, pos], Stroke::new(1.0, theme.accent));
        }
        painter.circle_filled(pos, 3.0, theme.accent);
        previous = Some(pos);
    }
    if locked {
        lane.cancel();
        return;
    }
    let mut params = json!({"clip": part.clip.id.0, "controller": controller, "channel": channel});
    if response.drag_started_by(egui::PointerButton::Primary)
        && let Some(at) = ui.input(|input| input.pointer.press_origin())
    {
        let first = point_at(grid, part, plot, at);
        let edit = if let Some((index, event)) = hit(at) {
            Some(CcEdit::Move { index, original: *event })
        } else if pencil {
            Some(CcEdit::Draw { points: BTreeMap::from([first]), last: first })
        } else {
            None
        };
        lane.gesture = edit.map(|edit| CcGesture { clip: part.clip.id, edit });
    }
    let point_args = |(tick, value)| json!({"tick": tick, "value": value});
    let mut changed = false;
    if let Some(gesture) = lane.gesture.as_mut() {
        let released = response.drag_stopped_by(egui::PointerButton::Primary);
        if (response.dragged_by(egui::PointerButton::Primary) || released)
            && let Some(pointer) = response.interact_pointer_pos()
        {
            let next = point_at(grid, part, plot, pointer);
            match &mut gesture.edit {
                CcEdit::Draw { points, last } => {
                    if !stroke_points(points, *last, next, grid.grid_ticks) {
                        lane.cancel();
                        app.ui.status = text("Use a shorter controller gesture.").to_owned();
                        return;
                    }
                    *last = next;
                    if released {
                        params["points"] = json!(points.iter().map(|(&tick, &value)| point_args((tick, value))).collect::<Vec<_>>());
                        changed = true;
                    } else {
                        for (&tick, &value) in &*points {
                            painter.circle_filled(to_pos(grid, part, plot, tick, value), 3.0, theme.accent);
                        }
                    }
                }
                CcEdit::Move { index, original } => {
                    if released && next != (original.tick, original.value as u8) {
                        params["move"] =
                            json!({"index": index, "expected": point_args((original.tick, original.value as u8)), "point": point_args(next)});
                        changed = true;
                    } else if !released {
                        painter.circle_stroke(to_pos(grid, part, plot, next.0, next.1), 4.0, Stroke::new(1.5, theme.accent));
                    }
                }
            }
        }
        if released || !ui.input(|input| input.pointer.primary_down()) {
            lane.cancel();
        }
    } else if pencil
        && response.clicked_by(egui::PointerButton::Primary)
        && let Some(at) = response.interact_pointer_pos().filter(|at| hit(*at).is_none())
    {
        params["points"] = json!([point_args(point_at(grid, part, plot, at))]);
        changed = true;
    }
    if changed {
        let _ = app.run("midi.cc_edit", params);
    }
}
