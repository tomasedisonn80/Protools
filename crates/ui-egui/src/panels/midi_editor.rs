//! The MIDI Editor: a piano roll with a velocity lane, docked under the Edit window.

use crate::SoundApp;
use crate::theme::{Tokens, bold, regular};
use egui::{Align2, Color32, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use serde_json::json;
use soundcraft_model::{ClipContent, ClipId, MidiInput, Tool, TrackId};
use soundcraft_time::{GridValue, NoteValue, TICKS_PER_QUARTER};
use std::collections::HashMap;

const KEY_W: f32 = 48.0;
const DEFAULT_ROW_H: f32 = 9.0;
const MAX_ROW_H: f32 = 36.0;
const MIN_MANUAL_ROW_H: f32 = 3.0;
const VEL_H: f32 = 64.0;

#[derive(Debug, Clone)]
pub struct MidiEditorState {
    pub selected: Vec<usize>,
    pub drag: Option<NoteDrag>,
    pub scroll: f32,
    pub clip: Option<ClipId>,
    /// Rubber-band selection start (screen position).
    pub band: Option<egui::Pos2>,
    row_height: f32,
    fit_pitches: bool,
    flats: bool,
    used_pitches_only: bool,
    velocity_colors: bool,
    quantize_strength: u8,
    insertion_velocity: u8,
    grid: Option<GridValue>,
    pub(crate) recorded_pitches: HashMap<TrackId, [bool; 128]>,
}

impl Default for MidiEditorState {
    fn default() -> Self {
        Self {
            selected: Vec::new(),
            drag: None,
            scroll: 0.0,
            clip: None,
            band: None,
            row_height: DEFAULT_ROW_H,
            fit_pitches: false,
            flats: false,
            used_pitches_only: false,
            velocity_colors: false,
            quantize_strength: 100,
            insertion_velocity: 100,
            grid: None,
            recorded_pitches: HashMap::new(),
        }
    }
}

impl MidiEditorState {
    /// Fit the displayed MIDI pitches on the next draw.
    pub fn fit_pitches(&mut self) {
        self.fit_pitches = true;
    }

    /// Start editing `id`. Note indices only mean something inside one clip, so the selection and
    /// any gesture in progress are dropped when the clip changes.
    fn switch_clip(&mut self, id: ClipId) {
        if self.clip != Some(id) {
            self.selected.clear();
            self.drag = None;
            self.band = None;
        }
        self.clip = Some(id);
    }
}

#[derive(Debug, Clone)]
pub struct NoteDrag {
    pub index: usize,
    pub resize: bool,
    pub start: egui::Pos2,
    pub dx_ticks: i64,
    pub dy_semi: i64,
}

/// The MIDI clip being edited: the first selected MIDI clip, else a MIDI clip under the insertion
/// point on a selected track.
pub fn target_clip(app: &SoundApp) -> Option<ClipId> {
    let s = app.engine.session();
    for id in &s.edit.selected_clips {
        if let Some((_, c)) = s.find_clip(*id)
            && matches!(c.content, ClipContent::Midi { .. })
        {
            return Some(*id);
        }
    }
    let at = s.edit.selection.start;
    s.tracks
        .iter()
        .filter(|t| s.edit.selected_tracks.contains(&t.id) && t.kind.is_midi())
        .flat_map(|t| t.clips().iter())
        .find(|c| c.range().contains(at) || c.range().overlaps(&s.edit.selection))
        .or_else(|| s.tracks.iter().filter(|t| s.edit.selected_tracks.contains(&t.id) && t.kind.is_midi()).flat_map(|t| t.clips().iter()).next())
        .map(|c| c.id)
}

fn is_black(p: u8) -> bool {
    matches!(p % 12, 1 | 3 | 6 | 8 | 10)
}

/// The piano roll's geometry: where it is drawn and how ticks and pitches map onto it.
#[derive(Clone, Copy)]
struct Roll<'a> {
    sequence: &'a soundcraft_midi::Sequence,
    roll: Rect,
    keys: Rect,
    vel: Rect,
    px_per_tick: f32,
    len_ticks: i64,
    scroll: f32,
    grid_ticks: i64,
    pitches: &'a [u8],
    row_height: f32,
}

