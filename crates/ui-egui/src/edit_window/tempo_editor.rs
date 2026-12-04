//! Tempo-ruler editing and its independent BPM viewport.

use super::tempo_draft::Draft;
use super::{
    SoundApp, Tokens, Ui,
    input::snap,
    layout::{sample_at, x_of},
    regular,
};
use crate::localization::text;
use egui::{Align2, Id, Key, Modifiers, Pos2, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use serde_json::json;
use soundcraft_model::{Session, SessionPosition};
use soundcraft_time::{TICKS_PER_QUARTER, TempoEvent, TempoMap, TimeFormat};
use std::collections::BTreeSet;

const MIN_BPM: f64 = 5.0;
const MAX_BPM: f64 = 1000.0;
const MIN_SPAN: f64 = 1.0;
const PAD: f32 = 5.0;

#[derive(Clone, Copy, Debug, serde::Serialize)]
pub struct BpmViewport {
    low: f64,
    high: f64,
}

impl BpmViewport {
    fn fit(map: &TempoMap) -> Self {
        let initial = map.tempos().first().map_or(120.0, |ev| ev.bpm);
        let (low, high) = map.tempos().iter().fold((initial, initial), |(lo, hi), ev| (lo.min(ev.bpm), hi.max(ev.bpm)));
        Self { low: (low - 20.0).max(MIN_BPM), high: (high + 20.0).min(MAX_BPM) }
    }

    fn span(self) -> f64 {
        self.high - self.low
    }

    fn from_span(low: f64, span: f64) -> Self {
        let span = span.clamp(MIN_SPAN, MAX_BPM - MIN_BPM);
        let low = low.clamp(MIN_BPM, MAX_BPM - span);
        Self { low, high: low + span }
    }

    fn zoom(self, factor: f64, anchor: f64) -> Self {
        let span = (self.span() / factor).clamp(MIN_SPAN, MAX_BPM - MIN_BPM);
        let low = self.low + (self.span() - span) * anchor;
        Self::from_span(low, span)
    }

    fn pan(self, fraction: f64) -> Self {
        Self::from_span(self.low + fraction * self.span(), self.span())
    }

    pub(super) fn bpm_at(self, rect: Rect, y: f32) -> f64 {
        self.low + self.fraction_at(rect, y) * self.span()
    }

    fn fraction_at(self, rect: Rect, y: f32) -> f64 {
        f64::from((rect.bottom() - PAD - y) / (rect.height() - 2.0 * PAD))
    }

    pub(super) fn y_of(self, rect: Rect, bpm: f64) -> f32 {
        rect.bottom() - PAD - ((bpm - self.low) / self.span()) as f32 * (rect.height() - 2.0 * PAD)
    }
}

#[derive(Clone, Copy, Debug)]
enum Drag {
    Select { start: Pos2, additive: bool },
    Move { start: Pos2, event: TempoEvent },
    Scale { start: Pos2, bpm: f64, min: f64, max: f64 },
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct Editor {
    pub viewport: Option<BpmViewport>,
    pub selected: BTreeSet<i64>,
    pub interval_ticks: i64,
    #[serde(skip)]
    draft: Draft,
    #[serde(skip)]
    cursor: Option<i64>,
    #[serde(skip)]
    focus: Option<Id>,
    #[serde(skip)]
    paste_at: Option<i64>,
    #[serde(skip)]
    drag: Option<Drag>,
    #[serde(skip)]
    epoch: u64,
}

impl Editor {
    pub(crate) fn focused(&self, ctx: &egui::Context) -> bool {
        self.focus.is_some_and(|id| ctx.memory(|m| m.has_focus(id)))
    }

    pub(crate) fn follow_moved_events(&mut self, result: &serde_json::Value) {
        if let Some(ticks) = result["ticks"].as_array() {
            self.selected = ticks.iter().filter_map(|tick| tick.as_i64()).collect();
            self.cursor = self.selected.first().copied();
        }
    }
}

fn select(editor: &mut Editor, tick: i64, extend: bool) {
    if extend {
        if !editor.selected.remove(&tick) {
            editor.selected.insert(tick);
        }
    } else {
        editor.selected.clear();
        editor.selected.insert(tick);
    }
    editor.cursor = Some(tick);
}

pub(crate) fn nudge(app: &mut SoundApp, direction: i64) {
    let editor = &app.edit_layout.tempo_editor;
    let ticks = &editor.selected;
    if !editor.draft.drawing
        && !editor.draft.pending()
        && !ticks.is_empty()
        && let Ok(result) = app.run("event.tempo_nudge", json!({"ticks": ticks, "direction": direction}))
    {
        app.edit_layout.tempo_editor.follow_moved_events(&result);
    }
}

pub(crate) fn copy(app: &mut SoundApp) {
    let editor = &app.edit_layout.tempo_editor;
    if !editor.draft.drawing && !editor.draft.pending() && !editor.selected.is_empty() {
        let _ = app.run("event.tempo_copy", json!({"ticks": editor.selected}));
    }
}

pub(crate) fn paste(app: &mut SoundApp, at: Option<i64>) {
    let editor = &app.edit_layout.tempo_editor;
    if editor.draft.drawing || editor.draft.pending() || app.engine.clipboard.tempos.is_empty() {
        return;
    }
    let params = at.map_or_else(|| json!({}), |at| json!({"at": at}));
    if let Ok(pasted) = app.run("event.tempo_paste", params) {
        app.edit_layout.tempo_editor.follow_moved_events(&pasted);
    }
}

fn scale(app: &mut SoundApp, factor: f64) {
    let _ = app.run("event.tempo_scale", json!({"ticks": app.edit_layout.tempo_editor.selected, "factor": factor}));
}

fn scale_factor(view: BpmViewport, row: Rect, drag: Drag, point: Pos2) -> Option<f64> {
    let Drag::Scale { start, bpm, min, max } = drag else { return None };
    let delta = view.bpm_at(row, point.y) - view.bpm_at(row, start.y);
    Some(((bpm + delta) / bpm).clamp(MIN_BPM / min, MAX_BPM / max))
}

fn editor_label(ui: &mut Ui, label: Rect, editor: &mut Editor, viewport: BpmViewport, pencil: bool) -> bool {
    let mut apply_draft = false;
    let label = label.shrink2(vec2(3.0, 0.0));
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(label));
    ui.label(text("Tempo Editor"));
    ui.horizontal(|ui| {
        for (glyph, name, next) in [
            ("+", "Zoom BPM In", Some(viewport.zoom(1.5, 0.5))),
            ("−", "Zoom BPM Out", Some(viewport.zoom(1.0 / 1.5, 0.5))),
            ("↑", "Scroll BPM Up", Some(viewport.pan(0.3))),
            ("↓", "Scroll BPM Down", Some(viewport.pan(-0.3))),
            ("Fit", "Fit BPM Range", None),
        ] {
            let response = ui.small_button(text(glyph)).on_hover_text(text(name));
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text(name)));
            if response.clicked() {
                editor.viewport = next;
            }
        }
    });
    if pencil || editor.draft.pending() {
        const INTERVALS: &[(&str, i64)] =
            &[("1/4", TICKS_PER_QUARTER), ("1/8", TICKS_PER_QUARTER / 2), ("1/16", TICKS_PER_QUARTER / 4), ("1/32", TICKS_PER_QUARTER / 8)];
        ui.horizontal(|ui| {
            let interval = INTERVALS.iter().find(|(_, ticks)| *ticks == editor.interval_ticks).map_or("1/8", |(name, _)| *name);
            let menu = ui.menu_button(interval, |ui| {
                for &(name, ticks) in INTERVALS {
                    if ui.selectable_value(&mut editor.interval_ticks, ticks, name).clicked() {
                        ui.close();
                    }
                }
            });
            menu.response
                .accessible_name(crate::localized_format!("{value} tempo point interval", value = interval))
                .on_hover_text(text("Tempo point interval"));
            if editor.draft.pending() {
                apply_draft = ui.small_button(text("Apply")).clicked();
                if ui.small_button(text("Cancel")).clicked() {
                    editor.draft = Draft::default();
                }
            }
        });
    }
    apply_draft
}

