//! Piano-roll envelope for one clip, MIDI channel and control-change number.

use super::{Part, Roll, SoundApp};
use crate::localization::text;
use crate::theme::Tokens;
use egui::{Pos2, Rect, Sense, Stroke, Ui, pos2};
use serde_json::json;
use soundcraft_engine::cmd::MidiTabLane;
use soundcraft_midi::CtrlEvent;
use soundcraft_model::{ClipId, Session};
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
    Draw(CcStroke),
    Move { index: usize, original: CtrlEvent },
}

fn to_pos(grid: &Roll<'_>, part: &Part<'_>, plot: Rect, tick: i64, value: u8) -> Pos2 {
    pos2(grid.part_x(part, tick), plot.bottom() - plot.height() * f32::from(value) / 127.0)
}

fn point_at(grid: &Roll<'_>, part: &Part<'_>, plot: Rect, pos: Pos2, snap: bool) -> (i64, u8) {
    let tick = (pos.x - grid.part_x(part, 0)) / grid.px_per_tick;
    let tick = if snap { grid.snap(tick) } else { tick.round() as i64 }.clamp(0, part.length - 1);
    let value = ((plot.bottom() - pos.y) / plot.height() * 127.0).round().clamp(0.0, 127.0) as u8;
    (tick, value)
}

#[derive(Clone, Debug)]
struct CcStroke {
    points: BTreeMap<i64, u8>,
    last: (i64, u8),
    origin_sample: i64,
    interval: i64,
}

impl CcStroke {
    fn new(first: (i64, u8), session: &Session, part: &Part<'_>, resolution_ms: u16) -> Self {
        Self {
            points: BTreeMap::from([first]),
            last: first,
            origin_sample: local_tick_to_sample(session, part, first.0),
            interval: session.sample_rate.samples(f64::from(resolution_ms) / 1000.0).max(1),
        }
    }

    /// Use one sample-time lattice per gesture so pointer event frequency does not set controller density.
    fn advance(&mut self, session: &Session, part: &Part<'_>, to: (i64, u8), finished: bool) -> bool {
        let start = local_tick_to_sample(session, part, self.last.0);
        let end = local_tick_to_sample(session, part, to.0);
        let lo = start.min(end).saturating_sub(self.origin_sample).div_euclid(self.interval);
        let hi = start.max(end).saturating_sub(self.origin_sample).div_euclid(self.interval);
        if hi.abs_diff(lo) >= MAX_POINTS as u64 {
            return false;
        }
        if start != end {
            for index in lo..=hi {
                let sample = self.origin_sample.saturating_add(index.saturating_mul(self.interval));
                if (start.min(end)..=start.max(end)).contains(&sample) {
                    let fraction = (sample - start) as f64 / (end - start) as f64;
                    let value = (f64::from(self.last.1) + f64::from(i16::from(to.1) - i16::from(self.last.1)) * fraction).round() as u8;
                    let tick = session.tempo.samples_to_ticks(sample, session.sample_rate).saturating_sub(part.start);
                    self.points.insert(tick.clamp(0, part.length - 1), value);
                }
            }
        }
        self.last = to;
        if finished {
            self.points.insert(to.0, to.1);
        }
        self.points.len() <= MAX_POINTS
    }
}

fn local_tick_to_sample(session: &Session, part: &Part<'_>, tick: i64) -> i64 {
    session.tempo.tick_to_samples(part.start.saturating_add(tick), session.sample_rate)
}

pub(super) fn show(app: &mut SoundApp, ui: &mut Ui, grid: &Roll<'_>, part: &Part<'_>, session: &Session, pencil: bool) {
    let resolution_ms = app.ui.midi_controller_pencil_ms.clamp(1, crate::preferences::MAX_CONTROLLER_PENCIL_MS);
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
    let shown = MidiTabLane { clip: part.clip.id, controller, channel };
    ui.ctx().data_mut(|data| data.insert_temp(super::controller_tab_lane_id(), shown));
    let events = || part.sequence.ctrls.iter().enumerate().filter(|(_, cc)| shown.displays(cc, part.length));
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
        let first = point_at(grid, part, plot, at, false);
        let edit = if let Some((index, event)) = hit(at) {
            Some(CcEdit::Move { index, original: *event })
        } else if pencil {
            Some(CcEdit::Draw(CcStroke::new(first, session, part, resolution_ms)))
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
            match &mut gesture.edit {
                CcEdit::Draw(stroke) => {
                    let next = point_at(grid, part, plot, pointer, false);
                    if !stroke.advance(session, part, next, released) {
                        lane.cancel();
                        app.ui.status = text("Use a shorter controller gesture.").to_owned();
                        return;
                    }
                    if released {
                        params["points"] = json!(stroke.points.iter().map(|(&tick, &value)| point_args((tick, value))).collect::<Vec<_>>());
                        changed = true;
                    } else {
                        for (&tick, &value) in &stroke.points {
                            painter.circle_filled(to_pos(grid, part, plot, tick, value), 3.0, theme.accent);
                        }
                        painter.circle_filled(to_pos(grid, part, plot, next.0, next.1), 3.0, theme.accent);
                    }
                }
                CcEdit::Move { index, original } => {
                    let next = point_at(grid, part, plot, pointer, true);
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
        params["points"] = json!([point_args(point_at(grid, part, plot, at, true))]);
        changed = true;
    }
    if changed {
        let _ = app.run("midi.cc_edit", params);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use soundcraft_model::{ChannelFormat, Clip, TrackKind};

    #[test]
    fn pencil_intervals_stay_fixed_in_time_across_a_tempo_change() {
        let mut session = Session::default();
        session.tempo.set_tempo(960, 60.0).unwrap();
        let track = session.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Controller source"));
        let id = session.new_clip_id();
        let start = session.tempo.tick_to_samples(720, session.sample_rate);
        session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::midi(id, "Tempo change", start, 96_000, Default::default()));
        let part = Part::of(&session, id).unwrap();

        let mut stroke = CcStroke::new((0, 20), &session, &part, 50);
        assert!(stroke.advance(&session, &part, (360, 65), false));
        assert!(stroke.advance(&session, &part, (600, 110), true));
        let offsets = stroke.points.keys().map(|&tick| local_tick_to_sample(&session, &part, tick) - start).collect::<Vec<_>>();
        assert_eq!(offsets, (0..=10).map(|index| index * 2400).collect::<Vec<_>>());
        assert_eq!(stroke.points.first_key_value(), Some((&0, &20)));
        assert_eq!(stroke.points.last_key_value(), Some((&600, &110)));
    }
}