impl Roll<'_> {
    fn x_of(&self, tick: i64) -> f32 {
        self.roll.min.x + tick as f32 * self.px_per_tick
    }

    fn y_of_row(&self, row: usize) -> f32 {
        self.roll.min.y + row as f32 * self.row_height - self.scroll
    }

    fn row_at(&self, y: f32) -> usize {
        ((y - self.roll.min.y + self.scroll) / self.row_height).floor() as usize
    }

    fn pitch_at(&self, y: f32) -> Option<u8> {
        self.pitches.get(self.row_at(y)).copied()
    }

    fn note_rect(&self, start: i64, length: i64, pitch: u8) -> Option<Rect> {
        let row = pitch_row(self.pitches, pitch)?;
        let x = self.x_of(start);
        let y = self.y_of_row(row);
        Some(Rect::from_min_max(pos2(x, y), pos2(self.x_of(start.saturating_add(length)).max(x + 3.0), y + self.row_height)))
    }

    /// The note under `pos` and whether `pos` is on its resize edge.
    fn hit(&self, pos: egui::Pos2) -> Option<(usize, bool)> {
        self.sequence.notes.iter().enumerate().rev().find_map(|(i, n)| {
            let r = self.note_rect(n.start, n.length, n.pitch)?;
            r.contains(pos).then_some((i, pos.x > r.max.x - 5.0))
        })
    }

    /// `tk` ticks, rounded to the grid.
    fn snap(&self, tk: f32) -> i64 {
        ((tk / self.grid_ticks as f32).round() as i64) * self.grid_ticks
    }
}

fn pitch_row(pitches: &[u8], pitch: u8) -> Option<usize> {
    pitches.binary_search_by(|probe| pitch.cmp(probe)).ok()
}

fn used_pitches(sequence: &soundcraft_midi::Sequence, recorded: Option<&[bool; 128]>) -> Vec<u8> {
    let mut used = recorded.copied().unwrap_or([false; 128]);
    for note in &sequence.notes {
        if let Some(present) = used.get_mut(usize::from(note.pitch)) {
            *present = true;
        }
    }
    (0..=127u8).rev().filter(|pitch| used[usize::from(*pitch)]).collect()
}

pub fn show(app: &mut SoundApp, ui: &mut Ui) {
    // Painter-only contents do not advance the layout. Claim the resized space.
    ui.take_available_space();
    let t = Tokens::current();
    let full = ui.max_rect();
    ui.painter().rect_filled(full, 0.0, t.panel_bg);
    let header = Rect::from_min_size(full.min, vec2(full.width(), 22.0));
    ui.painter().rect_filled(header, 0.0, t.panel_bg2);
    ui.painter().text(
        pos2(header.min.x + 8.0, header.center().y),
        Align2::LEFT_CENTER,
        crate::localization::text("MIDI EDITOR"),
        bold(11.5),
        t.header_text,
    );
    let Some(cid) = target_clip(app) else {
        empty_state(app, ui, full, header);
        return;
    };
    let Some((track, clip)) = app.engine.session().find_clip(cid).map(|(t, c)| (t, c.clone())) else { return };
    let ClipContent::Midi { sequence } = &clip.content else { return };
    let track_color = app.engine.session().track(track).map_or([120, 120, 200], |t| t.color);
    let clip_changed = app.midi.clip != Some(cid);
    app.midi.switch_clip(cid);
    let title = crate::localized_format!(
        "{clip} · {count} notes · {selected} selected",
        clip = clip.name,
        count = sequence.notes.len(),
        selected = app.midi.selected.len()
    );
    let live = live_note_readout(app, ui, track);
    header_detail(ui, header, Some(title), live);
    let old_height = app.midi.row_height;
    let old_focus = app.midi.used_pitches_only;
    let toolbar_bottom = midi_toolbar(app, ui, header, cid);
    let grid_ticks = grid_ticks_of(app);
    let s = app.engine.session_arc();
    let sr = s.sample_rate;
    let base_tick = s.tempo.samples_to_ticks(clip.start, sr);
    let len_ticks = (s.tempo.samples_to_ticks(clip.end(), sr) - base_tick).max(1);
    let roll = Rect::from_min_max(pos2(full.min.x + KEY_W, toolbar_bottom), pos2(full.max.x - 4.0, full.max.y - VEL_H - 4.0));
    if roll.width() <= 0.0 || roll.height() <= 0.0 {
        return;
    }
    let keys = Rect::from_min_max(pos2(full.min.x, roll.min.y), pos2(roll.min.x, roll.max.y));
    let vel = Rect::from_min_max(pos2(roll.min.x, roll.max.y + 4.0), pos2(roll.max.x, full.max.y - 2.0));
    let used = used_pitches(sequence, app.midi.recorded_pitches.get(&track));
    let pitches: Vec<u8> = if app.midi.used_pitches_only && !used.is_empty() { used.clone() } else { (0..=127).rev().collect() };
    let first = used.first().and_then(|pitch| pitch_row(&pitches, *pitch)).unwrap_or(55);
    let last = used.last().and_then(|pitch| pitch_row(&pitches, *pitch)).unwrap_or(79);
    let height = roll.height();
    let fit = std::mem::take(&mut app.midi.fit_pitches);
    if fit {
        app.midi.row_height = (height / (last - first + 1) as f32).min(MAX_ROW_H);
    }
    let row_height = app.midi.row_height;
    if fit || clip_changed || old_focus != app.midi.used_pitches_only {
        app.midi.scroll = (first + last + 1) as f32 * row_height / 2.0 - height / 2.0;
    } else if row_height != old_height {
        // Keep the same pitch at the centre as the row height changes.
        app.midi.scroll = (app.midi.scroll + height / 2.0) * row_height / old_height - height / 2.0;
    }
    if ui.rect_contains_pointer(roll.union(keys)) {
        app.midi.scroll -= ui.input(|i| i.smooth_scroll_delta.y);
    }
    app.midi.scroll = app.midi.scroll.clamp(0.0, (pitches.len() as f32 * row_height - height).max(0.0));
    let px_per_tick = roll.width() / len_ticks as f32;
    let g = Roll { sequence, roll, keys, vel, px_per_tick, len_ticks, scroll: app.midi.scroll, grid_ticks, pitches: &pitches, row_height };
    let painter = ui.painter().with_clip_rect(roll.union(keys));
    draw_roll_background(ui, &painter, &g, app.midi.flats);
    let base = egui::Color32::from_rgb(track_color[0], track_color[1], track_color[2]);
    draw_notes(app, &painter, &g, base);
    note_pointer(app, ui, &g, cid, s.edit.tool == Tool::Pencil);
    note_keys(app, ui, &g, cid);
    velocity_lane(app, ui, &g, cid, base, full.min.x + 6.0);
}