fn select_with_keyboard(
    ui: &mut Ui,
    response: &egui::Response,
    editor: &mut Editor,
    evs: &[TempoEvent],
    row: Rect,
    point_of: impl Fn(&TempoEvent) -> Pos2,
) {
    let id = response.id;
    if response.has_focus() {
        crate::framework::host_canvas(ui.ctx(), id, false);
        ui.memory_mut(|memory| memory.set_focus_lock_filter(id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
    }
    if response.has_focus()
        && let Some((dir, extend)) = ui.input_mut(|i| {
            [
                (Key::ArrowLeft, -1, Modifiers::SHIFT),
                (Key::ArrowRight, 1, Modifiers::SHIFT),
                (Key::ArrowLeft, -1, Modifiers::NONE),
                (Key::ArrowRight, 1, Modifiers::NONE),
            ]
            .into_iter()
            .find_map(|(key, dir, modifiers)| i.consume_key(modifiers, key).then_some((dir, modifiers.shift)))
        })
    {
        let events: Vec<_> = evs.iter().filter(|ev| row.x_range().contains(point_of(ev).x)).collect();
        let index = editor.cursor.and_then(|tick| events.iter().position(|ev| ev.tick == tick));
        let next = match (index, dir) {
            (Some(i), -1) => events.get(i.saturating_sub(1)).copied(),
            (Some(i), _) => events.get((i + 1).min(events.len().saturating_sub(1))).copied(),
            (None, -1) => events.last().copied(),
            (None, _) => events.first().copied(),
        };
        if let Some(next) = next {
            select(editor, next.tick, extend);
        }
    }
}

fn curve_input(ui: &Ui, response: &egui::Response, editor: &mut Editor, may_draw: bool, point_at: impl Fn(Pos2) -> TempoEvent) {
    if may_draw
        && response.drag_started_by(egui::PointerButton::Primary)
        && let Some(start) = ui.input(|i| i.pointer.press_origin())
    {
        response.request_focus();
        editor.draft = Draft::default();
        editor.draft.drawing = true;
        editor.draft.push(point_at(start));
    }
    if editor.draft.drawing {
        if let Some(pointer) = response.interact_pointer_pos() {
            ui.input(|i| {
                for event in &i.events {
                    if let egui::Event::PointerMoved(point) = event {
                        editor.draft.push(point_at(*point));
                    }
                }
            });
            editor.draft.push(point_at(pointer));
        }
        if response.drag_stopped_by(egui::PointerButton::Primary) {
            editor.draft.drawing = false;
        } else if !ui.input(|i| i.pointer.primary_down()) {
            editor.draft = Draft::default();
        }
    }
}

struct TempoPaint {
    row: Rect,
    id: egui::Id,
    viewport: BpmViewport,
    factor: f64,
}

fn paint_tempo_events(ui: &Ui, painter: &egui::Painter, s: &Session, editor: &Editor, view: TempoPaint, point_of: impl Fn(&TempoEvent) -> Pos2) {
    let TempoPaint { row, id, viewport, factor } = view;
    let evs = s.tempo.tempos();
    let t = Tokens::current();
    let mut pts = Vec::new();
    for (i, ev) in evs.iter().enumerate() {
        let point = point_of(ev);
        let next = evs.get(i + 1).map_or(row.right(), |next| point_of(next).x);
        if point.x > row.right() || next < row.left() {
            continue;
        }
        let selected = editor.selected.contains(&ev.tick);
        let y = if selected { viewport.y_of(row, ev.bpm * factor) } else { point.y };
        pts.push(pos2(point.x.max(row.left()), y));
        pts.push(pos2(next.min(row.right()), y));
        if row.contains(pos2(point.x, y)) {
            let event_id = id.with(ev.tick);
            ui.ctx().register_accesskit_parent(event_id, id);
            ui.ctx().accesskit_node_builder(event_id, |node| {
                let at = s.tempo.tick_to_samples(ev.tick, s.sample_rate);
                let position = s.format_timeline_position(at, TimeFormat::BarsBeats);
                let bpm = ev.bpm * factor;
                let bounds = Rect::from_center_size(pos2(point.x, y), vec2(8.0, 8.0)).intersect(row);
                node.set_role(egui::Role::ListBoxOption);
                node.set_label(crate::localized_format!("{bpm:.1} BPM at {position}", bpm = bpm, position = position));
                node.set_selected(selected);
                node.set_bounds(egui::accesskit::Rect {
                    x0: bounds.min.x.into(),
                    y0: bounds.min.y.into(),
                    x1: bounds.max.x.into(),
                    y1: bounds.max.y.into(),
                });
            });
            if selected {
                painter.rect_stroke(Rect::from_center_size(pos2(point.x, y), vec2(8.0, 8.0)), 0.0, Stroke::new(2.0, t.accent), StrokeKind::Inside);
            } else {
                painter.circle_filled(point, 3.0, t.text);
            }
        }
    }
    if pts.len() >= 2 {
        painter.add(egui::Shape::line(pts, Stroke::new(1.25, t.text)));
    }
    for (bpm, y) in [(viewport.high, row.top() + 7.0), (viewport.low, row.bottom() - 7.0)] {
        painter.text(pos2(row.left() + 4.0, y), Align2::LEFT_CENTER, format!("{bpm:.1}"), regular(9.0), t.text);
    }
}

fn update_viewport(ui: &Ui, response: &egui::Response, editor: &mut Editor, row: Rect, viewport: &mut BpmViewport) {
    if response.hovered() && editor.drag.is_none() && !editor.draft.drawing {
        let (zoom, scroll, y) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta.y, i.pointer.hover_pos().map(|p| p.y)));
        if zoom != 1.0 && zoom.is_finite() && zoom > 0.0 {
            *viewport = viewport.zoom(f64::from(zoom), y.map_or(0.5, |y| viewport.fraction_at(row, y).clamp(0.0, 1.0)));
            editor.viewport = Some(*viewport);
        } else if scroll != 0.0 && scroll.is_finite() {
            *viewport = viewport.pan(-f64::from(scroll) / 120.0);
            editor.viewport = Some(*viewport);
        }
    }
}