fn header_detail(ui: &mut Ui, header: Rect, title: Option<String>, live: Option<String>) {
    let mut rect = Rect::from_min_max(pos2(header.min.x + 110.0, header.min.y), pos2(header.max.x - 8.0, header.max.y));
    let label = |text, color| egui::Label::new(egui::RichText::new(text).font(regular(11.0)).color(color)).truncate();
    let theme = Tokens::current();
    if let Some(live) = live {
        let mut status = rect;
        if title.is_some() {
            status.min.x = rect.center().x + 4.0;
            rect.max.x = status.min.x - 8.0;
        }
        let response = ui.place(status, label(live.clone(), theme.header_text));
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, &live));
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
    }
    if let Some(title) = title {
        ui.place(rect, label(title, theme.text_dim));
    }
}

fn live_note_readout(app: &SoundApp, ui: &Ui, track: TrackId) -> Option<String> {
    let feed = app.midi_inputs.as_ref()?.feed();
    let track = app.engine.session().track(track).filter(|track| !track.inactive)?;
    if feed.connected() > 0 {
        ui.ctx().request_repaint_after_secs(0.05);
    }
    let held = feed.held_pitches(MidiInput::of(&track.mixer.input));
    if held == 0 {
        return None;
    }
    let flats = app.midi.flats;
    if let Some(chord) = soundcraft_engine::cmd::held_chord_name(held, flats) {
        return Some(crate::localized_format!("Chord · {chord}", chord = chord));
    }
    let notes = (0..128u8)
        .filter(|pitch| held & (1u128 << pitch) != 0)
        .map(|pitch| soundcraft_midi::spelled_note_name(pitch, flats))
        .collect::<Vec<_>>()
        .join(" ");
    Some(crate::localized_format!("Held notes · {notes}", notes = notes))
}

/// The empty state: a prompt that adds a clip on the selected MIDI track when clicked.
fn empty_state(app: &mut SoundApp, ui: &mut Ui, full: Rect, header: Rect) {
    let t = Tokens::current();
    let track = {
        let s = app.engine.session();
        s.tracks.iter().find(|t| t.kind.is_midi() && s.edit.selected_tracks.contains(&t.id)).map(|t| (t.id, t.name.clone()))
    };
    if let Some((id, _)) = &track {
        let live = live_note_readout(app, ui, *id);
        header_detail(ui, header, None, live);
    }
    let msg = match &track {
        Some((_, name)) => crate::localized_format!("Click to add a MIDI clip to {name} at the insertion point.", name = name),
        None => crate::localization::text("Select a MIDI clip (or a MIDI track) to edit its notes.").into(),
    };
    ui.painter().text(full.center(), Align2::CENTER_CENTER, msg, regular(13.0), t.text_dim);
    let body = Rect::from_min_max(pos2(full.min.x, header.max.y), full.max);
    if let Some((id, _)) = track
        && ui.interact(body, ui.scope_id().with("new_clip"), Sense::click()).clicked()
    {
        let sel = app.engine.session().edit.selection;
        if let Ok(v) = app.run("midi.new_clip", json!({"track": id.0, "start": sel.start, "end": sel.end})) {
            let _ = app.run("edit.select", json!({"clips": [v["clip"]]}));
        }
    }
}

/// The editor keeps following the timeline until a local grid is chosen.
fn grid_ticks_of(app: &SoundApp) -> i64 {
    match app.midi.grid.unwrap_or(app.engine.session().edit.grid) {
        GridValue::Note { value, dotted, triplet } => {
            let mut g = value.ticks();
            if dotted {
                g = g * 3 / 2;
            }
            if triplet {
                g = g * 2 / 3;
            }
            g.max(1)
        }
        _ => TICKS_PER_QUARTER / 4,
    }
}

fn grid_selector(ui: &mut Ui, grid: &mut Option<GridValue>) {
    let follow = crate::localization::text("Follow timeline grid");
    let (mut value, mut rhythm) = match *grid {
        Some(GridValue::Note { value, dotted, triplet }) => (value, (dotted, triplet)),
        _ => (NoteValue::Sixteenth, (false, false)),
    };
    let selected = grid.map_or_else(|| follow.to_owned(), |g| g.label());
    let label = ui.label(crate::localization::text("Piano roll grid"));
    egui::ComboBox::from_id_salt("piano_roll_grid")
        .selected_text(crate::localization::text(&selected))
        .show_ui(ui, |ui| {
            if ui.selectable_label(grid.is_none(), follow).clicked() {
                *grid = None;
            }
            ui.separator();
            let mut changed = false;
            // The local grid uses constant tick intervals, so offer note durations.
            for note_value in NoteValue::ALL.into_iter().filter(|value| *value != NoteValue::Bar) {
                let current = grid.is_some() && note_value == value;
                if ui.selectable_label(current, crate::localization::text(note_value.label())).clicked() {
                    value = note_value;
                    changed = true;
                }
            }
            ui.separator();
            for (setting, name) in [((false, false), "Straight"), ((true, false), "Dotted"), ((false, true), "Triplet")] {
                if ui.selectable_label(grid.is_some() && rhythm == setting, crate::localization::text(name)).clicked() {
                    rhythm = setting;
                    changed = true;
                }
            }
            if changed {
                *grid = Some(GridValue::Note { value, dotted: rhythm.0, triplet: rhythm.1 });
            }
        })
        .response
        .labelled_by(label.id);
}