pub(super) fn show(app: &mut SoundApp, ui: &mut Ui, painter: &egui::Painter, s: &Session, tl: Rect, row: Rect, label: Rect) {
    let t = Tokens::current();
    let evs = s.tempo.tempos();
    let editor = &mut app.edit_layout.tempo_editor;
    if editor.epoch != app.doc_epoch {
        *editor = Editor { epoch: app.doc_epoch, ..Editor::default() };
    }
    editor.selected.retain(|tick| evs.binary_search_by_key(tick, |ev| ev.tick).is_ok());
    let mut viewport = editor.viewport.unwrap_or_else(|| BpmViewport::fit(&s.tempo));
    let pencil = s.edit.tool == soundcraft_model::Tool::Pencil;
    if editor.interval_ticks == 0 {
        editor.interval_ticks = TICKS_PER_QUARTER / 2;
    }
    let mut apply_draft = editor_label(ui, label, editor, viewport, pencil);
    viewport = editor.viewport.unwrap_or_else(|| BpmViewport::fit(&s.tempo));

    let id = ui.scope_id().with("tempo_editor");
    let response = ui.interact(row, id, Sense::click_and_drag());
    editor.focus = Some(id);
    update_viewport(ui, &response, editor, row, &mut viewport);
    let point_of = |ev: &TempoEvent| pos2(x_of(s, tl, s.tempo.tick_to_samples(ev.tick, s.sample_rate)), viewport.y_of(row, ev.bpm));
    let hit = |point: Pos2| {
        evs.iter()
            .filter(|ev| point_of(ev).distance_sq(point) <= 64.0)
            .min_by(|a, b| point_of(a).distance_sq(point).total_cmp(&point_of(b).distance_sq(point)))
    };

    select_with_keyboard(ui, &response, editor, evs, row, point_of);

    response.widget_info(|| {
        let name = crate::localized_format!("Tempo Editor, {count} events selected", count = editor.selected.len());
        egui::WidgetInfo::labeled(egui::Role::ListBox, true, name)
    });
    ui.ctx().accesskit_node_builder(id, |node| {
        node.set_multiselectable();
        node.set_description(if pencil {
            text("Drag to draw a tempo curve. Preview it and move its handles before applying.")
        } else {
            text("Drag a point to move it or a selected group to scale it. Left and Right select events. Shift extends the selection. Plus and Minus nudge it. Copy and paste use the edit cursor.")
        });
    });
    let (alt, extend, command) = ui.input(|i| (i.modifiers.alt, i.modifiers.shift, i.modifiers.command));
    let may_draw = pencil && !alt && !editor.draft.pending();
    let point_at = |point: Pos2| TempoEvent {
        tick: s.tempo.samples_to_ticks(sample_at(s, tl, point.x.clamp(row.left(), row.right())).max(0), s.sample_rate),
        bpm: viewport.bpm_at(row, point.y).clamp(MIN_BPM, MAX_BPM),
    };
    curve_input(ui, &response, editor, may_draw, point_at);
    let editing_curve = editor.draft.drawing || editor.draft.pending();

    if !pencil
        && !editing_curve
        && response.drag_started_by(egui::PointerButton::Primary)
        && let Some(start) = ui.input(|i| i.pointer.press_origin())
    {
        response.request_focus();
        editor.drag = if let Some(ev) = hit(start) {
            if !command && editor.selected.len() > 1 && editor.selected.contains(&ev.tick) {
                let (min, max) = evs
                    .iter()
                    .filter(|event| editor.selected.contains(&event.tick))
                    .fold((MAX_BPM, MIN_BPM), |(min, max), event| (min.min(event.bpm), max.max(event.bpm)));
                Some(Drag::Scale { start, bpm: ev.bpm, min, max })
            } else {
                select(editor, ev.tick, false);
                Some(Drag::Move { start, event: *ev })
            }
        } else {
            Some(Drag::Select { start, additive: extend })
        };
    }
    let pointer = response.interact_pointer_pos();
    let factor = editor.drag.zip(pointer).and_then(|(drag, point)| scale_factor(viewport, row, drag, point)).unwrap_or(1.0);
    let moved = match (editor.drag, pointer) {
        (Some(Drag::Move { start, event }), Some(point)) => {
            let delta = point - start;
            let x = (point_of(&event).x + delta.x).clamp(row.left(), row.right());
            let bpm = if delta.y.abs() < 0.5 {
                event.bpm
            } else {
                let bpm = viewport.bpm_at(row, point_of(&event).y + delta.y).clamp(MIN_BPM, MAX_BPM);
                (bpm * 10.0).round() / 10.0
            };
            let tick = if event.tick == 0 || delta.x.abs() < 0.5 {
                event.tick
            } else {
                let at = snap(s, sample_at(s, tl, x).max(0));
                s.tempo.samples_to_ticks(at, s.sample_rate)
            };
            Some((event, TempoEvent { tick, bpm }))
        }
        _ => None,
    };

    painter.rect_filled(row, 0.0, t.panel_bg);
    if response.has_focus() {
        painter.rect_stroke(row.shrink(1.0), 0.0, Stroke::new(1.0, t.accent), StrokeKind::Inside);
    }
    paint_tempo_events(ui, painter, s, editor, TempoPaint { row, id, viewport, factor }, point_of);
    if let Some(Drag::Select { start, .. }) = editor.drag
        && let Some(point) = pointer
    {
        painter.rect_stroke(Rect::from_two_pos(start, point).intersect(row), 0.0, Stroke::new(1.0, t.accent), StrokeKind::Inside);
    }

    if let Some((event, destination)) = moved {
        let from = point_of(&event);
        let to = point_of(&destination);
        let collision = event.tick != destination.tick && evs.binary_search_by_key(&destination.tick, |e| e.tick).is_ok();
        let colour = if collision { t.rec } else { t.accent };
        painter.line_segment([from, to], Stroke::new(1.0, colour));
        painter.circle_stroke(to, 5.0, Stroke::new(2.0, colour));
    }

    if editing_curve {
        let x_at = |tick| x_of(s, tl, s.tempo.tick_to_samples(tick, s.sample_rate));
        apply_draft |= editor.draft.show(ui, painter, row, viewport, x_at, editor.interval_ticks);
    }
    let apply_curve = apply_draft.then(|| (editor.draft.points(), editor.interval_ticks));

    let mut drag_scale = None;
    let mut drag_move = None;
    if response.drag_stopped_by(egui::PointerButton::Primary)
        && let Some(drag) = editor.drag.take()
        && let Some(point) = pointer
    {
        match drag {
            Drag::Scale { .. } if factor != 1.0 => drag_scale = Some(factor),
            Drag::Move { .. } => drag_move = moved.filter(|(from, to)| from != to),
            Drag::Select { start, additive } => {
                if !additive {
                    editor.selected.clear();
                }
                let selection = Rect::from_two_pos(start, point).intersect(row);
                editor.selected.extend(evs.iter().filter(|ev| selection.contains(point_of(ev))).map(|ev| ev.tick));
                editor.cursor = editor.selected.first().copied();
            }
            _ => {}
        }
    }
    if !ui.input(|i| i.pointer.primary_down()) {
        editor.drag = None;
    }
    let mut point_command = None;
    if !editing_curve
        && response.clicked()
        && let Some(point) = pointer
    {
        response.request_focus();
        if alt {
            // Keep Alt-click's removal of the nearest non-initial tempo.
            let near = evs.iter().filter(|ev| ev.tick > 0).min_by(|a, b| (point_of(a).x - point.x).abs().total_cmp(&(point_of(b).x - point.x).abs()));
            if let Some(ev) = near {
                point_command = Some(("event.tempo_remove", json!({"at": s.tempo.tick_to_samples(ev.tick, s.sample_rate)})));
            }
        } else if let Some(ev) = hit(point) {
            select(editor, ev.tick, extend);
        } else if !extend {
            editor.selected.clear();
            editor.cursor = None;
            let at = snap(s, sample_at(s, tl, point.x).max(0));
            let bpm = (viewport.bpm_at(row, point.y).clamp(MIN_BPM, MAX_BPM) * 10.0).round() / 10.0;
            point_command = Some(("event.tempo", json!({"at": at, "bpm": bpm})));
        }
    }
    if response.secondary_clicked()
        && let Some(pointer) = response.interact_pointer_pos()
    {
        editor.paste_at = Some(snap(s, sample_at(s, tl, pointer.x).max(0)));
    }
    let paste_at = editor.paste_at;
    let can_paste = !editing_curve && !app.engine.clipboard.tempos.is_empty();
    let has_selection = !editing_curve && !editor.selected.is_empty();
    let can_stretch = !editing_curve && editor.selected.len() >= 2;
    response.context_menu(|ui| {
        if ui.add_enabled(has_selection, egui::Button::new(text("Copy Selected Tempos"))).clicked() {
            copy(app);
            ui.close();
        }
        if ui.add_enabled(can_paste, egui::Button::new(text("Paste Tempos Here"))).clicked() {
            paste(app, paste_at);
            ui.close();
        }
        ui.separator();
        for (label, factor) in [("Increase Selected Tempos", 1.05), ("Decrease Selected Tempos", 1.0 / 1.05)] {
            if ui.add_enabled(has_selection, egui::Button::new(text(label))).clicked() {
                scale(app, factor);
                ui.close();
            }
        }
        if ui.add_enabled(can_stretch, egui::Button::new(text("Stretch Selected Tempos…"))).clicked() {
            let ticks: Vec<_> = app.edit_layout.tempo_editor.selected.iter().copied().collect();
            if let (Some(first), Some(last)) = (ticks.first(), ticks.last()) {
                let span = s.tempo.tick_to_samples(*last, s.sample_rate) - s.tempo.tick_to_samples(*first, s.sample_rate);
                app.dialogs.set(crate::dialogs::Dialog::TempoStretch { ticks, seconds: s.sample_rate.seconds(span) });
            }
            ui.close();
        }
        for (label, dir) in [("Nudge Tempos Earlier", -1), ("Nudge Tempos Later", 1)] {
            if ui.add_enabled(has_selection, egui::Button::new(text(label))).clicked() {
                nudge(app, dir);
                ui.close();
            }
        }
    });
    if let Some((points, interval)) = apply_curve
        && app.run("event.tempo_draw", json!({"points": points, "interval_ticks": interval})).is_ok()
    {
        app.edit_layout.tempo_editor.draft = Draft::default();
    }
    if let Some(factor) = drag_scale {
        scale(app, factor);
    }
    if let Some((from, to)) = drag_move
        && let Ok(result) = app.run("event.tempo_move", json!({"tick": from.tick, "to_tick": to.tick, "bpm": to.bpm}))
    {
        app.edit_layout.tempo_editor.follow_moved_events(&result);
    }
    if let Some((id, params)) = point_command {
        let _ = app.run(id, params);
    }
}