/// Whole-clip operations and piano-roll display controls.
fn midi_toolbar(app: &mut SoundApp, ui: &mut Ui, header: Rect, cid: ClipId) -> f32 {
    let bar = Rect::from_min_max(pos2(header.min.x + 6.0, header.max.y), pos2(header.max.x - 6.0, ui.max_rect().max.y));
    let mut tb = ui.new_child(egui::UiBuilder::new().id_salt("midi_toolbar").max_rect(bar).layout(egui::Layout::top_down(egui::Align::Min)));
    let mut op = None;
    tb.horizontal_wrapped(|ui| {
        grid_selector(ui, &mut app.midi.grid);
        if ui.small_button(crate::localization::text("Quantize")).on_hover_text(crate::localization::text("Quantize to the grid")).clicked() {
            op = Some(("event.quantize", json!({"grid": grid_ticks_of(app), "strength": app.midi.quantize_strength})));
        }
        let strength = ui.label(crate::localization::text("Quantize strength"));
        ui.add(egui::DragValue::new(&mut app.midi.quantize_strength).range(0..=100).suffix("%")).labelled_by(strength.id);
        ui.separator();
        if ui.small_button(crate::localization::text("Vel −10")).clicked() {
            op = Some(("event.change_velocity", json!({"add": -10})));
        }
        if ui.small_button(crate::localization::text("Vel +10")).clicked() {
            op = Some(("event.change_velocity", json!({"add": 10})));
        }
        if ui.small_button(crate::localization::text("Legato")).clicked() {
            op = Some(("event.change_duration", json!({"legato": 0})));
        }
        ui.separator();
        let velocity = ui.label(crate::localization::text("New note velocity"));
        ui.add(egui::DragValue::new(&mut app.midi.insertion_velocity).range(1..=127)).labelled_by(velocity.id);
        ui.menu_button(crate::localization::text("Piano roll view"), |ui| {
            let zoom = ui.label(crate::localization::text("Pitch row height"));
            let min_height = app.midi.row_height.min(MIN_MANUAL_ROW_H);
            ui.add(egui::Slider::new(&mut app.midi.row_height, min_height..=MAX_ROW_H).max_decimals(1)).labelled_by(zoom.id);
            if ui.button(crate::localization::text("Fit pitches")).clicked() {
                app.midi.fit_pitches();
                ui.close();
            }
            ui.separator();
            ui.checkbox(&mut app.midi.flats, crate::localization::text("Spell notes with flats"));
            ui.checkbox(&mut app.midi.used_pitches_only, crate::localization::text("Show used pitches only"));
            ui.checkbox(&mut app.midi.velocity_colors, crate::localization::text("Color notes by velocity"));
        });
    });
    if let Some((id, mut params)) = op {
        params["clips"] = json!([cid.0]);
        let _ = app.run(id, params);
    }
    tb.min_rect().bottom() + 3.0
}

/// Background rows, piano keys and the grid.
fn draw_roll_background(ui: &Ui, painter: &egui::Painter, g: &Roll<'_>, flats: bool) {
    let Roll { roll, keys, px_per_tick, len_ticks, grid_ticks, row_height, pitches, .. } = *g;
    let top = g.row_at(roll.min.y);
    let bottom = (((roll.max.y - roll.min.y + g.scroll) / row_height).ceil() as usize).min(pitches.len());
    for (r, &pitch) in pitches.iter().enumerate().take(bottom).skip(top) {
        let y = g.y_of_row(r);
        let black = is_black(pitch);
        let row = Rect::from_min_size(pos2(roll.min.x, y), vec2(roll.width(), row_height));
        painter.rect_filled(row, 0.0, if black { Color32::from_rgb(30, 30, 32) } else { Color32::from_rgb(40, 40, 42) });
        let key = Rect::from_min_size(pos2(keys.min.x, y), vec2(KEY_W - 2.0, row_height));
        painter.rect_filled(
            key.shrink2(vec2(0.0, (row_height / 4.0).min(0.5))),
            1.0,
            if black { Color32::from_rgb(20, 20, 20) } else { Color32::from_rgb(225, 225, 225) },
        );
        let name = soundcraft_midi::spelled_note_name(pitch, flats);
        let key_response = ui.interact(key.intersect(keys), ui.scope_id().with(("pitch", pitch)), Sense::hover());
        key_response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &name));
        if row_height >= 8.0 {
            painter.text(
                pos2(key.max.x - 3.0, key.center().y),
                Align2::RIGHT_CENTER,
                name,
                regular(row_height.mul_add(0.5, 3.5).min(12.0)),
                if black { Color32::from_gray(220) } else { Color32::from_gray(40) },
            );
        } else {
            key_response.on_hover_text_at_pointer(name);
        }
        if pitch % 12 == 0 {
            painter
                .line_segment([pos2(roll.min.x, y + row_height), pos2(roll.max.x, y + row_height)], Stroke::new(1.0, Color32::from_rgb(64, 64, 68)));
        }
    }
    // Grid.
    let step = grid_stride(grid_ticks, px_per_tick);
    let mut tick = 0;
    while tick <= len_ticks {
        let bar = tick % (TICKS_PER_QUARTER * 4) == 0;
        let x = g.x_of(tick);
        painter.line_segment(
            [pos2(x, roll.min.y), pos2(x, roll.max.y)],
            Stroke::new(1.0, if bar { Color32::from_rgb(80, 80, 86) } else { Color32::from_rgb(50, 50, 54) }),
        );
        tick = tick.saturating_add(step);
    }
}

/// Closest lines the grid draws, in points.
const MIN_GRID_PX: f32 = 4.0;

/// Ticks between grid lines: the grid when its lines are more than [`MIN_GRID_PX`] apart, else
/// as few common multiples of the grid and a bar as keep that spacing (so every line is a snap
/// position and falls on a bar). The lines drawn are then bounded by the roll's width, however long
/// the clip, instead of by its length.
fn grid_stride(grid_ticks: i64, px_per_tick: f32) -> i64 {
    let bar_ticks = TICKS_PER_QUARTER * 4;
    if grid_ticks as f32 * px_per_tick > MIN_GRID_PX {
        return grid_ticks.max(1);
    }
    let grid = grid_ticks.max(1);
    let (mut a, mut b) = (grid, bar_ticks);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    let common = (grid / a).saturating_mul(bar_ticks);
    // `as` saturates a huge or NaN quotient; a zero `px_per_tick` gives one common multiple.
    let n = (MIN_GRID_PX / (common as f32 * px_per_tick)).ceil().max(1.0) as i64;
    common.saturating_mul(n)
}

/// The notes, with a drag in progress applied.
fn draw_notes(app: &SoundApp, painter: &egui::Painter, g: &Roll<'_>, base: Color32) {
    let Roll { sequence, grid_ticks, row_height, .. } = *g;
    let drag = &app.midi.drag;
    let theme = Tokens::current();
    for (i, n) in sequence.notes.iter().enumerate() {
        let (mut st, mut ln, mut p) = (n.start, n.length, n.pitch);
        if let Some(d) = drag
            && (d.index == i || (!d.resize && app.midi.selected.contains(&i) && app.midi.selected.contains(&d.index)))
        {
            if d.resize {
                if d.index == i {
                    ln = (ln + d.dx_ticks).max(grid_ticks.min(ln).max(1));
                }
            } else {
                st = (st + d.dx_ticks).max(0);
                p = (i64::from(p) + d.dy_semi).clamp(0, 127) as u8;
            }
        }
        let Some(r) = g.note_rect(st, ln, p) else { continue };
        let r = r.shrink2(vec2(0.0, (row_height / 4.0).min(1.0)));
        let selected = app.midi.selected.contains(&i);
        let amount = f32::from(n.velocity) / 127.0;
        let fill = if app.midi.velocity_colors {
            theme.midi_velocity_low.lerp_to_gamma(theme.midi_velocity_high, amount)
        } else if selected {
            Color32::WHITE
        } else {
            let k = 0.45 + 0.55 * amount;
            Color32::from_rgb((f32::from(base.r()) * k) as u8, (f32::from(base.g()) * k) as u8, (f32::from(base.b()) * k) as u8)
        };
        let border = if app.midi.velocity_colors && selected { Color32::WHITE } else { Color32::BLACK };
        painter.rect(r, 2.0, fill, Stroke::new((row_height / 4.0).min(1.0), border), StrokeKind::Inside);
    }
}

/// Pointer interaction on the roll: note and band selection, drags and clicks.
fn note_pointer(app: &mut SoundApp, ui: &mut Ui, g: &Roll<'_>, cid: ClipId, pencil: bool) {
    let Roll { sequence, roll, px_per_tick, grid_ticks, .. } = *g;
    // Interaction.
    let resp = ui.interact(roll, ui.scope_id().with(("roll", cid.0)), Sense::click_and_drag());
    if resp.drag_started()
        && let Some(p) = ui.input(|input| input.pointer.press_origin())
    {
        if let Some((i, edge)) = g.hit(p) {
            if !app.midi.selected.contains(&i) {
                app.midi.selected = vec![i];
            }
            app.midi.drag = Some(NoteDrag { index: i, resize: edge, start: p, dx_ticks: 0, dy_semi: 0 });
        } else {
            app.midi.band = Some(p);
        }
    }
    // Rubber-band selection on empty space.
    if let (Some(a), Some(b)) = (app.midi.band, ui.ctx().pointer_latest_pos()) {
        let band = Rect::from_two_pos(a, b);
        ui.painter().rect(
            band,
            0.0,
            Color32::from_rgba_unmultiplied(120, 170, 255, 40),
            Stroke::new(1.0, Color32::from_rgb(120, 170, 255)),
            StrokeKind::Inside,
        );
        if resp.drag_stopped() {
            app.midi.selected = sequence
                .notes
                .iter()
                .enumerate()
                .filter(|(_, n)| g.note_rect(n.start, n.length, n.pitch).is_some_and(|r| r.intersects(band)))
                .map(|(i, _)| i)
                .collect();
            app.midi.band = None;
        }
    }
    if resp.dragged()
        && let (Some(d), Some(p)) = (&mut app.midi.drag, resp.interact_pointer_pos())
    {
        d.dx_ticks = g.snap((p.x - d.start.x) / px_per_tick);
        if let Some(note) = sequence.notes.get(d.index)
            && let Some(row) = pitch_row(g.pitches, note.pitch)
        {
            let offset = ((p.y - d.start.y) / g.row_height).round() as isize;
            let target = g.pitches[row.saturating_add_signed(offset).min(g.pitches.len() - 1)];
            d.dy_semi = i64::from(target) - i64::from(note.pitch);
        }
    }
    if resp.drag_stopped()
        && let Some(d) = app.midi.drag.take()
    {
        if d.resize {
            if let Some(n) = sequence.notes.get(d.index) {
                let _ = app.run("midi.note_edit", json!({"clip": cid.0, "index": d.index, "length_ticks": (n.length + d.dx_ticks).max(1)}));
            }
        } else if d.dx_ticks != 0 || d.dy_semi != 0 {
            let _ = app.run("midi.notes_move", json!({"clip": cid.0, "indices": app.midi.selected, "ticks": d.dx_ticks, "semitones": d.dy_semi}));
            app.midi.selected.clear();
        }
    }
    if resp.clicked()
        && let Some(p) = resp.interact_pointer_pos()
    {
        match g.hit(p) {
            Some((i, _)) => {
                if ui.input(|x| x.modifiers.shift) {
                    if !app.midi.selected.contains(&i) {
                        app.midi.selected.push(i);
                    }
                } else {
                    app.midi.selected = vec![i];
                }
                // Audition on the instrument would go here (needs a live MIDI input path).
            }
            None => {
                if pencil && let Some(pitch) = g.pitch_at(p.y) {
                    let start = (((p.x - roll.min.x) / px_per_tick) as i64 / grid_ticks) * grid_ticks;
                    let _ = app.run(
                        "midi.note_add",
                        json!({"clip": cid.0, "pitch": pitch, "start_ticks": start.max(0), "length_ticks": grid_ticks, "velocity": app.midi.insertion_velocity}),
                    );
                }
                app.midi.selected.clear();
            }
        }
    }
}

/// Keyboard: select all, move and delete notes.
fn note_keys(app: &mut SoundApp, ui: &mut Ui, g: &Roll<'_>, cid: ClipId) {
    let Roll { sequence, roll, grid_ticks, .. } = *g;
    // Keyboard: Cmd+A select all; arrows transpose (Shift = octave) and move by the grid.
    if ui.rect_contains_pointer(roll) && !crate::framework::widget_has_keyboard(ui.ctx()) {
        let (all, up, down, left, right, shift) = ui.input(|i| {
            let arrows = !i.modifiers.alt && !i.modifiers.command && !i.modifiers.ctrl;
            (
                i.modifiers.command && i.key_pressed(egui::Key::A),
                arrows && i.key_pressed(egui::Key::ArrowUp),
                arrows && i.key_pressed(egui::Key::ArrowDown),
                arrows && !i.modifiers.shift && i.key_pressed(egui::Key::ArrowLeft),
                arrows && !i.modifiers.shift && i.key_pressed(egui::Key::ArrowRight),
                i.modifiers.shift,
            )
        });
        if all {
            app.midi.selected = (0..sequence.notes.len()).collect();
        }
        let semi = if up {
            1
        } else if down {
            -1
        } else {
            0
        } * if shift { 12 } else { 1 };
        let ticks = if right {
            grid_ticks
        } else if left {
            -grid_ticks
        } else {
            0
        };
        if (semi != 0 || ticks != 0) && !app.midi.selected.is_empty() {
            let moved = app.run("midi.notes_move", json!({"clip": cid.0, "indices": app.midi.selected, "ticks": ticks, "semitones": semi}));
            // The engine re-sorts the notes: follow the moved ones to their new indices, so the
            // selection never points at other notes and the arrows can keep nudging it.
            app.midi.selected = moved.ok().and_then(|v| serde_json::from_value(v["indices"].clone()).ok()).unwrap_or_default();
        }
    }
    if !app.midi.selected.is_empty()
        && !crate::framework::widget_has_keyboard(ui.ctx())
        && ui.input(|i| i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace))
    {
        let _ = app.run("midi.note_delete", json!({"clip": cid.0, "indices": app.midi.selected}));
        app.midi.selected.clear();
    }
}

/// The velocity lane under the roll.
fn velocity_lane(app: &mut SoundApp, ui: &mut Ui, g: &Roll<'_>, cid: ClipId, base: Color32, label_x: f32) {
    let Roll { sequence, vel, .. } = *g;
    let t = Tokens::current();
    // Velocity lane.
    ui.painter().rect_filled(vel, 0.0, Color32::from_rgb(28, 28, 30));
    ui.painter().text(pos2(label_x, vel.center().y), Align2::LEFT_CENTER, crate::localization::text("Velocity"), regular(10.0), t.text_dim);
    let vresp = ui.interact(vel, ui.scope_id().with(("vel", cid.0)), Sense::click_and_drag());
    for (i, n) in sequence.notes.iter().enumerate() {
        let x = g.x_of(n.start);
        let h = (vel.height() - 4.0) * f32::from(n.velocity) / 127.0;
        let col = if app.midi.selected.contains(&i) { Color32::WHITE } else { base };
        ui.painter().line_segment([pos2(x + 1.0, vel.max.y - 2.0), pos2(x + 1.0, vel.max.y - 2.0 - h)], Stroke::new(3.0, col));
        ui.painter().circle_filled(pos2(x + 1.0, vel.max.y - 2.0 - h), 2.5, col);
    }
    if (vresp.clicked() || vresp.dragged())
        && let Some(p) = vresp.interact_pointer_pos()
        && let Some((i, n)) = sequence.notes.iter().enumerate().min_by_key(|(_, n)| ((g.x_of(n.start) - p.x).abs() * 10.0) as i64)
        && (g.x_of(n.start) - p.x).abs() < 8.0
    {
        let v = (((vel.max.y - 2.0 - p.y) / (vel.height() - 4.0)) * 127.0).round().clamp(1.0, 127.0) as i64;
        let _ = app.engine.execute_merged("midi.note_edit", &json!({"clip": cid.0, "index": i, "velocity": v}), &format!("vel:{}", cid.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_lines_are_bounded_by_the_roll_width_not_the_clip_length() {
        let sixteenth = TICKS_PER_QUARTER / 4;
        // A 1000 pt roll showing a 4-bar clip: every sixteenth is 16 pt apart and drawn.
        assert_eq!(grid_stride(sixteenth, 1000.0 / (16.0 * TICKS_PER_QUARTER as f32)), sixteenth);
        // The same roll over a clip a billion ticks long: at most a line every 4 pt.
        let (len, px_per_tick) = (1_000_000_000i64, 1000.0 / 1_000_000_000.0f32);
        let step = grid_stride(sixteenth, px_per_tick);
        assert_eq!(step % (TICKS_PER_QUARTER * 4), 0, "lines fall on bars");
        assert!((len / step) <= 251, "{} lines", len / step);
        // a dotted quarter grid (1440 ticks): every line is also a grid position
        let dotted = TICKS_PER_QUARTER * 3 / 2;
        let step = grid_stride(dotted, px_per_tick);
        assert_eq!((step % dotted, step % (TICKS_PER_QUARTER * 4)), (0, 0), "lines are snap positions on bars: {step}");
        assert!((len / step) <= 251, "{} lines", len / step);
        assert!(grid_stride(0, 0.0) >= TICKS_PER_QUARTER * 4, "a zero grid or width still advances");
    }

    #[test]
    fn switching_clip_drops_selection_and_gestures() {
        let mut st = MidiEditorState { selected: vec![0, 2], clip: Some(ClipId(1)), band: Some(pos2(1.0, 2.0)), ..Default::default() };
        st.switch_clip(ClipId(1));
        assert_eq!(st.selected, vec![0, 2]);
        st.switch_clip(ClipId(2));
        assert!(st.selected.is_empty());
        assert!(st.drag.is_none() && st.band.is_none());
        assert_eq!(st.clip, Some(ClipId(2)));
    }
}
