//! Score Editor: selected MIDI passages as written notation.
//!
//! A readable sketch rather than an engraving engine: note heads by duration (whole, half,
//! quarter, eighth with flags), stems, key-aware accidentals, ledger lines, bar lines from the
//! meter map, rests for silent spans, and the clef split at middle C.

use crate::SoundApp;
use crate::midi_editor::{NoteRef, note_refs_from_parts, selected_parts};
use crate::theme::{bold, regular};
use egui::{Align2, Color32, Pos2, Rect, Sense, Shape, Stroke, pos2, vec2};
use soundcraft_engine::score::{
    EDITOR_FINAL_BAR, NATURAL_PITCHES, OverlapNotation, ScoreEditorCredits, ScoreKey, ScoreSetup, StaffTie, WrittenClef, WrittenRhythmGrid,
    WrittenTransposition, staff_ties, truncate_overlaps,
};
use soundcraft_engine::score_annotation::ChordAnnotation;
use soundcraft_midi::Note;
use soundcraft_model::{BeatUnit, Clip, ClipContent, ClipId, Session, SessionPosition, Tool, Track, TrackId};
use soundcraft_time::{GridValue, NoteValue, Samples, TICKS_PER_QUARTER, TempoMap};
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::Arc;

const STEP: f32 = 6.0; // half the distance between staff lines
const PX_PER_TICK: f32 = 0.07;
const SCORE_BARS_PER_PAGE: usize = 8;

/// Straighten the display of a swung 2:1 eighth pair inside each beat, leaving the MIDI notes
/// untouched. A swung second eighth starts at two thirds of the beat; notation shows it halfway.
fn straighten_swung_eighths(notes: &mut [Note]) {
    const Q: i64 = TICKS_PER_QUARTER;
    let mut index = 0;
    while index + 1 < notes.len() {
        let (first, second) = (notes[index], notes[index + 1]);
        let beat = first.start.div_euclid(Q);
        let offset = first.start.rem_euclid(Q);
        let next_offset = second.start.rem_euclid(Q);
        if second.start.div_euclid(Q) == beat
            && offset == 0
            && next_offset > Q / 2
            && next_offset < Q
            && first.length <= next_offset
            && second.length <= Q / 2
        {
            notes[index].length = Q / 2;
            notes[index + 1].start = beat * Q + Q / 2;
            notes[index + 1].length = Q / 2;
            index += 2;
        } else {
            index += 1;
        }
    }
}

fn added_bar_ticks(map: &TempoMap, after_tick: i64, bars: u32) -> i64 {
    let first = map.bar_beat_at_tick(after_tick.saturating_sub(1)).bar.saturating_add(1);
    let mut total = 0;
    for bar in first..first.saturating_add(i64::from(bars)) {
        total += map.bar_start_tick(bar + 1).saturating_sub(map.bar_start_tick(bar));
    }
    total
}

type PitchSpelling = (usize, i16); // letter C–B, alteration from the natural pitch

#[derive(Clone, Copy)]
struct KeySpelling {
    spellings: [PitchSpelling; 12],
    alterations: [i16; 7],
}

impl KeySpelling {
    const SHARPS: Self =
        Self { spellings: [(0, 0), (0, 1), (1, 0), (1, 1), (2, 0), (3, 0), (3, 1), (4, 0), (4, 1), (5, 0), (5, 1), (6, 0)], alterations: [0; 7] };
    const FLATS: Self = Self {
        spellings: [(0, 0), (1, -1), (1, 0), (2, -1), (2, 0), (3, 0), (4, -1), (4, 0), (5, -1), (5, 0), (6, -1), (6, 0)],
        alterations: [0; 7],
    };

    fn from_key(key: ScoreKey) -> Self {
        let mut spelling = if key.alterations.iter().sum::<i16>() < 0 { Self::FLATS } else { Self::SHARPS };
        for (letter, alteration) in key.alterations.into_iter().enumerate() {
            let pitch = NATURAL_PITCHES[letter] + alteration;
            spelling.spellings[pitch.rem_euclid(12) as usize] = (letter, alteration);
        }
        spelling.alterations = key.alterations;
        spelling
    }

    /// Written diatonic step relative to C4, plus its accidental.
    fn staff_pitch(self, pitch: u8) -> (i32, i16) {
        let pitch = i16::from(pitch);
        let (letter, alteration) = self.spellings[pitch.rem_euclid(12) as usize];
        let octave = (pitch - alteration).div_euclid(12) - 5;
        (i32::from(octave) * 7 + letter as i32, alteration)
    }

    /// Sounding pitch at a written staff line or space in this key.
    fn pitch_at_step(self, step: i32) -> Option<u8> {
        let letter = step.rem_euclid(7) as usize;
        let octave = step.div_euclid(7) + 5;
        let pitch = octave.saturating_mul(12).saturating_add(i32::from(NATURAL_PITCHES[letter] + self.alterations[letter]));
        u8::try_from(pitch).ok()
    }
}

struct PartSpelling {
    keys: Vec<(Samples, KeySpelling)>,
    transposition: WrittenTransposition,
    default_key: KeySpelling,
}

impl PartSpelling {
    fn new(events: &[(Samples, String)], transposition: WrittenTransposition) -> Self {
        let default_key = if transposition == WrittenTransposition::Concert {
            KeySpelling::SHARPS
        } else {
            KeySpelling::from_key(transposition.written_key(ScoreKey::default()))
        };
        let mut keys: Vec<_> = events
            .iter()
            .map(|(at, key)| (*at, ScoreKey::parse(key).map_or(default_key, |key| KeySpelling::from_key(transposition.written_key(key)))))
            .collect();
        keys.sort_by_key(|(at, _)| *at);
        Self { keys, transposition, default_key }
    }

    fn at(&self, onset: Samples) -> StaffPitch {
        let index = self.keys.partition_point(|(event, _)| *event <= onset);
        let key = self.keys[..index].last().map_or(self.default_key, |(_, key)| *key);
        StaffPitch { key, transposition: self.transposition }
    }
}

#[derive(Clone, Copy)]
struct StaffPitch {
    key: KeySpelling,
    transposition: WrittenTransposition,
}

impl StaffPitch {
    fn spelling(self, sounding: u8) -> (i32, i16) {
        self.key.staff_pitch(self.transposition.written_pitch(sounding))
    }

    fn sounding(self, step: i32) -> Option<u8> {
        self.key.pitch_at_step(step).and_then(|written| self.transposition.sounding_pitch(written))
    }
}

fn draw_accidental(painter: &egui::Painter, x: f32, y: f32, alteration: i16, ink: Color32) {
    let stroke = Stroke::new(1.1, ink);
    match alteration {
        -2 | -1 => {
            for sign in 0..alteration.unsigned_abs() {
                let cx = x - 5.0 * f32::from(sign);
                painter.line_segment([pos2(cx, y - 8.0), pos2(cx, y + 5.0)], stroke);
                painter.add(Shape::line(
                    vec![pos2(cx, y - 1.0), pos2(cx + 3.0, y - 3.0), pos2(cx + 4.0, y), pos2(cx + 2.5, y + 2.5), pos2(cx, y + 5.0)],
                    stroke,
                ));
            }
        }
        1 => {
            for dx in [-2.6, 1.2] {
                painter.line_segment([pos2(x + dx - 1.0, y - 5.0), pos2(x + dx + 1.0, y + 5.0)], stroke);
            }
            for dy in [-1.8, 1.8] {
                painter.line_segment([pos2(x - 5.0, y + dy), pos2(x + 5.0, y + dy - 1.0)], stroke);
            }
        }
        2 => {
            painter.line_segment([pos2(x - 3.5, y - 3.5), pos2(x + 3.5, y + 3.5)], Stroke::new(2.1, ink));
            painter.line_segment([pos2(x + 3.5, y - 3.5), pos2(x - 3.5, y + 3.5)], Stroke::new(2.1, ink));
        }
        _ => {}
    }
}

#[derive(Clone, Copy)]
struct ScoreMeasure {
    bar: i64,
    start: i64,
    end: i64,
    complete: bool,
}

fn score_measures(map: &TempoMap, base: i64, length: i64) -> Vec<ScoreMeasure> {
    let first = map.bar_beat_at_tick(base).bar;
    let mut measures = Vec::new();
    for bar in first..first.saturating_add(2000) {
        let head = map.bar_start_tick(bar).saturating_sub(base);
        let tail = map.bar_start_tick(bar + 1).saturating_sub(base);
        if head >= length || tail <= head {
            break;
        }
        measures.push(ScoreMeasure { bar, start: head.max(0), end: tail.min(length), complete: head >= 0 && tail <= length });
    }
    measures
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ScoreRest {
    start: i64,
    length: i64,
    whole_measure: bool,
}

fn score_rests(notes: &[Note], measures: &[ScoreMeasure]) -> Vec<ScoreRest> {
    score_rests_at(notes, measures, 0, i64::MAX)
}

fn score_rests_at(notes: &[Note], measures: &[ScoreMeasure], offset: i64, clip_length: i64) -> Vec<ScoreRest> {
    const Q: i64 = TICKS_PER_QUARTER;
    const VALUES: [i64; 11] = [4 * Q, 3 * Q, 2 * Q, 3 * Q / 2, Q, 3 * Q / 4, Q / 2, 3 * Q / 8, Q / 4, Q / 8, Q / 16];
    let end = measures.last().map_or(0, |m| m.end);
    let mut spans: Vec<_> = notes
        .iter()
        .filter_map(|n| {
            let from = n.start.max(0).saturating_add(offset).max(0);
            let to = n.end().min(clip_length).saturating_add(offset).min(end);
            (to > from).then_some((from, to))
        })
        .collect();
    spans.sort_unstable();
    spans.push((end, end));

    let mut rests = Vec::new();
    let mut measure_index = 0;
    let mut previous_end = 0;
    for (next_start, next_end) in spans {
        let mut start = previous_end;
        previous_end = previous_end.max(next_end);
        while start < next_start {
            while measure_index < measures.len() && measures[measure_index].end <= start {
                measure_index += 1;
            }
            let Some(measure) = measures.get(measure_index) else { break };
            let tail = measure.end.min(next_start);
            let whole_measure = measure.complete && start == measure.start && tail == measure.end;
            let remaining = tail - start;
            let length = if whole_measure { remaining } else { VALUES.into_iter().find(|&length| length <= remaining).unwrap_or(remaining) };
            rests.push(ScoreRest { start, length, whole_measure });
            start += length;
        }
    }
    rests
}

fn draw_rest(p: &egui::Painter, x: f32, y: f32, rest: ScoreRest, ink: Color32) {
    const Q: i64 = TICKS_PER_QUARTER;
    let line = Stroke::new(1.6, ink);
    let box_size = vec2(10.0, 4.0);
    let dotted = [3 * Q, 3 * Q / 2, 3 * Q / 4, 3 * Q / 8].contains(&rest.length);
    let value = if dotted { rest.length * 2 / 3 } else { rest.length };
    match value {
        _ if rest.whole_measure || value == 4 * Q => {
            p.rect_filled(Rect::from_center_size(pos2(x, y - 10.0), box_size), 0.0, ink);
        }
        _ if value == 2 * Q => {
            p.rect_filled(Rect::from_center_size(pos2(x, y - 2.0), box_size), 0.0, ink);
        }
        Q => {
            p.add(Shape::line(
                vec![
                    pos2(x - 2.0, y - 9.0),
                    pos2(x + 2.0, y - 4.0),
                    pos2(x - 2.0, y),
                    pos2(x + 2.0, y + 4.0),
                    pos2(x - 2.0, y + 3.0),
                    pos2(x - 3.0, y + 8.0),
                ],
                line,
            ));
        }
        _ if value < Q / 16 => {
            p.line_segment([pos2(x, y), pos2(x + 3.0, y)], line);
        }
        _ => {
            p.line_segment([pos2(x + 3.0, y - 5.0), pos2(x - 2.0, y + 11.0)], line);
            let flags = match value {
                v if v >= Q / 2 => 1,
                v if v >= Q / 4 => 2,
                v if v >= Q / 8 => 3,
                _ => 4,
            };
            for flag in 0..flags {
                let fy = y - 4.0 + (flag as f32) * 4.0;
                p.circle_filled(pos2(x - 2.5, fy), 1.8, ink);
                p.line_segment([pos2(x - 2.5, fy), pos2(x + 2.5 - (flag as f32), fy + 2.0)], line);
            }
        }
    }
    if dotted && !rest.whole_measure {
        p.circle_filled(pos2(x + 8.0, y - 1.0), 1.6, ink);
    }
}

fn engraved_notes<'a>(
    notes: &'a [Note],
    length: i64,
    overlap: OverlapNotation,
    grid: WrittenRhythmGrid,
    map: &TempoMap,
    base: i64,
) -> Cow<'a, [Note]> {
    if overlap == OverlapNotation::Tie && grid == WrittenRhythmGrid::Source {
        return Cow::Borrowed(notes);
    }
    let mut written: Vec<_> = notes.iter().map(|note| grid.display_note(map, base, length, *note)).collect();
    if overlap == OverlapNotation::Truncate {
        let mut spans: Vec<_> = written
            .iter()
            .enumerate()
            .filter(|(_, note)| (0..length).contains(&note.start) && note.length > 0)
            .map(|(index, note)| (note.start, note.end(), index))
            .collect();
        truncate_overlaps(&mut spans);
        for (start, end, index) in spans {
            written[index].length = end - start;
        }
    }
    Cow::Owned(written)
}

#[derive(Clone, Copy)]
enum NoteTimeEdit {
    Onset,
    Duration,
}

#[derive(Clone, Copy)]
enum NoteEdit {
    Onset(i64),
    Duration(i64),
    Pitch(u8),
}

#[derive(Clone, Copy)]
struct NoteDrag {
    revision: u64,
    from: Pos2,
}

fn note_drag(ui: &egui::Ui, handle: &egui::Response, revision: u64) -> (Option<egui::Vec2>, bool, bool) {
    let state = handle.id.with("drag_origin");
    let primary = egui::PointerButton::Primary;
    if handle.drag_started_by(primary)
        && let Some(from) = ui.input(|input| input.pointer.press_origin())
    {
        handle.request_focus();
        ui.ctx().data_mut(|data| data.insert_temp(state, NoteDrag { revision, from }));
    }
    let dragging = handle.dragged_by(primary);
    let released = handle.drag_stopped_by(primary);
    let cancelled = dragging && crate::framework::escape_pressed(ui.ctx());
    let drag = ui.ctx().data(|data| data.get_temp::<NoteDrag>(state));
    if cancelled || released {
        ui.ctx().data_mut(|data| data.remove::<NoteDrag>(state));
    }
    let delta = drag
        .filter(|d| d.revision == revision && !cancelled && (dragging || released))
        .and_then(|d| handle.interact_pointer_pos().map(|point| point - d.from));
    (delta, dragging, released)
}

fn note_time_handle(
    ui: &egui::Ui,
    id: egui::Id,
    head: Rect,
    revision: u64,
    note: Note,
    clip_length: i64,
    edit: NoteTimeEdit,
) -> (Option<i64>, Option<i64>) {
    let (x, cursor, current, min, limit, label) = match edit {
        NoteTimeEdit::Onset => (head.left(), egui::CursorIcon::Grab, note.start, 0, clip_length.saturating_sub(note.length), "Move note in time"),
        NoteTimeEdit::Duration => {
            (head.right(), egui::CursorIcon::ResizeHorizontal, note.length, 1, clip_length.saturating_sub(note.start), "Trim note duration")
        }
    };
    let edge = match edit {
        NoteTimeEdit::Onset => x - 2.0,
        NoteTimeEdit::Duration => x + 2.0,
    };
    let hit = Rect::from_center_size(pos2(edge, head.center().y), vec2(6.0, 12.0));
    if !ui.clip_rect().intersects(hit) {
        return (None, None);
    }
    let limit = limit.max(current).max(min);
    let shifted = |delta| current.saturating_add(delta).clamp(min, limit);
    let label = crate::localization::text(label);
    let handle = ui.interact(hit, id, Sense::drag()).on_hover_cursor(cursor).on_hover_text(label);
    handle.widget_info(|| egui::WidgetInfo::slider(true, current as f64, label));
    let (delta, dragging, released) = note_drag(ui, &handle, revision);
    let preview = delta.map(|offset| shifted((offset.x / PX_PER_TICK).round() as i64));
    let keyboard_edit = if handle.has_focus() && !dragging && !released {
        ui.input_mut(|input| {
            let step = TICKS_PER_QUARTER / 4;
            if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft) {
                Some(shifted(-step))
            } else if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight) {
                Some(shifted(step))
            } else {
                None
            }
        })
    } else {
        None
    };

    if handle.hovered() || dragging || handle.has_focus() {
        let p = ui.painter();
        let ink = Color32::from_rgb(55, 85, 135);
        let guide_y = head.max.y + 3.0;
        let (from, to) = match edit {
            NoteTimeEdit::Onset => (x, x + preview.unwrap_or(current).saturating_sub(current) as f32 * PX_PER_TICK),
            NoteTimeEdit::Duration => (head.center().x, head.center().x + preview.unwrap_or(current) as f32 * PX_PER_TICK),
        };
        p.line_segment([pos2(from, guide_y), pos2(to, guide_y)], Stroke::new(1.0, ink));
        p.line_segment([pos2(to, guide_y - 3.0), pos2(to, guide_y + 3.0)], Stroke::new(1.5, ink));
        p.circle_filled(pos2(x, head.center().y), 2.0, ink);
    }
    let commit = preview.filter(|_| released).or(keyboard_edit).filter(|&value| value != current);
    (preview, commit)
}

struct PitchPreview {
    pitch: Option<u8>,
    changed: Option<u8>,
    commit: Option<u8>,
}

fn pitch_handle(ui: &egui::Ui, id: egui::Id, head: Rect, revision: u64, note: Note, staff_pitch: StaffPitch) -> PitchPreview {
    let hit = Rect::from_center_size(head.center(), vec2(7.5, 12.0));
    let mut result = PitchPreview { pitch: None, changed: None, commit: None };
    if !ui.clip_rect().intersects(hit) {
        return result;
    }
    let label = crate::localization::text("Change note pitch");
    let handle = ui.interact(hit, id, Sense::drag()).on_hover_cursor(egui::CursorIcon::ResizeVertical).on_hover_text(label);
    handle.widget_info(|| egui::WidgetInfo::slider(true, f64::from(staff_pitch.transposition.written_pitch(note.pitch)), label));
    let (delta, _, released) = note_drag(ui, &handle, revision);
    let heard_id = id.with("last_pitch");
    if handle.drag_started() || released && delta.is_none() {
        ui.ctx().data_mut(|data| data.remove::<u8>(heard_id));
    }
    if let Some(delta) = delta {
        let steps = (-delta.y / STEP).round() as i32;
        let step = staff_pitch.spelling(note.pitch).0;
        result.pitch = if steps == 0 { Some(note.pitch) } else { staff_pitch.sounding(step.saturating_add(steps)) };
        if let Some(pitch) = result.pitch {
            let previous = ui.ctx().data(|data| data.get_temp::<u8>(heard_id)).unwrap_or(note.pitch);
            if pitch != previous {
                result.changed = Some(pitch);
                ui.ctx().data_mut(|data| data.insert_temp(heard_id, pitch));
            }
            if released && pitch != note.pitch {
                result.commit = Some(pitch);
            }
        }
    }
    if released {
        ui.ctx().data_mut(|data| data.remove::<u8>(heard_id));
    }
    result
}

fn paint_note(p: &egui::Painter, head: Rect, step: i32, alteration: i16, shown_length: i64, ink: Color32, clef: WrittenClef) {
    let Pos2 { x, y } = head.center();
    let y_of = |line: i32| y + (step - line) as f32 * STEP;
    let (bottom, top) = staff_bounds(clef);
    let ledgers: Vec<i32> = if step >= top + 2 {
        (top + 2..=step).step_by(2).collect()
    } else if step <= bottom - 2 {
        (step..=bottom - 2).filter(|s| s % 2 == 0).collect()
    } else if clef == WrittenClef::Automatic && (step == 0 || step == 1) {
        vec![0]
    } else {
        Vec::new()
    };
    for l in ledgers {
        p.line_segment([pos2(x - 7.0, y_of(l)), pos2(x + 7.0, y_of(l))], Stroke::new(1.0, ink));
    }
    let dotted = NoteValue::ALL.into_iter().filter(|value| *value != NoteValue::Bar).any(|value| shown_length == value.ticks() * 3 / 2);
    let head_length = if dotted { shown_length * 2 / 3 } else { shown_length };
    let q = head_length as f32 / TICKS_PER_QUARTER as f32;
    let hollow = q >= 1.75;
    if hollow {
        p.add(Shape::ellipse_stroke(head.center(), head.size() * 0.5, Stroke::new(1.6, ink)));
    } else {
        p.add(Shape::ellipse_filled(head.center(), head.size() * 0.5, ink));
    }
    draw_accidental(p, x - 12.0, y, alteration, ink);
    if dotted {
        p.circle_filled(pos2(x + 8.0, y - 1.5), 1.4, ink);
    }
    if q < 3.5 {
        // Stems up below the middle line of each staff, down above it.
        let up = match clef {
            WrittenClef::Treble => step < 6,
            WrittenClef::Bass => step < -6,
            WrittenClef::Automatic => {
                if step >= 0 {
                    step < 6
                } else {
                    step < -6
                }
            }
        };
        let (sx, sy0, sy1): (f32, f32, f32) = if up { (x + 4.5, y, y - 26.0) } else { (x - 4.5, y, y + 26.0) };
        p.line_segment([pos2(sx, sy0), pos2(sx, sy1)], Stroke::new(1.2, ink));
        let flags = if q <= 0.3 {
            2
        } else if q <= 0.6 {
            1
        } else {
            0
        };
        for f in 0..flags {
            let fy = sy1 + if up { f as f32 * 6.0 } else { -(f as f32) * 6.0 };
            let tip: Pos2 = pos2(sx + 8.0, fy + if up { 10.0 } else { -10.0 });
            p.line_segment([pos2(sx, fy), tip], Stroke::new(1.6, ink));
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum ScoreEntryDuration {
    FollowGrid,
    Fixed(BeatUnit),
}

impl ScoreEntryDuration {
    fn parse(id: &str) -> Option<Self> {
        if id == "follow_grid" { Some(Self::FollowGrid) } else { BeatUnit::by_id(id).map(Self::Fixed) }
    }

    fn label(self) -> String {
        match self {
            Self::FollowGrid => crate::localization::text("Follow Grid").into(),
            Self::Fixed(unit) => crate::dialogs::beat_unit_label(unit),
        }
    }

    fn ticks(self, session: &Session, at: i64) -> i64 {
        match (self, session.edit.grid) {
            (Self::Fixed(unit), _) => unit.ticks(),
            (Self::FollowGrid, GridValue::Note { value, dotted, triplet }) => {
                let mut ticks = if value == NoteValue::Bar { session.tempo.meter_at_tick(at).ticks_per_bar() } else { value.ticks() };
                if dotted {
                    ticks = ticks * 3 / 2;
                }
                if triplet {
                    ticks = ticks * 2 / 3;
                }
                ticks.max(1)
            }
            (Self::FollowGrid, grid) => {
                let map = &session.tempo;
                let rate = session.sample_rate;
                let start = map.tick_to_samples(at, rate);
                let step = grid.step_samples(start, rate, map, session.frame_rate);
                map.samples_to_ticks(start.saturating_add(step), rate).saturating_sub(at).max(1)
            }
        }
    }
}

impl From<ScoreEntryDuration> for String {
    fn from(duration: ScoreEntryDuration) -> Self {
        match duration {
            ScoreEntryDuration::FollowGrid => "follow_grid".into(),
            ScoreEntryDuration::Fixed(unit) => unit.id(),
        }
    }
}

impl TryFrom<String> for ScoreEntryDuration {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value).ok_or("duration must be follow_grid or a note value such as 1/8.")
    }
}

/// Per-installation defaults for notes entered with the score pencil.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ScoreEntryDefaults {
    pub duration: ScoreEntryDuration,
    pub velocity: u8,
    pub audition: bool,
}

impl Default for ScoreEntryDefaults {
    fn default() -> Self {
        Self { duration: ScoreEntryDuration::Fixed(BeatUnit::QUARTER), velocity: 100, audition: false }
    }
}

impl ScoreEntryDefaults {
    pub(crate) fn command(&mut self, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        let mut draft = *self;
        if let Some(duration) = params.get("duration") {
            draft.duration =
                duration.as_str().and_then(ScoreEntryDuration::parse).ok_or("duration must be follow_grid or a note value such as 1/8.")?;
        }
        if let Some(velocity) = params.get("velocity") {
            draft.velocity = velocity.as_u64().filter(|value| (1..=127).contains(value)).ok_or("velocity must be an integer from 1 to 127")? as u8;
        }
        if let Some(audition) = params.get("audition") {
            draft.audition = audition.as_bool().ok_or("audition must be true or false")?;
        }
        *self = draft;
        Ok(serde_json::json!({"duration": String::from(self.duration), "velocity": self.velocity, "audition": self.audition}))
    }
}

fn pencil_note(
    point: egui::Vec2,
    base: i64,
    clip_length: i64,
    session: &Session,
    spelling: &PartSpelling,
    defaults: ScoreEntryDefaults,
) -> Option<Note> {
    if point.x < 0.0 {
        return None;
    }
    let raw = (point.x / PX_PER_TICK).round() as i64;
    if raw >= clip_length {
        return None;
    }
    let at = base.saturating_add(raw);
    let map = &session.tempo;
    let bar = map.bar_start_tick(map.bar_beat_at_tick(at).bar);
    let sixteenth = TICKS_PER_QUARTER / 4;
    let tick = bar.saturating_add(at.saturating_sub(bar) / sixteenth * sixteenth);
    let start = tick.saturating_sub(base).max(0);
    let end = clip_length - start;
    let step = (-point.y / STEP).round() as i32;
    let onset = base.saturating_add(start);
    let pitch = spelling.at(map.tick_to_samples(onset, session.sample_rate)).sounding(step)?;
    Some(Note {
        pitch,
        velocity: defaults.velocity.clamp(1, 127),
        release_velocity: 64,
        muted: false,
        channel: 0,
        start,
        length: defaults.duration.ticks(session, onset).min(end),
    })
}

fn pencil_controls(ui: &mut egui::Ui, tool: Tool, document: u64, defaults: &mut ScoreEntryDefaults) -> (bool, Option<Tool>) {
    let text = crate::localization::text;
    let mut pencil = tool == Tool::Pencil;
    let prior_tool_id = ui.scope_id().with(("score_pencil_prior_tool", document));
    let mut change = None;
    ui.horizontal(|ui| {
        if ui.toggle_value(&mut pencil, text("Pencil")).changed() {
            let next = if pencil {
                ui.ctx().data_mut(|data| data.insert_temp(prior_tool_id, tool));
                Tool::Pencil
            } else {
                ui.ctx().data(|data| data.get_temp::<Tool>(prior_tool_id)).unwrap_or_default()
            };
            change = Some(next);
        }
        ui.checkbox(&mut defaults.audition, text("Audition notes"));
        if pencil {
            egui::ComboBox::from_label(text("Note duration"))
                .height(420.0)
                .selected_text(defaults.duration.label())
                .show_ui(ui, |ui| {
                    let choices = std::iter::once(ScoreEntryDuration::FollowGrid).chain(BeatUnit::choices().map(ScoreEntryDuration::Fixed));
                    for duration in choices {
                        ui.selectable_value(&mut defaults.duration, duration, duration.label());
                    }
                })
                .response
                .accessible_name(text("Note duration"));
            ui.label(text("Note velocity"));
            ui.add(egui::DragValue::new(&mut defaults.velocity).range(1..=127)).accessible_name(text("Note velocity"));
        }
    });
    (pencil, change)
}

struct ScorePart<'a> {
    track: &'a Track,
    clip: Option<&'a Clip>,
}

fn selected_score_parts<'a>(s: &'a Session, primary_track: TrackId, primary: &'a Clip) -> Vec<ScorePart<'a>> {
    s.tracks
        .iter()
        .filter_map(|track| {
            if track.id == primary_track {
                return Some(ScorePart { track, clip: Some(primary) });
            }
            if !track.kind.is_midi() {
                return None;
            }
            let mut clips = track.clips().iter().filter(|clip| matches!(clip.content, ClipContent::Midi { .. }));
            let selected_clip = clips.clone().find(|clip| s.edit.selected_clips.contains(&clip.id));
            if selected_clip.is_none() && !s.edit.selected_tracks.contains(&track.id) {
                return None;
            }
            let clip = selected_clip.or_else(|| clips.clone().find(|clip| clip.range().contains(primary.start))).or_else(|| clips.next());
            Some(ScorePart { track, clip })
        })
        .collect()
}

#[derive(Clone, PartialEq, Eq)]
struct ScorePassage {
    primary: ClipId,
    parts: Vec<(TrackId, Option<ClipId>)>,
    cursor: Samples,
}

impl ScorePassage {
    fn current(app: &SoundApp) -> Option<Self> {
        let primary = crate::midi_editor::target_clip(app)?;
        let s = app.engine.session();
        let (track, clip) = s.find_clip(primary)?;
        let parts = selected_score_parts(s, track, clip).into_iter().map(|part| (part.track.id, part.clip.map(|clip| clip.id))).collect();
        Some(Self { primary, parts, cursor: s.edit.selection.start })
    }

    fn resolve_parts<'a>(&self, s: &'a Session) -> Vec<ScorePart<'a>> {
        self.parts
            .iter()
            .filter_map(|&(id, clip)| {
                let track = s.track(id)?;
                let clip = clip.and_then(|id| track.clips().iter().find(|clip| clip.id == id));
                Some(ScorePart { track, clip })
            })
            .collect()
    }
}

fn score_span(s: &Session, parts: &[ScorePart<'_>], base: i64, length: i64) -> (i64, i64) {
    let ticks = |sample| s.tempo.samples_to_ticks(sample, s.sample_rate);
    let (from, to) = parts
        .iter()
        .filter_map(|part| part.clip)
        .fold((base, base.saturating_add(length)), |(from, to), clip| (from.min(ticks(clip.start)), to.max(ticks(clip.end()))));
    (from, to.saturating_sub(from).max(1))
}

fn last_written_measure_end(s: &Session, parts: &[ScorePart<'_>], hidden: &BTreeSet<TrackId>) -> Option<i64> {
    let last = parts
        .iter()
        .filter(|part| !hidden.contains(&part.track.id))
        .filter_map(|part| {
            let clip = part.clip?;
            let ClipContent::Midi { sequence } = &clip.content else { return None };
            let start = s.tempo.samples_to_ticks(clip.start, s.sample_rate);
            let length = s.tempo.samples_to_ticks(clip.end(), s.sample_rate).saturating_sub(start);
            let mode = OverlapNotation::for_track(s, part.track.id);
            let grid = WrittenRhythmGrid::for_track(s, part.track.id);
            let ends = sequence
                .notes
                .iter()
                .filter(|note| (0..length).contains(&note.start) && note.length > 0)
                .map(|note| grid.display_note(&s.tempo, start, length, *note));
            let last = match mode {
                OverlapNotation::Tie => ends.map(|note| note.end()).max(),
                // Earlier notes stop at a later onset and cannot extend past the final chord.
                OverlapNotation::Truncate => ends.map(|note| (note.start, note.end())).max().map(|(_, end)| end),
            }?;
            Some(start.saturating_add(last.min(length)))
        })
        .max()?;
    let bar = s.tempo.bar_beat_at_tick(last.saturating_sub(1)).bar;
    Some(s.tempo.bar_start_tick(bar.saturating_add(1)))
}

fn score_part_visibility(ui: &mut egui::Ui, parts: &[ScorePart<'_>], document: u64) -> BTreeSet<TrackId> {
    if parts.len() < 2 {
        return BTreeSet::new();
    }
    let id = ui.scope_id().with(("score_hidden_parts", document));
    let mut hidden = ui.ctx().data(|data| data.get_temp::<BTreeSet<TrackId>>(id)).unwrap_or_default();
    ui.horizontal_wrapped(|ui| {
        for part in parts {
            let track = part.track;
            let mut visible = !hidden.contains(&track.id);
            let label = crate::localized_format!("Show {name} staff", name = &track.name);
            if ui.push_id(track.id.0, |ui| ui.checkbox(&mut visible, label)).inner.changed() {
                if visible {
                    hidden.remove(&track.id);
                } else {
                    hidden.insert(track.id);
                }
            }
        }
    });
    ui.ctx().data_mut(|data| data.insert_temp(id, hidden.clone()));
    hidden
}

fn staff_bounds(clef: WrittenClef) -> (i32, i32) {
    match clef {
        WrittenClef::Automatic => (-10, 10),
        WrittenClef::Treble => (2, 10),
        WrittenClef::Bass => (-10, -2),
    }
}

/// How the score page fills its viewport.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ScorePageFit {
    #[default]
    Free,
    Width,
    Height,
}

struct StaffGeometry {
    rect: Rect,
    clef: WrittenClef,
    split: Option<u8>,
    scale: f32,
}

impl StaffGeometry {
    fn left(&self) -> f32 {
        self.rect.min.x + 70.0 * self.scale
    }

    fn y(&self, step: i32) -> f32 {
        let staff = if step < 0 { WrittenClef::Bass } else { WrittenClef::Treble };
        self.staff_y(step, staff)
    }

    fn staff_y(&self, step: i32, staff: WrittenClef) -> f32 {
        let (bottom, top) = staff_bounds(self.clef);
        let middle = (bottom + top) / 2;
        let gap = if self.clef == WrittenClef::Automatic && self.split.is_some() {
            match staff {
                WrittenClef::Treble => -18.0,
                WrittenClef::Bass => 18.0,
                WrittenClef::Automatic => 0.0,
            }
        } else {
            0.0
        };
        self.rect.min.y + (115.0 + gap - (step - middle) as f32 * STEP) * self.scale
    }

    fn note_clef(&self, written_pitch: u8) -> WrittenClef {
        if self.clef != WrittenClef::Automatic {
            return self.clef;
        }
        match self.split {
            Some(split) if written_pitch >= split => WrittenClef::Treble,
            Some(_) => WrittenClef::Bass,
            None => WrittenClef::Automatic,
        }
    }

    fn note_y(&self, step: i32, written_pitch: u8) -> f32 {
        self.staff_y(step, self.note_clef(written_pitch))
    }

    fn pencil_origin(&self, y: f32) -> f32 {
        let midpoint = self.staff_y(0, WrittenClef::Automatic);
        if y > midpoint { self.staff_y(0, WrittenClef::Bass) } else { self.staff_y(0, WrittenClef::Treble) }
    }

    fn x(&self, tick: i64) -> f32 {
        self.left() + tick as f32 * PX_PER_TICK * self.scale
    }
}

fn paint_chord_annotations(
    p: &egui::Painter,
    staff: &StaffGeometry,
    measures: &[ScoreMeasure],
    bar_offset: i64,
    track: TrackId,
    chords: &[ChordAnnotation],
) {
    let (_, top) = staff_bounds(staff.clef);
    for chord in chords.iter().filter(|chord| chord.track == track) {
        let Some(index) = usize::try_from(i64::from(chord.bar) - 1 - bar_offset).ok() else { continue };
        let Some(measure) = measures.get(index) else { continue };
        let x = staff.x(measure.start) + 4.0;
        p.text(pos2(x, staff.y(top + 4)), Align2::LEFT_BOTTOM, &chord.symbol, bold(12.0), Color32::from_rgb(30, 30, 40));
        if let Some(fingering) = &chord.fingering {
            p.text(pos2(x, staff.y(top + 2)), Align2::LEFT_BOTTOM, fingering, regular(9.0), Color32::from_rgb(80, 80, 92));
        }
    }
}

fn paint_staff(p: &egui::Painter, staff: &StaffGeometry, measures: &[ScoreMeasure], bar_offset: i64, final_bar: bool) {
    let r = staff.rect;
    p.rect_filled(r, 4.0, Color32::from_rgb(246, 243, 236));
    let ink = Color32::from_rgb(20, 20, 24);
    let final_x = measures.last().filter(|_| final_bar).map(|measure| staff.x(measure.end) - 8.0);
    let right = final_x.unwrap_or(r.max.x - 10.0);
    let (bottom, top) = staff_bounds(staff.clef);
    for step in (bottom..=top).step_by(2).filter(|step| *step != 0) {
        let y = staff.y(step);
        p.line_segment([pos2(r.min.x + 10.0, y), pos2(right, y)], Stroke::new(1.0, ink));
    }
    if staff.clef != WrittenClef::Bass {
        p.text(pos2(r.min.x + 22.0, staff.y(6)), Align2::CENTER_CENTER, "𝄞", regular(36.0), ink);
    }
    if staff.clef != WrittenClef::Treble {
        paint_bass_clef(p, staff, ink);
    }
    let rule = |x, width| p.line_segment([pos2(x, staff.y(top)), pos2(x, staff.y(bottom))], Stroke::new(width, ink));
    rule(r.min.x + 10.0, 2.0);
    for measure in measures {
        let x = staff.x(measure.start) - 8.0;
        rule(x, 1.0);
        let bar = measure.bar.saturating_add(bar_offset).to_string();
        p.text(pos2(x + 2.0, staff.y(top + 2)), Align2::LEFT_BOTTOM, bar, regular(9.0), Color32::from_rgb(120, 110, 100));
    }
    if let Some(last) = measures.last() {
        let x = staff.x(last.end) - 8.0;
        if final_bar {
            rule(x - 5.0, 1.0);
            rule(x, 3.0);
        } else {
            rule(x, 1.0);
        }
    }
}

fn paint_bass_clef(p: &egui::Painter, staff: &StaffGeometry, ink: Color32) {
    let f = pos2(staff.rect.min.x + 18.0, staff.y(-4));
    let curl: Vec<Pos2> = (0..=20)
        .map(|i| {
            let a = -2.6 + i as f32 * 0.19;
            let rad = 7.0 + i as f32 * 0.35;
            pos2(f.x + a.cos() * rad * 0.9 + 2.0, f.y + a.sin() * rad + 4.0)
        })
        .collect();
    p.circle_filled(pos2(f.x - 4.0, f.y), 3.0, ink);
    p.add(Shape::line(curl, Stroke::new(2.2, ink)));
    p.circle_filled(pos2(f.x + 14.0, staff.y(-3)), 1.8, ink);
    p.circle_filled(pos2(f.x + 14.0, staff.y(-5)), 1.8, ink);
}

fn paint_rests(p: &egui::Painter, staff: &StaffGeometry, rests: Vec<ScoreRest>) {
    let clip = p.clip_rect().expand(12.0);
    for rest in rests {
        let tick = if rest.whole_measure { rest.start + rest.length / 2 } else { rest.start };
        let x = staff.x(tick);
        if (clip.min.x..=clip.max.x).contains(&x) {
            let step = if staff.clef == WrittenClef::Bass { -6 } else { 6 };
            draw_rest(p, x, staff.y(step), rest, Color32::from_rgb(20, 20, 24));
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScorePlaybackScroll {
    #[default]
    None,
    AfterPlayback,
    Page,
}

impl ScorePlaybackScroll {
    fn label(self) -> &'static str {
        crate::localization::text(match self {
            Self::None => "No scrolling",
            Self::AfterPlayback => "After playback",
            Self::Page => "Page scrolling",
        })
    }

    fn control(&mut self, ui: &mut egui::Ui) {
        let label = crate::localization::text("Score playback scrolling");
        egui::ComboBox::from_label(label)
            .selected_text(self.label())
            .show_ui(ui, |ui| {
                for mode in [Self::None, Self::AfterPlayback, Self::Page] {
                    ui.selectable_value(self, mode, mode.label());
                }
            })
            .response
            .accessible_name(label);
    }
}

#[derive(Default, Clone)]
struct ChordDraft {
    bar: u32,
    symbol: String,
    fingering: String,
}

#[derive(Clone, Default)]
struct ScorePlaybackViewport {
    was_playing: bool,
    left: f32,
    width: f32,
}

impl ScorePlaybackViewport {
    fn follow(self, mode: ScorePlaybackScroll, playing: bool, tick: i64) -> Option<f32> {
        if self.width <= 0.0 {
            return None;
        }
        let x = 70.0 + tick as f32 * PX_PER_TICK;
        if (self.left..self.left + self.width).contains(&x) {
            return None;
        }
        match mode {
            ScorePlaybackScroll::AfterPlayback if self.was_playing && !playing => Some(x - 70.0),
            ScorePlaybackScroll::Page if playing => Some(self.left + ((x - self.left) / self.width).floor() * self.width),
            _ => None,
        }
    }
}

fn paint_playback_cursor(p: &egui::Painter, staff: &StaffGeometry, tick: Option<i64>) {
    if let Some(tick) = tick {
        let x = staff.x(tick);
        if (p.clip_rect().min.x..p.clip_rect().max.x).contains(&x) {
            let color = crate::theme::Tokens::current().playback;
            let (bottom, top) = staff_bounds(staff.clef);
            p.line_segment([pos2(x, staff.y(top + 2)), pos2(x, staff.y(bottom - 2))], Stroke::new(1.4, color));
        }
    }
}

struct SharedScore<'a> {
    session: &'a Session,
    document: u64,
    revision: u64,
    base: i64,
    width: f32,
    height: f32,
    scale: f32,
    measures: &'a [ScoreMeasure],
    chords: &'a [ChordAnnotation],
    final_bar: bool,
    playback_tick: Option<i64>,
}

#[derive(Clone)]
struct CachedTies {
    key: (u64, u64, i64, i64, OverlapNotation),
    ties: Arc<[StaffTie]>,
}

fn score_clip_ties(
    ui: &egui::Ui,
    clip: ClipId,
    notes: &[Note],
    length: i64,
    offset: i64,
    score: &SharedScore<'_>,
    mode: OverlapNotation,
) -> Arc<[StaffTie]> {
    let id = ui.scope_id().with(("score_clip_ties", clip.0));
    let key = (score.document, score.revision, length, offset, mode);
    if let Some(cached) = ui.ctx().data(|data| data.get_temp::<CachedTies>(id))
        && cached.key == key
    {
        return cached.ties;
    }
    let boundaries: Vec<_> = score.measures.iter().map(|m| m.start.saturating_sub(offset)).collect();
    let ties: Arc<[StaffTie]> = staff_ties(notes, length, &boundaries).into();
    ui.ctx().data_mut(|data| data.insert_temp(id, CachedTies { key, ties: Arc::clone(&ties) }));
    ties
}

fn tied_head_length(ties: &[StaffTie], note: &Note) -> i64 {
    let first = ties.partition_point(|tie| tie.from < note.start);
    ties[first..]
        .iter()
        .take_while(|tie| tie.from == note.start)
        .find(|tie| tie.pitch == note.pitch)
        .map_or(note.length, |tie| tie.to.saturating_sub(tie.from))
}

fn paint_staff_ties(p: &egui::Painter, geometry: &StaffGeometry, score: &SharedScore<'_>, spelling: &PartSpelling, offset: i64, ties: &[StaffTie]) {
    let s = score.session;
    let ink = Color32::from_rgb(20, 20, 24);
    let clip = p.clip_rect().expand(16.0);
    for tie in ties {
        let first_tick = offset.saturating_add(tie.from);
        let second_tick = offset.saturating_add(tie.to);
        let left = geometry.x(first_tick);
        let right = geometry.x(second_tick);
        if right < clip.left() || left > clip.right() {
            continue;
        }
        let at = |local: i64| {
            let sample = s.tempo.tick_to_samples(score.base.saturating_add(local), s.sample_rate);
            spelling.at(sample).spelling(tie.pitch)
        };
        let (first_step, _) = at(first_tick);
        let (step, alteration) = at(second_tick);
        let written =
            spelling.at(s.tempo.tick_to_samples(score.base.saturating_add(second_tick), s.sample_rate)).transposition.written_pitch(tie.pitch);
        let y1 = geometry.note_y(first_step, written);
        let y2 = geometry.note_y(step, written);
        if right - left > 8.0 {
            p.add(egui::epaint::QuadraticBezierShape::from_points_stroke(
                [pos2(left + 4.0, y1 + 6.0), pos2((left + right) * 0.5, (y1 + y2) * 0.5 + 16.0), pos2(right - 4.0, y2 + 6.0)],
                false,
                Color32::TRANSPARENT,
                Stroke::new(1.0, ink),
            ));
        }
        if clip.contains(pos2(right, y2)) {
            let head = Rect::from_center_size(pos2(right, y2), vec2(10.0, 7.5));
            paint_note(p, head, step, alteration, tie.continuation_length, ink, geometry.note_clef(written));
        }
    }
}

#[derive(Clone, Default)]
struct StaffSelection {
    enabled: bool,
    revision: u64,
    anchor: Option<Pos2>,
    pitch_drag: Option<StaffPitchDrag>,
    notes: Vec<NoteRef>,
}

#[derive(Clone, Copy)]
struct ScoreNoteTarget {
    note: NoteRef,
    head: Rect,
    pitch: u8,
    staff_pitch: StaffPitch,
}

#[derive(Clone)]
struct StaffPitchDrag {
    origin: Pos2,
    target: ScoreNoteTarget,
    range: std::ops::RangeInclusive<i64>,
    delta: i64,
}

impl StaffPitchDrag {
    fn update(&mut self, point: Pos2) {
        let steps = ((self.origin.y - point.y) / STEP).round() as i32;
        let pitch = self.target.pitch;
        let step = self.target.staff_pitch.spelling(pitch).0;
        let delta = if steps == 0 {
            0
        } else {
            let next = self.target.staff_pitch.sounding(step.saturating_add(steps)).unwrap_or(if steps < 0 { 0 } else { 127 });
            i64::from(next) - i64::from(pitch)
        };
        self.delta = delta.clamp(*self.range.start(), *self.range.end());
    }
}

struct ScoreSelectionTargets {
    bounds: Rect,
    heads: Vec<ScoreNoteTarget>,
}

impl Default for ScoreSelectionTargets {
    fn default() -> Self {
        Self { bounds: Rect::NOTHING, heads: Vec::new() }
    }
}

impl StaffSelection {
    fn controls(&mut self, ui: &mut egui::Ui, revision: u64, parts: &[ScorePart<'_>], hidden: &BTreeSet<TrackId>) -> bool {
        if self.revision != revision {
            self.revision = revision;
            self.anchor = None;
            self.pitch_drag = None;
            self.notes.clear();
        }
        let count = self.notes.len();
        self.notes.retain(|note| {
            parts.iter().any(|part| !hidden.contains(&part.track.id) && part.clip.is_some_and(|clip| clip.id == note.clip && !clip.edit_locked))
        });
        if self.notes.len() != count {
            self.pitch_drag = None;
        }
        let requested = ui
            .horizontal(|ui| {
                ui.toggle_value(&mut self.enabled, crate::localization::text("Select notes"));
                self.enabled
                    && ui
                        .add_enabled(
                            !self.notes.is_empty() && self.pitch_drag.is_none(),
                            egui::Button::new(crate::localization::text("Delete selected notes")),
                        )
                        .clicked()
            })
            .inner;
        if !self.enabled {
            self.anchor = None;
            self.pitch_drag = None;
            self.notes.clear();
        }
        requested
    }

    fn display_note(
        &self,
        targets: &mut ScoreSelectionTargets,
        target: ScoreNoteTarget,
        ink: Color32,
        geometry: &StaffGeometry,
    ) -> (Rect, i32, i16, Color32, WrittenClef) {
        targets.heads.push(target);
        let (original_step, original_accidental) = target.staff_pitch.spelling(target.pitch);
        if !self.notes.contains(&target.note) {
            return (
                target.head,
                original_step,
                original_accidental,
                ink,
                geometry.note_clef(target.staff_pitch.transposition.written_pitch(target.pitch)),
            );
        }
        let delta = self.pitch_drag.as_ref().map_or(0, |drag| drag.delta);
        let pitch = (i64::from(target.pitch) + delta) as u8;
        let (step, accidental) = target.staff_pitch.spelling(pitch);
        let written = target.staff_pitch.transposition.written_pitch(pitch);
        let head = target.head.translate(vec2(0.0, geometry.note_y(step, written) - target.head.center().y));
        (head, step, accidental, Color32::from_rgb(36, 85, 159), geometry.note_clef(written))
    }

    fn start_gesture(&mut self, session: &Session, origin: Pos2, targets: &ScoreSelectionTargets) {
        let selected = targets.heads.iter().rfind(|target| target.head.contains(origin) && self.notes.contains(&target.note));
        if let Some(&target) = selected {
            // Limit the common delta so an edge pitch cannot collapse intervals in the group.
            let (low, high) = self
                .notes
                .iter()
                .filter_map(|note| {
                    let (_, clip) = session.find_clip(note.clip)?;
                    let ClipContent::Midi { sequence } = &clip.content else { return None };
                    sequence.notes.get(note.index).map(|note| i64::from(note.pitch))
                })
                .fold((127, 0), |(low, high), pitch| (low.min(pitch), high.max(pitch)));
            self.pitch_drag = Some(StaffPitchDrag { origin, target, range: -low..=(127 - high), delta: 0 });
        } else {
            self.anchor = Some(origin);
        }
    }

    fn gesture(&mut self, ui: &egui::Ui, id: egui::Id, targets: ScoreSelectionTargets, session: &Session) -> (bool, i64) {
        let visible = targets.bounds.intersect(ui.clip_rect());
        if !self.enabled || !visible.is_positive() {
            self.anchor = None;
            self.pitch_drag = None;
            return (false, 0);
        }
        let response = ui.interact(visible, id, Sense::click_and_drag());
        if response.clicked_by(egui::PointerButton::Primary)
            && response
                .interact_pointer_pos()
                .is_some_and(|point| !targets.heads.iter().any(|target| target.head.contains(point) && self.notes.contains(&target.note)))
        {
            self.notes.clear();
        }
        if response.drag_started_by(egui::PointerButton::Primary) {
            if let Some(origin) = ui.input(|i| i.pointer.press_origin()) {
                self.start_gesture(session, origin, &targets);
            }
            response.request_focus();
        }
        if crate::framework::escape_pressed(ui.ctx()) {
            self.anchor = None;
            self.pitch_drag = None;
        }
        let stopped = response.drag_stopped_by(egui::PointerButton::Primary);
        if let Some(drag) = &mut self.pitch_drag {
            if let Some(point) = response.interact_pointer_pos() {
                let previous = drag.delta;
                drag.update(point);
                if previous != drag.delta {
                    ui.ctx().request_repaint();
                }
            }
            let delta = if stopped { self.pitch_drag.take().map_or(0, |drag| drag.delta) } else { 0 };
            return (false, delta);
        }
        if let (Some(anchor), Some(point)) = (self.anchor, response.interact_pointer_pos()) {
            let band = Rect::from_two_pos(anchor, point).intersect(visible);
            ui.painter().rect(
                band,
                0.0,
                Color32::from_rgba_unmultiplied(76, 123, 190, 40),
                Stroke::new(1.0, Color32::from_rgb(48, 91, 154)),
                egui::StrokeKind::Inside,
            );
            if stopped {
                self.notes = targets.heads.into_iter().filter_map(|target| band.intersects(target.head).then_some(target.note)).collect();
                self.anchor = None;
            }
        }
        (response.has_focus() && !self.notes.is_empty() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete)), 0)
    }
}

fn paint_secondary_score(
    ui: &mut egui::Ui,
    score: &SharedScore<'_>,
    part: &ScorePart<'_>,
    selection: &StaffSelection,
    targets: &mut ScoreSelectionTargets,
    straight_swing: bool,
) {
    let s = score.session;
    let title = part.clip.map_or_else(|| part.track.name.clone(), |clip| format!("{} — {}", part.track.name, clip.name));
    ui.label(egui::RichText::new(title).font(bold(13.0)));
    let (rect, staff) = ui.allocate_exact_size(vec2(score.width, score.height), Sense::hover());
    staff.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Canvas, true, score_staff_label(&part.track.name)));
    let clef = WrittenClef::for_track(s, part.track.id);
    let geometry = StaffGeometry { rect, clef, split: soundcraft_engine::score::grand_staff_split(s, part.track.id), scale: score.scale };
    targets.bounds = targets.bounds.union(rect);
    let painter = ui.painter_at(rect);
    paint_staff(&painter, &geometry, score.measures, s.bar_number_offset(), score.final_bar);
    paint_chord_annotations(&painter, &geometry, score.measures, s.bar_number_offset(), part.track.id, score.chords);
    paint_playback_cursor(&painter, &geometry, score.playback_tick);
    let Some(clip) = part.clip else {
        paint_rests(&painter, &geometry, score_rests(&[], score.measures));
        return;
    };
    let ClipContent::Midi { sequence } = &clip.content else { return };
    let base = s.tempo.samples_to_ticks(clip.start, s.sample_rate);
    let length = s.tempo.samples_to_ticks(clip.end(), s.sample_rate).saturating_sub(base).max(1);
    let offset = base.saturating_sub(score.base);
    let mode = OverlapNotation::for_track(s, part.track.id);
    let grid = WrittenRhythmGrid::for_track(s, part.track.id);
    let mut notes = engraved_notes(&sequence.notes, length, mode, grid, &s.tempo, base).into_owned();
    if straight_swing {
        straighten_swung_eighths(&mut notes);
    }
    paint_rests(&painter, &geometry, score_rests_at(&notes, score.measures, offset, length));
    let ties = score_clip_ties(ui, clip.id, &notes, length, offset, score, mode);
    let spelling = PartSpelling::new(&s.key_signatures, WrittenTransposition::for_track(s, part.track.id));
    paint_staff_ties(&painter, &geometry, score, &spelling, offset, &ties);
    for (index, note) in notes.iter().enumerate().filter(|(_, note)| (0..length).contains(&note.start)) {
        let at = s.tempo.tick_to_samples(base.saturating_add(note.start), s.sample_rate);
        let staff_pitch = spelling.at(at);
        let (step, alteration) = staff_pitch.spelling(note.pitch);
        let written = staff_pitch.transposition.written_pitch(note.pitch);
        let center = pos2(geometry.x(offset.saturating_add(note.start)), geometry.note_y(step, written));
        if painter.clip_rect().expand(12.0).contains(center) {
            let head = Rect::from_center_size(center, vec2(10.0, 7.5));
            let ink = Color32::from_rgb(20, 20, 24);
            let (head, step, alteration, ink, note_clef) = if selection.enabled && !clip.edit_locked {
                selection.display_note(
                    targets,
                    ScoreNoteTarget { note: NoteRef { clip: clip.id, index }, head, pitch: note.pitch, staff_pitch },
                    ink,
                    &geometry,
                )
            } else {
                (head, step, alteration, ink, geometry.note_clef(written))
            };
            paint_note(&painter, head, step, alteration, tied_head_length(&ties, note), ink, note_clef);
        }
    }
}

fn score_staff_label(track: &str) -> String {
    crate::localized_format!("Score staff for {track}", track = track)
}

fn written_transposition_control(ui: &mut egui::Ui, value: WrittenTransposition) -> WrittenTransposition {
    let text = crate::localization::text;
    let display = |value| {
        text(match value {
            WrittenTransposition::Concert => "Concert pitch",
            WrittenTransposition::BFlat => "B-flat instrument",
            WrittenTransposition::EFlat => "E-flat instrument",
            WrittenTransposition::F => "F instrument",
        })
    };
    let mut selected = value;
    egui::ComboBox::from_label(text("Written transposition"))
        .selected_text(display(value))
        .show_ui(ui, |ui| {
            for option in [WrittenTransposition::Concert, WrittenTransposition::BFlat, WrittenTransposition::EFlat, WrittenTransposition::F] {
                ui.selectable_value(&mut selected, option, display(option));
            }
        })
        .response
        .accessible_name(text("Written transposition"));
    selected
}

fn written_clef_control(ui: &mut egui::Ui, clef: WrittenClef) -> WrittenClef {
    let text = crate::localization::text;
    let display = |value| {
        text(match value {
            WrittenClef::Automatic => "Automatic clef",
            WrittenClef::Treble => "Treble clef",
            WrittenClef::Bass => "Bass clef",
        })
    };
    let label = text("Written clef");
    let mut selected = clef;
    egui::ComboBox::from_label(label)
        .selected_text(display(clef))
        .show_ui(ui, |ui| {
            for option in [WrittenClef::Automatic, WrittenClef::Treble, WrittenClef::Bass] {
                ui.selectable_value(&mut selected, option, display(option));
            }
        })
        .response
        .accessible_name(label);
    selected
}

pub(crate) fn written_grid_control(
    ui: &mut egui::Ui,
    label: &str,
    grid: Option<WrittenRhythmGrid>,
    inherited: Option<WrittenRhythmGrid>,
) -> Option<WrittenRhythmGrid> {
    let text = crate::localization::text;
    let display = |grid: WrittenRhythmGrid| text(grid.value().map_or("Source timing", NoteValue::label));
    let mut selected = grid;
    let current = grid.map_or_else(
        || crate::localized_format!("Follow Score Setup ({grid})", grid = display(inherited.unwrap_or_default())),
        |value| display(value).to_owned(),
    );
    egui::ComboBox::from_label(label)
        .selected_text(current)
        .show_ui(ui, |ui| {
            if inherited.is_some() {
                ui.selectable_value(&mut selected, None, text("Follow Score Setup"));
            }
            for option in WrittenRhythmGrid::ALL {
                ui.selectable_value(&mut selected, Some(option), display(option));
            }
        })
        .response
        .accessible_name(label);
    selected
}

/// Score view for a target MIDI clip with pencil entry and direct note editing.
pub fn show(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.ui.show_score;
    if !open {
        return;
    }
    let edit = &app.engine.session().edit;
    let default_height = if edit.selected_tracks.len() > 1 || edit.selected_clips.len() > 1 { 650.0 } else { 340.0 };
    let mut overlap_change = None;
    let mut transposition_change = None;
    let mut clef_change = None;
    let mut split_change = None;
    let mut grid_change = None;
    let mut final_bar_change = None;
    let mut chord_change = None;
    let mut note_change = None;
    let mut note_insert = None;
    let mut delete_notes = Vec::new();
    let mut transpose = None;
    let mut tool_change = None;
    let mut entry = app.ui.score_entry;
    let mut preview = None;
    let revision = app.engine.revision;
    let document = app.doc_epoch;
    let mut always_on_top = app.ui.score_always_on_top;
    let mut follow_edit = app.ui.score_follow_edit;
    let mut playback_scroll = app.ui.score_playback_scroll;
    let mut page_fit = app.ui.score_page_fit;
    let transport = app.engine.transport;
    let playing = transport.playing || transport.recording;
    // Preferences and command dialogs must remain available over any editing panel.
    let modal_open = app.ui.show_preferences || app.dialogs.open_name().is_some();
    let order = if always_on_top && !modal_open { egui::Order::Foreground } else { egui::Order::Middle };
    egui::Window::new(crate::localization::text("Score Editor"))
        .id(egui::Id::unique("Score Editor"))
        .open(&mut open)
        .order(order)
        .default_size(vec2(900.0, default_height))
        .show(ctx, |ui| {
            let text = crate::localization::text;
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut always_on_top, text("Keep Score Editor on top"));
                ui.checkbox(&mut follow_edit, text("Follow Edit window"));
                playback_scroll.control(ui);
            });
            let s = app.engine.session();
            let credits = ScoreEditorCredits::from_session(s);
            let setup = ScoreSetup::from_session(s);
            if credits.show_title && !setup.title.is_empty() {
                ui.label(egui::RichText::new(setup.title).font(bold(18.0)));
            }
            if credits.show_composer && !setup.composer.is_empty() {
                ui.label(egui::RichText::new(setup.composer).font(regular(13.0)));
            }
            let viewport_id = ui.scope_id().with(("score_playback_viewport", document));
            let viewport = ctx.data(|data| data.get_temp::<ScorePlaybackViewport>(viewport_id)).unwrap_or_default();
            let passage_id = ui.scope_id().with(("score_passage", document));
            let previous = ui.ctx().data(|data| data.get_temp::<ScorePassage>(passage_id));
            let passage = if follow_edit || previous.is_none() { ScorePassage::current(app) } else { previous.clone() };
            let Some(passage) = passage else {
                ui.ctx().data_mut(|data| data.remove::<ScorePassage>(passage_id));
                ui.label(text("Select a MIDI clip or MIDI track."));
                return;
            };
            // The Edit insertion can change automatically when the transport stops.
            let stopped = viewport.was_playing && !playing;
            let scroll_to_edit = !stopped && follow_edit && (!app.ui.score_follow_edit || previous.as_ref() != Some(&passage));
            let cid = passage.primary;
            let cursor = passage.cursor;
            let parts = passage.resolve_parts(s);
            ui.ctx().data_mut(|data| data.insert_temp(passage_id, passage));
            let Some(primary) = parts.iter().find(|part| part.clip.is_some_and(|clip| clip.id == cid)) else {
                ui.label(text("The held Score passage is unavailable."));
                return;
            };
            let tid = primary.track.id;
            let Some(clip) = primary.clip else { return };
            let ClipContent::Midi { sequence } = &clip.content else { return };
            let multi = parts.len() > 1;
            let hidden = score_part_visibility(ui, &parts, document);
            let selection_id = ui.scope_id().with(("score_note_selection", document));
            let mut selection = ui.ctx().data(|data| data.get_temp::<StaffSelection>(selection_id)).unwrap_or_default();
            let delete = selection.controls(ui, revision, &parts, &hidden);
            let track_name = s.track(tid).map_or("", |t| t.name.as_str());
            let title = format!("{track_name} — {}", clip.name);
            if !multi {
                ui.label(egui::RichText::new(&title).font(bold(13.0)));
            }
            let draft_id = ui.scope_id().with(("score_chord_draft", document));
            let mut draft = ui.ctx().data(|data| data.get_temp::<ChordDraft>(draft_id)).unwrap_or_default();
            draft.bar = draft.bar.max(1);
            ui.horizontal_wrapped(|ui| {
                let bar_label = ui.label(text("Bar"));
                ui.add(egui::DragValue::new(&mut draft.bar).range(1..=100_000)).labelled_by(bar_label.id).accessible_name(text("Bar"));
                let symbol_label = ui.label(text("Chord symbol"));
                ui.add(egui::TextEdit::singleline(&mut draft.symbol).desired_width(80.0))
                    .labelled_by(symbol_label.id)
                    .accessible_name(text("Chord symbol"));
                let fingering_label = ui.label(text("Fingering diagram"));
                ui.add(egui::TextEdit::singleline(&mut draft.fingering).desired_width(80.0))
                    .labelled_by(fingering_label.id)
                    .accessible_name(text("Fingering diagram"));
                if ui.button(text("Set chord annotation")).clicked() {
                    chord_change = Some((
                        tid,
                        draft.bar,
                        draft.symbol.clone(),
                        if draft.fingering.trim().is_empty() { None } else { Some(draft.fingering.clone()) },
                    ));
                }
            });
            ui.ctx().data_mut(|data| data.insert_temp(draft_id, draft));
            let base = s.tempo.samples_to_ticks(clip.start, s.sample_rate);
            let len_ticks = s.tempo.samples_to_ticks(clip.end(), s.sample_rate).saturating_sub(base).max(1);
            let overlap = OverlapNotation::for_track(s, tid);
            let mut selected = overlap;
            let label = |mode| {
                text(match mode {
                    OverlapNotation::Tie => "Keep durations with ties",
                    OverlapNotation::Truncate => "Truncate at next onset",
                })
            };
            egui::ComboBox::from_label(text("Overlapping notes")).selected_text(label(selected)).show_ui(ui, |ui| {
                for mode in [OverlapNotation::Tie, OverlapNotation::Truncate] {
                    ui.selectable_value(&mut selected, mode, label(mode));
                }
            });
            if selected != overlap {
                overlap_change = Some((tid, selected));
            }
            let default_grid = WrittenRhythmGrid::session_default(s);
            let track_grid = WrittenRhythmGrid::track_override(s, tid);
            let grid = track_grid.unwrap_or(default_grid);
            let mut notes = engraved_notes(&sequence.notes, len_ticks, selected, grid, &s.tempo, base).into_owned();
            if app.ui.score_straight_swing {
                straighten_swung_eighths(&mut notes);
            }
            let mut show_final_bar = s.edit.flag(EDITOR_FINAL_BAR);
            if ui.checkbox(&mut show_final_bar, text("Show final double bar")).changed() {
                final_bar_change = Some(show_final_bar);
            }
            let (span_start, full_length) = score_span(s, &parts, base, len_ticks);
            let final_end =
                if show_final_bar { last_written_measure_end(s, &parts, &hidden).map(|end| end.saturating_sub(span_start)) } else { None };
            let ended = final_end.unwrap_or(full_length);
            let span_length = ended.saturating_add(added_bar_ticks(&s.tempo, span_start.saturating_add(ended), app.ui.score_additional_bars));
            let all_measures = score_measures(&s.tempo, span_start, span_length);
            let page_count = all_measures.len().div_ceil(SCORE_BARS_PER_PAGE).max(1);
            let page = app.ui.score_page.min(page_count.saturating_sub(1));
            let page_start = page.saturating_mul(SCORE_BARS_PER_PAGE);
            let page_measures = all_measures.get(page_start..(page_start + SCORE_BARS_PER_PAGE).min(all_measures.len())).unwrap_or_default().to_vec();
            let page_tick = page_measures.first().map_or(0, |measure| measure.start);
            let page_end = page_measures.last().map_or(page_tick.saturating_add(1), |measure| measure.end);
            let page_length = page_end.saturating_sub(page_tick).max(1);
            let measures: Vec<ScoreMeasure> = page_measures
                .into_iter()
                .map(|measure| ScoreMeasure { start: measure.start - page_tick, end: measure.end - page_tick, ..measure })
                .collect();
            let offset = base.saturating_sub(span_start).saturating_sub(page_tick);
            let final_bar = measures.last().is_some_and(|measure| Some(measure.end.saturating_add(page_tick)) == final_end);
            ui.horizontal_wrapped(|ui| {
                let bars_label = ui.label(text("Additional empty bars"));
                let response = ui.add(egui::DragValue::new(&mut app.ui.score_additional_bars).range(0..=32));
                response.labelled_by(bars_label.id);
                ui.separator();
                if ui.add_enabled(page > 0, egui::Button::new("<")).on_hover_text(text("Previous score page")).clicked() {
                    app.ui.score_page = page.saturating_sub(1);
                }
                let page_label = ui.label(text("Score page"));
                let mut shown_page = page + 1;
                let page_response = ui.add(egui::DragValue::new(&mut shown_page).range(1..=page_count as u64)).labelled_by(page_label.id);
                if page_response.changed() {
                    app.ui.score_page = shown_page.saturating_sub(1).min(page_count.saturating_sub(1));
                }
                if ui.add_enabled(page + 1 < page_count, egui::Button::new(">")).on_hover_text(text("Next score page")).clicked() {
                    app.ui.score_page = (page + 1).min(page_count.saturating_sub(1));
                }
                ui.label(crate::localized_format!(
                    "Page {page} of {pages} · measures {first}–{last}",
                    page = page + 1,
                    pages = page_count,
                    first = measures.first().map_or(0, |measure| measure.bar + s.bar_number_offset()),
                    last = measures.last().map_or(0, |measure| measure.bar + s.bar_number_offset())
                ));
                ui.checkbox(&mut app.ui.score_straight_swing, text("Straighten swung eighths"));
                if app.ui.score_straight_swing {
                    ui.label(text("Swing display: straight"));
                }
                ui.separator();
                ui.label(text("Page fit"));
                ui.selectable_value(&mut page_fit, ScorePageFit::Free, text("Free"));
                ui.selectable_value(&mut page_fit, ScorePageFit::Width, text("Fit width"));
                ui.selectable_value(&mut page_fit, ScorePageFit::Height, text("Fit height"));
            });
            let transposition = WrittenTransposition::for_track(s, tid);
            let clef = WrittenClef::for_track(s, tid);
            let split = soundcraft_engine::score::grand_staff_split(s, tid);
            let (written, written_clef, display_grid) = ui
                .horizontal_wrapped(|ui| {
                    (
                        written_transposition_control(ui, transposition),
                        written_clef_control(ui, clef),
                        written_grid_control(ui, text("Score display grid"), track_grid, Some(default_grid)),
                    )
                })
                .inner;
            if clef == WrittenClef::Automatic {
                ui.menu_button(text("Grand Staff Split"), |ui| {
                    let mut pitch = split.unwrap_or(60);
                    let label = ui.label(text("First treble MIDI note"));
                    if ui.add(egui::DragValue::new(&mut pitch).range(0..=127)).labelled_by(label.id).changed() {
                        split_change = Some((tid, Some(pitch)));
                    }
                    if ui.add_enabled(split.is_none(), egui::Button::new(text("Set Split at Middle C"))).clicked() {
                        split_change = Some((tid, Some(60)));
                    }
                    if ui.add_enabled(split.is_some(), egui::Button::new(text("Restore Default Staff Split"))).clicked() {
                        split_change = Some((tid, None));
                    }
                });
            }
            if display_grid != track_grid {
                grid_change = Some((tid, display_grid.map_or("inherit", WrittenRhythmGrid::id)));
            }
            if written_clef != clef {
                clef_change = Some((tid, written_clef));
            }
            if written != transposition {
                transposition_change = Some((tid, written));
            }
            let spelling = PartSpelling::new(&s.key_signatures, transposition);
            let pencil = if clip.edit_locked || selection.enabled {
                false
            } else {
                let (pencil, next) = pencil_controls(ui, s.edit.tool, document, &mut entry);
                tool_change = next;
                pencil
            };
            let natural_width = (page_length as f32 * PX_PER_TICK + 120.0).max(1.0);
            let visible_parts = parts.iter().filter(|part| !hidden.contains(&part.track.id)).count().max(1) as f32;
            let natural_height = (visible_parts * 230.0 + 20.0).max(1.0);
            let available_height = if multi { 520.0 } else { ui.available_height().max(230.0) };
            let scale = match page_fit {
                ScorePageFit::Free => 1.0,
                ScorePageFit::Width => ui.available_width() / natural_width,
                ScorePageFit::Height => available_height / natural_height,
            }
            .clamp(0.25, 4.0);
            let width = if page_fit == ScorePageFit::Free { natural_width.max(ui.available_width()) } else { natural_width * scale };
            let height = 230.0 * scale;
            let local_playback_tick =
                s.tempo.samples_to_ticks(transport.position, s.sample_rate).saturating_sub(span_start).saturating_sub(page_tick);
            let playback_in_score = (0..=span_length).contains(&local_playback_tick);
            let playback_tick = (playing && playback_in_score).then_some(local_playback_tick);
            let chords = soundcraft_engine::score_annotation::annotations(s);
            let shared = SharedScore {
                session: s,
                document,
                revision,
                base: span_start.saturating_add(page_tick),
                width,
                height,
                scale,
                measures: &measures,
                chords: &chords,
                final_bar,
                playback_tick,
            };
            let mut scroll = if multi { egui::ScrollArea::both().max_height(520.0) } else { egui::ScrollArea::horizontal() };
            let playback_offset = if playback_in_score { viewport.follow(playback_scroll, playing, local_playback_tick) } else { None };
            let edit_offset = scroll_to_edit.then(|| {
                let cursor_tick = s.tempo.samples_to_ticks(cursor, s.sample_rate);
                cursor_tick.saturating_sub(span_start) as f32 * PX_PER_TICK
            });
            if let Some(offset) = playback_offset.or(edit_offset) {
                scroll = scroll.horizontal_scroll_offset(offset.clamp(0.0, (width - ui.available_width()).max(0.0)));
            }
            let result = scroll.show(ui, |ui| {
                let mut targets = ScoreSelectionTargets::default();
                for part in parts.iter().filter(|part| !hidden.contains(&part.track.id)) {
                    if part.track.id != tid {
                        paint_secondary_score(ui, &shared, part, &selection, &mut targets, app.ui.score_straight_swing);
                        continue;
                    }
                    if multi {
                        ui.label(egui::RichText::new(&title).font(bold(13.0)));
                    }
                    let sense = if pencil { Sense::click() } else { Sense::hover() };
                    let (r, staff) = ui.allocate_exact_size(vec2(width, height), sense);
                    targets.bounds = targets.bounds.union(r);
                    let label = if multi { score_staff_label(track_name) } else { text("Score staff").into() };
                    staff.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Canvas, true, &label));
                    let p = ui.painter_at(r);
                    let geometry = StaffGeometry { rect: r, clef, split, scale };
                    let ink = Color32::from_rgb(20, 20, 24);
                    let left = geometry.x(offset);
                    paint_staff(&p, &geometry, &measures, s.bar_number_offset(), final_bar);
                    paint_chord_annotations(&p, &geometry, &measures, s.bar_number_offset(), tid, &chords);
                    paint_playback_cursor(&p, &geometry, playback_tick);
                    paint_rests(&p, &geometry, score_rests_at(&notes, &measures, offset, len_ticks));
                    let ties = score_clip_ties(ui, cid, &notes, len_ticks, offset, &shared, selected);
                    paint_staff_ties(&p, &geometry, &shared, &spelling, offset, &ties);
                    // Notes.
                    for (index, n) in notes.iter().enumerate().filter(|(_, n)| n.start >= page_tick && n.start < page_end) {
                        let x = left + (n.start - page_tick) as f32 * PX_PER_TICK;
                        let pitch_for = |start: i64| {
                            let onset = s.tempo.tick_to_samples(base.saturating_add(start), s.sample_rate);
                            spelling.at(onset)
                        };
                        let staff_pitch = pitch_for(n.start);
                        let make_head = |x, step, written| Rect::from_center_size(pos2(x, geometry.note_y(step, written)), vec2(10.0, 7.5));
                        let original_written = staff_pitch.transposition.written_pitch(n.pitch);
                        let mut display_pitch = original_written;
                        let (mut step, mut alteration) = staff_pitch.spelling(n.pitch);
                        let mut head = make_head(x, step, display_pitch);
                        let mut shown_length = tied_head_length(&ties, n);
                        let editable = !clip.edit_locked && (0..len_ticks).contains(&n.start);
                        if !selection.enabled && !pencil && editable {
                            let id = ui.scope_id().with(("score_note", document, cid.0, index));
                            let original = sequence.notes[index];
                            let (start, move_to) = note_time_handle(ui, id.with("onset"), head, revision, original, len_ticks, NoteTimeEdit::Onset);
                            let (length, trim_to) =
                                note_time_handle(ui, id.with("duration"), head, revision, original, len_ticks, NoteTimeEdit::Duration);
                            if start.is_some() || length.is_some() {
                                let proposed = Note { start: start.unwrap_or(original.start), length: length.unwrap_or(original.length), ..original };
                                let written = grid.display_note(&s.tempo, base, len_ticks, proposed);
                                (step, alteration) = pitch_for(written.start).spelling(written.pitch);
                                head = make_head(left + written.start as f32 * PX_PER_TICK, step, display_pitch);
                                if length.is_some() || grid != WrittenRhythmGrid::Source {
                                    shown_length = written.length;
                                }
                            }
                            let edit = move_to.map(NoteEdit::Onset).or(trim_to.map(NoteEdit::Duration));
                            // The center handle changes only pitch. The two edges remain time controls.
                            let original_pitch = pitch_for(n.start);
                            let pitch = pitch_handle(
                                ui,
                                id.with("pitch"),
                                make_head(x, original_pitch.spelling(n.pitch).0, original_written),
                                revision,
                                original,
                                original_pitch,
                            );
                            if let Some(pitch) = pitch.pitch {
                                (step, alteration) = original_pitch.spelling(pitch);
                                display_pitch = original_pitch.transposition.written_pitch(pitch);
                                head = make_head(x, step, display_pitch);
                            }
                            if entry.audition
                                && let Some(pitch) = pitch.changed
                            {
                                preview = Some((tid, pitch, original.velocity));
                            }
                            if let Some(edit) = edit.or(pitch.commit.map(NoteEdit::Pitch)) {
                                note_change = Some((cid, index, edit));
                            }
                        }
                        let (head, step, alteration, ink, note_clef) = if selection.enabled && editable {
                            selection.display_note(
                                &mut targets,
                                ScoreNoteTarget { note: NoteRef { clip: cid, index }, head, pitch: n.pitch, staff_pitch },
                                ink,
                                &geometry,
                            )
                        } else {
                            (head, step, alteration, ink, geometry.note_clef(display_pitch))
                        };
                        paint_note(&p, head, step, alteration, shown_length, ink, note_clef);
                    }
                    if pencil
                        && let Some(point) = staff.interact_pointer_pos().or(staff.hover_pos())
                        && r.contains(point)
                        && (!final_bar || point.x < geometry.x(page_length) - 8.0)
                        && let Some(note) = pencil_note(point - pos2(left, geometry.pencil_origin(point.y)), base, len_ticks, s, &spelling, entry)
                        && !sequence.notes.iter().any(|n| n.start == note.start && n.pitch == note.pitch)
                    {
                        let written = grid.display_note(&s.tempo, base, len_ticks, note);
                        let onset = s.tempo.tick_to_samples(base.saturating_add(written.start), s.sample_rate);
                        let (step, alteration) = spelling.at(onset).spelling(written.pitch);
                        let written_pitch = spelling.at(onset).transposition.written_pitch(written.pitch);
                        let head = Rect::from_center_size(
                            pos2(left + written.start as f32 * PX_PER_TICK, geometry.note_y(step, written_pitch)),
                            vec2(10.0, 7.5),
                        );
                        paint_note(&p, head, step, alteration, written.length, Color32::from_rgb(80, 115, 175), geometry.note_clef(written_pitch));
                        if staff.clicked_by(egui::PointerButton::Primary) {
                            note_insert = Some((tid, cid, note));
                        }
                    }
                }
                selection.gesture(ui, selection_id.with("marquee"), targets, s)
            });
            ctx.data_mut(|data| {
                data.insert_temp(
                    viewport_id,
                    ScorePlaybackViewport { was_playing: playing, left: result.state.clamped_offset().x, width: result.inner_rect.width() },
                );
            });
            let (keyboard_delete, pitch_delta) = result.inner;
            if delete || keyboard_delete {
                delete_notes = std::mem::take(&mut selection.notes);
            } else if pitch_delta != 0 {
                transpose = Some((selection_id, pitch_delta, selection.notes.clone()));
            }
            if selection.enabled {
                ui.label(
                    egui::RichText::new(text("Drag across the staves to select notes. Drag a selected notehead vertically to transpose.")).small(),
                );
            } else if !clip.edit_locked && !hidden.contains(&tid) {
                let instruction = if pencil {
                    "Click the staff to add a note."
                } else {
                    "Drag a notehead to change pitch. Drag its left edge to move it or its right edge to trim it."
                };
                ui.label(egui::RichText::new(text(instruction)).small());
            }
            ui.ctx().data_mut(|data| data.insert_temp(selection_id, selection));
        });
    app.ui.show_score = open;
    app.ui.score_always_on_top = always_on_top;
    app.ui.score_follow_edit = follow_edit;
    app.ui.score_page_fit = page_fit;
    app.ui.score_playback_scroll = playback_scroll;
    if app.ui.score_entry.audition && (!entry.audition || !open) {
        score_audition(app, ctx, None);
    }
    app.ui.score_entry = entry;
    if !delete_notes.is_empty() && open && app.run("midi.note_delete", serde_json::json!({"parts": selected_parts(&delete_notes)})).is_ok() {
        app.midi.selected.retain(|note| !delete_notes.iter().any(|deleted| deleted.clip == note.clip));
    }
    if open
        && let Some((id, delta, notes)) = transpose
        && let Ok(result) = app.run("midi.notes_move", serde_json::json!({"parts": selected_parts(&notes), "semitones": delta}))
    {
        app.midi.selected.retain(|note| !notes.iter().any(|moved| moved.clip == note.clip));
        ctx.data_mut(|data| {
            if let Some(mut selection) = data.get_temp::<StaffSelection>(id) {
                selection.revision = app.engine.revision;
                selection.notes = note_refs_from_parts(&result);
                data.insert_temp(id, selection);
            }
        });
    }
    if let Some((track, value)) = grid_change {
        let _ = app.run("file.score_display_grid", serde_json::json!({"track": track.0, "grid": value}));
    }
    if let Some((track, value)) = clef_change {
        let _ = app.run("file.score_clef", serde_json::json!({"track": track.0, "clef": value.id()}));
    }
    if let Some((track, value)) = split_change {
        let _ = app.run("file.score_staff_split", serde_json::json!({"track": track, "split": value}));
    }
    if let Some((track, value)) = transposition_change {
        let _ = app.run("file.score_transposition", serde_json::json!({"track": track.0, "transposition": value.id()}));
    }
    if let Some(show) = final_bar_change {
        let _ = app.run("file.score_final_bar", serde_json::json!({"show": show}));
    }
    if let Some((track, bar, symbol, fingering)) = chord_change {
        let _ = app.run("score.chord", serde_json::json!({"track": track, "bar": bar, "symbol": symbol, "fingering": fingering}));
    }
    if let Some(tool) = tool_change {
        let _ = app.run("edit.tool", serde_json::json!({"tool": tool.id()}));
    }
    if let Some((track, clip, note)) = note_insert
        && app
            .run(
                "midi.note_add",
                serde_json::json!({
                    "clip": clip.0, "start_ticks": note.start, "length_ticks": note.length, "pitch": note.pitch, "velocity": note.velocity
                }),
            )
            .is_ok()
    {
        if app.midi.clip == Some(clip) {
            app.midi.selected.clear();
        }
        if entry.audition {
            preview = Some((track, note.pitch, note.velocity));
        }
    }
    if let Some((clip, index, edit)) = note_change {
        apply_note_edit(app, clip, index, edit);
    }
    if preview.is_some() && entry.audition && open {
        score_audition(app, ctx, preview);
    }
    if let Some((track, mode)) = overlap_change {
        let _ = app.run("file.score_overlap", serde_json::json!({"track": track.0, "mode": mode.id()}));
    }
}

fn apply_note_edit(app: &mut SoundApp, clip: ClipId, index: usize, edit: NoteEdit) {
    let (field, value) = match edit {
        NoteEdit::Onset(ticks) => ("start_ticks", ticks),
        NoteEdit::Duration(ticks) => ("length_ticks", ticks),
        NoteEdit::Pitch(pitch) => ("pitch", i64::from(pitch)),
    };
    let mut params = serde_json::json!({"clip": clip.0, "index": index});
    params[field] = value.into();
    if let Ok(result) = app.run("midi.note_edit", params)
        && app.midi.clip == Some(clip)
        && result["index"].as_u64() != Some(index as u64)
    {
        app.midi.selected.clear();
    }
}

fn score_audition(app: &SoundApp, _ctx: &egui::Context, note: Option<(TrackId, u8, u8)>) {
    if note.is_some() && (app.engine.transport.playing || app.engine.transport.recording) {
        return;
    }
    #[cfg(test)]
    _ctx.data_mut(|data| {
        let id = egui::Id::unique("score audition test events");
        let events = data.get_temp_mut_or_default::<Vec<Option<(TrackId, u8, u8)>>>(id);
        events.push(note);
    });
    if let Some(player) = &app.player {
        if let Some((track, pitch, velocity)) = note {
            player.audition_note(track, pitch, velocity);
        } else {
            player.stop_note_audition();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Note, ScoreRest, TICKS_PER_QUARTER, TempoMap, score_measures, score_rests, straighten_swung_eighths};

    fn setup_score_test(ctx: &egui::Context) {
        crate::framework::install_headless(ctx);
        crate::fonts::install(ctx, false);
    }

    #[test]
    fn dragging_score_note_duration_updates_the_midi_note_and_playback_once() {
        use egui::{Event, Modifiers, PointerButton, vec2};
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_engine::Engine;
        use soundcraft_model::{ChannelFormat, Clip, ClipContent, Insert, Session, TrackKind};
        use soundcraft_time::Range;

        let mut session = Session::default();
        let track = session.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Lead"));
        let cid = session.new_clip_id();
        let original = Note { start: 480, length: 960, pitch: 64, velocity: 91, release_velocity: 64, muted: false, channel: 0 };
        let sequence = soundcraft_midi::Sequence { notes: vec![original], ..Default::default() };
        let lead = session.track_mut(track).unwrap();
        let mut instrument = Insert::new("subtractive_synth");
        instrument.params.insert("amp_release".into(), 20.0);
        lead.instrument = Some(instrument);
        lead.playlist_mut().unwrap().clips.push(Clip::midi(cid, "Phrase", 0, 72_000, sequence));
        session.edit.selected_clips.push(cid);
        let mut app = crate::SoundApp::new(Engine::new(session), None, crate::Services::default());
        app.ui.show_score = true;
        let mut harness = Harness::builder()
            .with_context_setup(setup_score_test)
            .with_size(vec2(1200.0, 800.0))
            .build_ui_state(|ui, app| super::show(app, ui.ctx()), app);
        harness.run_steps(3);

        let read_note = |app: &crate::SoundApp| {
            let (_, clip) = app.engine.session().find_clip(cid).unwrap();
            let ClipContent::Midi { sequence } = &clip.content else { panic!("expected a MIDI clip") };
            sequence.notes[0]
        };
        let peak_in_later_sustain = |app: &crate::SoundApp| {
            let out = soundcraft_mix::render_range(app.engine.session(), Range::new(0, 48_000), 480);
            out[0][32_000..34_000].iter().fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
        };
        let drag = |h: &mut Harness<'_, crate::SoundApp>, ticks, previous: Note| {
            let from = h.get_by_label("Trim note duration").rect().center();
            let to = from + vec2(ticks as f32 * super::PX_PER_TICK, 0.0);
            let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            h.event(Event::PointerMoved(from));
            h.run_steps(1);
            h.event(button(from, true));
            h.run_steps(1);
            h.event(Event::PointerMoved(to));
            h.run_steps(1);
            assert_eq!(read_note(h.state()), previous);
            h.event(button(to, false));
            h.run_steps(1);
        };

        drag(&mut harness, -480, original);
        let shorter = Note { length: 480, ..original };
        assert_eq!(read_note(harness.state()), shorter);
        assert!(peak_in_later_sustain(harness.state()) < 1e-4);
        drag(&mut harness, 960, shorter);
        assert_eq!(read_note(harness.state()), Note { length: 1440, ..original });
        assert!(peak_in_later_sustain(harness.state()) > 0.01);
        assert!(harness.state_mut().engine.undo());
        assert_eq!(read_note(harness.state()), shorter);
        assert!(harness.state_mut().engine.undo());
        assert_eq!(read_note(harness.state()), original);
        assert!(!harness.state().engine.can_undo());
    }

    fn glyph_fixture(
        notes: Vec<Note>,
        keys: Vec<(super::Samples, String)>,
        length: super::Samples,
    ) -> egui_kittest::Harness<'static, crate::SoundApp> {
        use soundcraft_engine::Engine;
        use soundcraft_model::{ChannelFormat, Clip, Session, TrackKind};
        let mut s = Session { key_signatures: keys, ..Session::default() };
        let track = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Part"));
        let clip = s.new_clip_id();
        let sequence = soundcraft_midi::Sequence { notes, ..Default::default() };
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::midi(clip, "Phrase", 0, length, sequence));
        s.edit.selected_clips.push(clip);
        let mut app = crate::SoundApp::new(Engine::new(s), None, crate::Services::default());
        app.ui.show_score = true;
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(setup_score_test)
            .with_size(egui::vec2(1200.0, 800.0))
            .build_ui_state(|ui, app| super::show(app, ui.ctx()), app);
        harness.run_steps(3);
        harness
    }

    fn fit_fixture(fit: super::ScorePageFit) -> egui_kittest::Harness<'static, crate::SoundApp> {
        use soundcraft_engine::Engine;
        use soundcraft_model::{ChannelFormat, Clip, Session, TrackKind};
        let mut s = Session::default();
        let track = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Part"));
        let clip = s.new_clip_id();
        let sequence = soundcraft_midi::Sequence { notes: vec![glyph_note(0, 960, 60)], ..Default::default() };
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::midi(clip, "Phrase", 0, 12_000, sequence));
        s.edit.selected_clips.push(clip);
        let mut app = crate::SoundApp::new(Engine::new(s), None, crate::Services::default());
        app.ui.show_score = true;
        app.ui.score_page_fit = fit;
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(setup_score_test)
            .with_size(egui::vec2(1200.0, 800.0))
            .build_ui_state(|ui, app| super::show(app, ui.ctx()), app);
        harness.run_steps(3);
        harness
    }

    #[test]
    fn score_page_fit_keeps_the_intended_dimension_inside_the_viewport() {
        use egui_kittest::kittest::Queryable;
        let width = fit_fixture(super::ScorePageFit::Width);
        let width_rect = width.get_by_label("Score staff").rect();
        let height = fit_fixture(super::ScorePageFit::Height);
        let height_rect = height.get_by_label("Score staff").rect();
        assert!(width_rect.width() <= 1200.0 + 1.0, "fit width stays inside the viewport: {width_rect:?}");
        assert!(height_rect.height() <= 800.0 + 1.0, "fit height stays inside the viewport: {height_rect:?}");
        let ratio = |rect: egui::Rect| rect.width() / rect.height();
        assert!((ratio(width_rect) - ratio(height_rect)).abs() < 0.05, "aspect ratio stays constant");
    }

    fn glyph_note(start: i64, length: i64, pitch: u8) -> Note {
        Note { pitch, start, length, velocity: 90, release_velocity: 64, muted: false, channel: 0 }
    }

    #[test]
    fn score_canvas_paints_flat_and_sharp_glyphs_from_the_active_key() {
        use egui::{Rect, Shape, pos2, vec2};
        use egui_kittest::kittest::Queryable;
        let notes = vec![glyph_note(0, 480, 70), glyph_note(1920, 480, 70)];
        let h = glyph_fixture(notes, vec![(0, "F major".into()), (48_000, "B major".into())], 96_000);
        let staff = h.get_by_label("Score staff").rect();
        let left = staff.left() + 70.0;
        let c4 = staff.top() + 115.0;
        let b_flat = pos2(left, c4 - 6.0 * super::STEP);
        let a_sharp = pos2(left + 1920.0 * super::PX_PER_TICK, c4 - 5.0 * super::STEP);
        let shapes = &h.output().shapes;
        for head in [b_flat, a_sharp] {
            assert!(shapes.iter().any(|draw| matches!(&draw.shape, Shape::Ellipse(ellipse) if ellipse.center.distance(head) < 0.2)));
        }

        let flat = Rect::from_center_size(b_flat - vec2(10.0, 0.0), vec2(10.0, 16.0));
        assert!(
            shapes
                .iter()
                .any(|draw| matches!(&draw.shape, Shape::Path(path) if !path.points.is_empty() && path.points.iter().all(|&p| flat.contains(p))))
        );
        let sharp = Rect::from_center_size(a_sharp - vec2(12.0, 0.0), vec2(11.0, 12.0));
        let sharp_strokes = shapes
            .iter()
            .filter(|draw| matches!(&draw.shape, Shape::LineSegment { points, .. } if points.iter().all(|&p| sharp.contains(p))))
            .count();
        assert_eq!(sharp_strokes, 4);
        assert!(
            h.state().engine.session().tracks[0].clips()[0].content
                == soundcraft_model::ClipContent::Midi {
                    sequence: soundcraft_midi::Sequence { notes: vec![glyph_note(0, 480, 70), glyph_note(1920, 480, 70)], ..Default::default() }
                }
        );
    }

    #[test]
    fn score_canvas_paints_a_quarter_rest_and_a_silent_measure() {
        use egui::{Color32, Shape, pos2};
        use egui_kittest::kittest::Queryable;
        let h = glyph_fixture(vec![glyph_note(960, 960, 60)], Vec::new(), 192_000);
        let r = h.get_by_label("Score staff").rect();
        let x = r.left() + 70.0;
        let y = r.top() + 115.0 - 6.0 * super::STEP;
        let quarter = pos2(x - 2.0, y - 9.0);
        let whole = pos2(x + 5760.0 * super::PX_PER_TICK, y - 10.0);
        let shapes = &h.output().shapes;
        assert!(shapes.iter().any(|draw| matches!(&draw.shape, Shape::Path(path) if path.points.first().is_some_and(|p| p.distance(quarter) < 0.2))));
        assert!(shapes.iter().any(|draw| matches!(&draw.shape, Shape::Rect(rest) if rest.rect.center().distance(whole) < 0.2
            && (rest.rect.width() - 10.0).abs() < 0.2 && (rest.rect.height() - 4.0).abs() < 0.2 && rest.fill == Color32::from_rgb(20, 20, 24))));
        assert!(!h.state().engine.can_undo());
    }

    #[test]
    fn canvas_paints_an_overlap_tie_only_when_the_part_keeps_durations() {
        use egui::{Shape, vec2};
        use egui_kittest::{Harness, kittest::Queryable};
        use serde_json::json;
        use soundcraft_engine::Engine;
        use soundcraft_model::{ChannelFormat, Clip, Session, TrackKind};

        let mut session = Session::default();
        let track = session.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Lead"));
        let cid = session.new_clip_id();
        let make_note = |pitch, start, length| Note { pitch, start, length, velocity: 90, release_velocity: 64, muted: false, channel: 0 };
        let notes = vec![make_note(60, 0, 1920), make_note(64, 960, 960)];
        let sequence = soundcraft_midi::Sequence { notes, ..Default::default() };
        session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::midi(cid, "Overlap", 0, 96_000, sequence));
        session.edit.selected_clips.push(cid);
        let mut app = crate::SoundApp::new(Engine::new(session), None, crate::Services::default());
        app.ui.show_score = true;
        let mut harness = Harness::builder()
            .with_context_setup(setup_score_test)
            .with_size(vec2(1200.0, 800.0))
            .build_ui_state(|ui, app| super::show(app, ui.ctx()), app);
        harness.run_steps(3);
        let shape_span = |h: &Harness<'_, crate::SoundApp>| {
            let staff = h.get_by_label("Score staff").rect();
            h.output()
                .shapes
                .iter()
                .filter_map(|draw| match &draw.shape {
                    Shape::QuadraticBezier(arc) if staff.contains(arc.points[0]) && staff.contains(arc.points[2]) => {
                        Some(arc.points[2].x - arc.points[0].x)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let strokes = shape_span(&harness);
        assert_eq!(strokes.len(), 1);
        assert!((strokes[0] - (960.0 * super::PX_PER_TICK - 8.0)).abs() < 0.1);
        let before = harness.state_mut().run("midi.notes", json!({"clip": cid.0})).unwrap();

        harness.state_mut().run("file.score_overlap", json!({"track": track.0, "mode": "truncate"})).unwrap();
        harness.run_steps(2);
        assert!(shape_span(&harness).is_empty());
        assert_eq!(harness.state_mut().run("midi.notes", json!({"clip": cid.0})).unwrap(), before);
    }

    #[test]
    fn score_follow_setup_keeps_explicit_source_timing_separate() {
        use egui::{Shape, vec2};
        use egui_kittest::{Harness, kittest::Queryable};
        use serde_json::json;
        use soundcraft_engine::Engine;
        use soundcraft_model::{ChannelFormat, Clip, Session, TrackKind};

        let mut s = Session::default();
        let mut parts = Vec::new();
        let note = glyph_note(620, 480, 60);
        for name in ["Lead", "Counterline", "Solo"] {
            let track = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some(name));
            let id = s.new_clip_id();
            let sequence = soundcraft_midi::Sequence { notes: vec![note], ..Default::default() };
            s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::midi(id, "Passage", 0, 96_000, sequence));
            s.edit.selected_tracks.push(track);
            parts.push((track, id));
        }
        s.edit.selected_clips.push(parts[0].1);
        let mut app = crate::SoundApp::new(Engine::new(s), None, crate::Services::default());
        app.run("file.score_setup", json!({"display_grid": "1/8"})).unwrap();
        app.run("file.score_display_grid", json!({"track": parts[2].0, "grid": "source"})).unwrap();
        app.ui.show_score = true;
        let mut h = Harness::builder()
            .with_context_setup(setup_score_test)
            .with_size(vec2(1280.0, 1000.0))
            .build_ui_state(|ui, app| super::show(app, ui.ctx()), app);
        h.run_steps(3);
        let position = |h: &Harness<'_, crate::SoundApp>, label: &str| {
            let staff = h.get_by_label(label).rect();
            let x = h
                .output()
                .shapes
                .iter()
                .find_map(|draw| match &draw.shape {
                    Shape::Ellipse(ellipse) if staff.contains(ellipse.center) => Some(ellipse.center.x),
                    _ => None,
                })
                .unwrap();
            ((x - staff.left() - 70.0) / super::PX_PER_TICK).round() as i64
        };
        let [lead, counterline, solo] = ["Score staff for Lead", "Score staff for Counterline", "Score staff for Solo"];
        assert_eq!([position(&h, lead), position(&h, counterline)], [480, 480]);
        h.state_mut().run("file.score_setup", json!({"display_grid": "1/4"})).unwrap();
        h.run_steps(2);
        assert_eq!([position(&h, lead), position(&h, counterline)], [960, 960]);

        h.get_by_label("Show Counterline staff").click();
        h.run_steps(2);
        assert_eq!(position(&h, solo), 620);
        h.state_mut().run("edit.select", json!({"clips": [parts[2].1, parts[0].1, parts[1].1]})).unwrap();
        h.run_steps(2);
        h.get_by_label("Score display grid").click();
        h.run_steps(2);
        h.get_by_label("Follow Score Setup").click();
        h.run_steps(2);
        assert_eq!(position(&h, solo), 960);
    }

    #[test]
    fn score_display_grid_moves_only_the_chosen_parts_written_note() {
        use egui::{Shape, vec2};
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_engine::Engine;
        use soundcraft_model::{ChannelFormat, Clip, Session, TrackKind};

        let original = glyph_note(620, 480, 60);
        let mut s = Session::default();
        let mut clips = Vec::new();
        for name in ["Lead", "Counterline"] {
            let track = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some(name));
            let id = s.new_clip_id();
            let sequence = soundcraft_midi::Sequence { notes: vec![original], ..Default::default() };
            s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::midi(id, "Passage", 0, 96_000, sequence));
            s.edit.selected_tracks.push(track);
            clips.push(id);
        }
        s.edit.selected_clips.push(clips[0]);
        let mut app = crate::SoundApp::new(Engine::new(s), None, crate::Services::default());
        app.ui.show_score = true;
        let mut h = Harness::builder()
            .with_context_setup(setup_score_test)
            .with_size(vec2(1280.0, 1000.0))
            .build_ui_state(|ui, app| super::show(app, ui.ctx()), app);
        h.run_steps(3);

        let position = |h: &Harness<'_, crate::SoundApp>, label| {
            let staff = h.get_by_label(label).rect();
            let x = h
                .output()
                .shapes
                .iter()
                .find_map(|draw| match &draw.shape {
                    Shape::Ellipse(ellipse) if staff.contains(ellipse.center) => Some(ellipse.center.x),
                    _ => None,
                })
                .unwrap();
            (x - staff.left() - 70.0) / super::PX_PER_TICK
        };
        let lead = "Score staff for Lead";
        let other = "Score staff for Counterline";
        assert!((position(&h, lead) - 620.0).abs() < 0.1);
        assert!((position(&h, other) - 620.0).abs() < 0.1);
        h.get_by_label("Score display grid").click();
        h.run_steps(2);
        h.get_by_label("1/4 note").click();
        h.run_steps(2);
        assert!((position(&h, lead) - 960.0).abs() < 0.1);
        assert!((position(&h, other) - 620.0).abs() < 0.1);

        for id in clips {
            let (_, clip) = h.state().engine.session().find_clip(id).unwrap();
            let soundcraft_model::ClipContent::Midi { sequence } = &clip.content else { panic!("expected a MIDI clip") };
            assert_eq!(sequence.notes, [original]);
        }
        h.get_by_label("Score display grid").click();
        h.run_steps(2);
        h.get_by_label("Source timing").click();
        h.run_steps(2);
        assert!((position(&h, lead) - 620.0).abs() < 0.1);
        assert!((position(&h, other) - 620.0).abs() < 0.1);
    }

    #[test]
    fn grand_staff_split_moves_the_rendered_head_between_staves_without_changing_playback() {
        use egui_kittest::{Harness, kittest::Queryable};
        use serde_json::json;
        use soundcraft_model::{ChannelFormat, Clip, Session, TrackKind};

        let mut s = Session::default();
        let track = s.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Borderline"));
        let clip = s.new_clip_id();
        let middle_c = glyph_note(960, 480, 60);
        let sequence = soundcraft_midi::Sequence { notes: vec![middle_c], ..Default::default() };
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::midi(clip, "Borderline", 0, 96_000, sequence));
        s.edit.selected_tracks.push(track);
        s.edit.selected_clips.push(clip);
        let mut app = crate::SoundApp::new(soundcraft_engine::Engine::new(s), None, crate::Services::default());
        app.run("mix.instrument", json!({"track":track.0,"plugin":"subtractive_synth"})).unwrap();
        let range = soundcraft_time::Range::new(0, 48_000);
        let before = soundcraft_mix::render_range(app.engine.session(), range, 256);
        assert!(before.iter().flatten().any(|sample| sample.abs() > 0.0001), "the fixture plays the instrument");
        let tracks = app.engine.session().tracks.clone();
        app.ui.show_score = true;
        let mut h = Harness::builder()
            .with_context_setup(setup_score_test)
            .with_size(egui::vec2(1280.0, 1000.0))
            .build_ui_state(|ui, app| super::show(app, ui.ctx()), app);
        h.run_steps(3);
        h.get_by_label("Grand Staff Split").click();
        h.run_steps(2);
        h.get_by_label("Set Split at Middle C").click();
        h.run_steps(3);
        assert_eq!(soundcraft_engine::score::grand_staff_split(h.state().engine.session(), track), Some(60));
        let head = |h: &Harness<'_, crate::SoundApp>| {
            let staff = h.get_by_label("Score staff").rect();
            let x = staff.left() + 70.0 + 960.0 * super::PX_PER_TICK;
            h.output()
                .shapes
                .iter()
                .find_map(|draw| match &draw.shape {
                    egui::Shape::Ellipse(ellipse) if (ellipse.center.x - x).abs() < 0.2 && staff.contains(ellipse.center) => {
                        Some(ellipse.center.y - staff.top())
                    }
                    _ => None,
                })
                .expect("middle-C note head in the rendered staff")
        };
        let treble = head(&h);
        h.state_mut().run("file.score_staff_split", json!({"track":track.0,"split":61})).unwrap();
        h.run_steps(3);
        let bass = head(&h);
        assert!(treble < 115.0 && bass > 115.0, "the threshold moves middle C across staves: {treble}, {bass}");
        let session = h.state().engine.session();
        assert_eq!(session.tracks, tracks, "the authored MIDI pitch and instrument are unchanged");
        assert_eq!(soundcraft_mix::render_range(session, range, 256), before);
        let reopened = Session::from_json(&session.to_json().unwrap()).unwrap();
        assert_eq!(soundcraft_engine::score::grand_staff_split(&reopened, track), Some(61));
    }

    #[test]
    fn score_paints_each_parts_chosen_clef_without_transposing_notes() {
        use egui::{Shape, vec2};
        use egui_kittest::{Harness, kittest::Queryable};
        use serde_json::json;
        use soundcraft_engine::Engine;
        use soundcraft_model::{ChannelFormat, Clip, Session, TrackKind};

        let mut s = Session::default();
        let mut clips = Vec::new();
        let note = glyph_note(960, 480, 60);
        for name in ["Upper", "Lower"] {
            let track = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some(name));
            let id = s.new_clip_id();
            let sequence = soundcraft_midi::Sequence { notes: vec![note], ..Default::default() };
            s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::midi(id, "Unison", 0, 96_000, sequence));
            s.edit.selected_tracks.push(track);
            clips.push(id);
        }
        s.edit.selected_clips.push(clips[0]);
        let mut app = crate::SoundApp::new(Engine::new(s), None, crate::Services::default());
        app.ui.show_score = true;
        let mut h = Harness::builder()
            .with_context_setup(setup_score_test)
            .with_size(vec2(1280.0, 1000.0))
            .build_ui_state(|ui, app| super::show(app, ui.ctx()), app);
        h.run_steps(3);
        let choose = |h: &mut Harness<'_, crate::SoundApp>, name| {
            h.get_by_label("Written clef").click();
            h.run_steps(2);
            h.get_by_label(name).click();
            h.run_steps(2);
        };
        choose(&mut h, "Treble clef");
        h.state_mut().run("edit.select", json!({"clips": [clips[1].0, clips[0].0]})).unwrap();
        h.run_steps(2);
        choose(&mut h, "Bass clef");

        let upper = h.get_by_label("Score staff for Upper").rect();
        let lower = h.get_by_label("Score staff for Lower").rect();
        let shapes = &h.output().shapes;
        let treble_in = |staff: egui::Rect| {
            shapes.iter().any(|draw| matches!(&draw.shape, Shape::Text(clef) if clef.galley.text() == "𝄞" && staff.contains(clef.pos)))
        };
        let bass_in = |staff: egui::Rect| {
            shapes.iter().any(|draw| {
                matches!(&draw.shape, Shape::Path(clef) if (clef.stroke.width - 2.2).abs() < 0.01
                    && clef.points.first().is_some_and(|point| staff.contains(*point) && point.x < staff.left() + 40.0))
            })
        };
        assert!(treble_in(upper) && !bass_in(upper));
        assert!(!treble_in(lower) && bass_in(lower));
        for (staff, y) in [(upper, 151.0), (lower, 79.0)] {
            let x = staff.left() + 70.0 + 960.0 * super::PX_PER_TICK;
            assert!(shapes.iter().any(|draw| matches!(&draw.shape, Shape::Ellipse(ellipse)
                if (ellipse.center.x - x).abs() < 0.2 && (ellipse.center.y - staff.top() - y).abs() < 0.2)));
        }
        for id in clips {
            let (_, clip) = h.state().engine.session().find_clip(id).unwrap();
            let soundcraft_model::ClipContent::Midi { sequence } = &clip.content else { panic!("expected MIDI clip") };
            assert_eq!(sequence.notes, [note]);
        }
    }

    #[test]
    fn score_writes_a_b_flat_part_in_c_and_enters_the_sounding_pitch() {
        use egui::{Event, Modifiers, PointerButton, Shape, pos2, vec2};
        use egui_kittest::{Harness, kittest::Queryable};
        use serde_json::json;
        use soundcraft_engine::Engine;
        use soundcraft_model::{ChannelFormat, Clip, Session, TrackKind};

        let mut s = Session::default();
        s.key_signatures.push((0, "Bb major".into()));
        let mut clips = Vec::new();
        for name in ["Clarinet", "Piano"] {
            let track = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some(name));
            let id = s.new_clip_id();
            let sequence = soundcraft_midi::Sequence { notes: vec![glyph_note(960, 480, 58)], ..Default::default() };
            s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::midi(id, "Passage", 0, 96_000, sequence));
            s.edit.selected_tracks.push(track);
            clips.push(id);
        }
        s.edit.selected_clips.push(clips[0]);
        let mut app = crate::SoundApp::new(Engine::new(s), None, crate::Services::default());
        app.ui.show_score = true;
        let mut h = Harness::builder()
            .with_context_setup(setup_score_test)
            .with_size(vec2(1280.0, 1000.0))
            .build_ui_state(|ui, app| super::show(app, ui.ctx()), app);
        h.run_steps(3);

        let staff_point = |h: &Harness<'_, crate::SoundApp>, label, tick: i64, step: i32| {
            let staff = h.get_by_label(label).rect();
            pos2(staff.left() + 70.0 + tick as f32 * super::PX_PER_TICK, staff.top() + 115.0 - step as f32 * super::STEP)
        };
        let head = |h: &Harness<'_, crate::SoundApp>, label, step| {
            let point = staff_point(h, label, 960, step);
            h.output().shapes.iter().any(|draw| matches!(&draw.shape, Shape::Ellipse(ellipse) if ellipse.center.distance(point) < 0.2))
        };
        assert!(head(&h, "Score staff for Clarinet", -1));
        assert!(head(&h, "Score staff for Piano", -1));
        h.get_by_label("Written transposition").click();
        h.run_steps(2);
        h.get_by_label("B-flat instrument").click();
        h.run_steps(2);
        assert!(head(&h, "Score staff for Clarinet", 0));
        assert!(!head(&h, "Score staff for Clarinet", -1));
        assert!(head(&h, "Score staff for Piano", -1));
        assert!(!head(&h, "Score staff for Piano", 0));

        h.get_by_label("Pencil").click();
        h.run_steps(2);
        let point = staff_point(&h, "Score staff for Clarinet", 1920, 0);
        h.event(Event::PointerMoved(point));
        h.run_steps(1);
        for pressed in [true, false] {
            h.event(Event::PointerButton { pos: point, pressed, button: PointerButton::Primary, modifiers: Modifiers::NONE });
            h.run_steps(1);
        }
        let clarinet = h.state_mut().run("midi.notes", json!({"clip": clips[0].0})).unwrap();
        let piano = h.state_mut().run("midi.notes", json!({"clip": clips[1].0})).unwrap();
        assert_eq!(clarinet["notes"][0]["pitch"], 58);
        assert_eq!(clarinet["notes"][1]["pitch"], 58);
        assert_eq!(clarinet["notes"][1]["start"], 1920);
        assert_eq!(piano["notes"].as_array().unwrap().len(), 1);
        assert_eq!(piano["notes"][0]["pitch"], 58);
    }

    #[test]
    fn score_playback_scroll_modes_are_independent_of_edit_scrolling() {
        use egui::{Shape, vec2};
        use egui_kittest::{Harness, kittest::Queryable};
        use serde_json::json;
        use soundcraft_engine::Engine;
        use soundcraft_model::{ChannelFormat, Clip, Session, TrackKind};

        let staff_left = |h: &Harness<'_, crate::SoundApp>| h.get_by_label("Score staff").rect().left();
        let cursor_is_visible = |h: &Harness<'_, crate::SoundApp>| {
            let color = crate::theme::Tokens::current().playback;
            h.output().shapes.iter().any(|draw| matches!(&draw.shape, Shape::LineSegment { stroke, .. } if stroke.color == color))
        };
        let mut movements = Vec::new();
        for mode in ["No scrolling", "After playback", "Page scrolling"] {
            let mut s = Session::default();
            let track = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Piano"));
            let id = s.new_clip_id();
            let sequence = soundcraft_midi::Sequence { notes: vec![glyph_note(0, 480, 64)], ..Default::default() };
            s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::midi(id, "Passage", 0, 1_152_000, sequence));
            s.edit.selected_clips.push(id);
            let mut app = crate::SoundApp::new(Engine::new(s), None, crate::Services::default());
            app.run("options.scrolling", json!({"mode": "continuous"})).unwrap();
            let edit_scroll = app.engine.session().edit.zoom.scroll;
            app.ui.show_score = true;
            let mut h = Harness::builder()
                .with_context_setup(setup_score_test)
                .with_size(vec2(1280.0, 840.0))
                .build_ui_state(|ui, app| super::show(app, ui.ctx()), app);
            h.run_steps(3);
            h.get_by_label("Score playback scrolling").click();
            h.run_steps(2);
            h.get_by_label(mode).click();
            h.run_steps(2);

            let left = staff_left(&h);
            h.state_mut().engine.transport.playing = true;
            h.run_steps(2);
            assert!(cursor_is_visible(&h));
            h.state_mut().engine.transport.position = 480_000;
            h.run_steps(2);
            let during = left - staff_left(&h);
            assert_eq!(cursor_is_visible(&h), mode == "Page scrolling");

            h.state_mut().engine.transport.playing = false;
            // Model the insertion moving to the stopped playhead when that Edit option is enabled.
            h.state_mut().run("edit.select", json!({"tracks": [track.0], "start": 480000})).unwrap();
            h.run_steps(2);
            let after = left - staff_left(&h);
            assert_eq!(h.state().engine.session().edit.scrolling, "continuous");
            assert_eq!(h.state().engine.session().edit.zoom.scroll, edit_scroll);
            movements.push((during, after));
        }
        let [(no_during, no_after), (stop_during, stop_after), (page_during, page_after)]: [(_, _); 3] = movements.try_into().unwrap();
        assert!([no_during, no_after, stop_during].iter().all(|offset| offset.abs() < 0.5));
        assert!((stop_after - 19200.0 * super::PX_PER_TICK).abs() < 0.5);
        assert!(page_during > 0.0 && page_during < stop_after);
        assert!((page_after - page_during).abs() < 0.5);
    }

    #[test]
    fn score_holds_its_passage_and_scroll_until_follow_edit_is_enabled() {
        use egui::vec2;
        use egui_kittest::{Harness, kittest::Queryable};
        use serde_json::json;
        use soundcraft_engine::Engine;
        use soundcraft_model::{ChannelFormat, Clip, Session, TrackKind};

        let mut s = Session::default();
        let track = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Piano"));
        let first = s.new_clip_id();
        let second = s.new_clip_id();
        for (id, name, start) in [(first, "Opening", 0), (second, "Reprise", 960_000)] {
            let sequence = soundcraft_midi::Sequence { notes: vec![glyph_note(0, 480, 64)], ..Default::default() };
            s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::midi(id, name, start, 768_000, sequence));
        }
        s.edit.selected_clips.push(first);
        let mut app = crate::SoundApp::new(Engine::new(s), None, crate::Services::default());
        app.ui.show_score = true;
        let mut h = Harness::builder()
            .with_context_setup(setup_score_test)
            .with_size(vec2(1280.0, 840.0))
            .build_ui_state(|ui, app| super::show(app, ui.ctx()), app);
        h.run_steps(3);
        assert!(h.query_by_label("Piano — Opening").is_some());
        let staff_left = |h: &Harness<'_, crate::SoundApp>| h.get_by_label("Score staff").rect().left();
        let first_left = staff_left(&h);
        h.state_mut().run("edit.select", json!({"tracks": [track.0], "start": 96000})).unwrap();
        h.run_steps(2);
        let scrolled_left = staff_left(&h);
        assert!((first_left - scrolled_left - 3840.0 * super::PX_PER_TICK).abs() < 0.5);

        h.get_by_label("Follow Edit window").click();
        h.run_steps(2);
        h.state_mut().run("edit.select", json!({"clips": [second.0]})).unwrap();
        h.run_steps(2);
        assert!(h.query_by_label("Piano — Opening").is_some());
        assert_eq!(h.state().engine.session().edit.selected_clips, [second]);
        h.state_mut().run("edit.select", json!({"tracks": [track.0], "start": 1152000})).unwrap();
        h.run_steps(2);
        assert!(h.query_by_label("Piano — Opening").is_some());
        assert!(h.query_by_label("Piano — Reprise").is_none());
        assert!((staff_left(&h) - scrolled_left).abs() < 0.5);

        h.get_by_label("Follow Edit window").click();
        h.run_steps(2);
        assert!(h.query_by_label("Piano — Reprise").is_some());
        assert!(h.query_by_label("Piano — Opening").is_none());
        assert!((first_left - staff_left(&h) - 7680.0 * super::PX_PER_TICK).abs() < 0.5);
        assert_eq!(h.state().engine.session().edit.selection.start, 1_152_000);
        assert!(!h.state().engine.can_undo());
    }

    #[test]
    fn score_topmost_holds_over_a_focused_midi_event_list() {
        use egui::{Event, Id, LayerId, Modifiers, Order, PointerButton, pos2, vec2};
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_engine::Engine;
        use soundcraft_model::{ChannelFormat, Clip, Session, TrackKind};

        let mut s = Session::default();
        let track = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Lead"));
        let id = s.new_clip_id();
        let sequence = soundcraft_midi::Sequence { notes: vec![glyph_note(960, 480, 64)], ..Default::default() };
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::midi(id, "Phrase", 0, 96_000, sequence));
        s.edit.selected_clips.push(id);
        let mut app = crate::SoundApp::new(Engine::new(s), None, crate::Services::default());
        app.ui.show_score = true;
        app.ui.show_event_list = true;
        let score = Id::unique("Score Editor");
        let event_list = Id::unique("MIDI Event List");
        let mut h = Harness::builder().with_context_setup(setup_score_test).with_size(vec2(1600.0, 950.0)).build_ui_state(
            |ui, app| {
                crate::windows::show(app, ui.ctx());
                super::show(app, ui.ctx());
            },
            app,
        );
        h.run_steps(3);

        // Position the floating Event List so it can receive a click outside the overlap.
        let event_layer = LayerId::new(Order::Middle, event_list);
        h.ctx.move_to_top(event_layer);
        h.run_steps(2);
        let area = |h: &Harness<'_, crate::SoundApp>, id| h.ctx.memory(|m| m.area_rect(id).unwrap());
        let score_rect = area(&h, score);
        let event_rect = area(&h, event_list);
        let grab = event_rect.min + vec2(25.0, 12.0);
        let destination = pos2(score_rect.right() - 130.0, score_rect.top() + 120.0);
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        h.event(Event::PointerMoved(grab));
        h.run_steps(1);
        h.event(button(grab, true));
        h.run_steps(1);
        h.event(Event::PointerMoved(destination));
        h.run_steps(1);
        h.event(button(destination, false));
        h.run_steps(2);

        let event_rect = area(&h, event_list);
        let overlap = score_rect.intersect(event_rect);
        assert!(overlap.is_positive());
        let point = overlap.center();
        let focus = pos2(event_rect.right() - 40.0, event_rect.top() + 12.0);
        assert!(event_rect.contains(focus) && !score_rect.contains(focus));
        let focus_event_list = |h: &mut Harness<'_, crate::SoundApp>| {
            h.event(Event::PointerMoved(focus));
            h.run_steps(1);
            h.event(button(focus, true));
            h.run_steps(1);
            h.event(button(focus, false));
            h.run_steps(2);
            assert_eq!(h.ctx.layer_id_at(focus), Some(event_layer));
        };

        h.get_by_label("Keep Score Editor on top").click();
        h.run_steps(2);
        focus_event_list(&mut h);
        assert_eq!(h.ctx.layer_id_at(point), Some(LayerId::new(Order::Foreground, score)));
        assert!(h.state().ui.score_always_on_top);
        h.get_by_label("Keep Score Editor on top").click();
        h.run_steps(2);
        focus_event_list(&mut h);
        assert_eq!(h.ctx.layer_id_at(point), Some(event_layer));
        assert!(!h.state().ui.score_always_on_top);
    }

    #[test]
    fn final_double_bar_ends_both_staves_at_the_last_occupied_measure() {
        use egui::{Rect, Shape, vec2};
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_engine::Engine;
        use soundcraft_model::{ChannelFormat, Clip, Session, TrackKind};

        let mut s = Session::default();
        for (name, start) in [("Lead", 960), ("Counterline", 7200)] {
            let track = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some(name));
            let id = s.new_clip_id();
            let sequence = soundcraft_midi::Sequence { notes: vec![glyph_note(start, 480, 64)], ..Default::default() };
            s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::midi(id, "Four measures", 0, 384_000, sequence));
            s.edit.selected_tracks.push(track);
            if name == "Lead" {
                s.edit.selected_clips.push(id);
            }
        }
        let mut app = crate::SoundApp::new(Engine::new(s), None, crate::Services::default());
        app.ui.show_score = true;
        let mut h = Harness::builder()
            .with_context_setup(setup_score_test)
            .with_size(vec2(1280.0, 1000.0))
            .build_ui_state(|ui, app| super::show(app, ui.ctx()), app);
        h.run_steps(3);

        let bars = |h: &Harness<'_, crate::SoundApp>, staff: Rect, ticks: i64| {
            let x = staff.left() + 70.0 + ticks as f32 * super::PX_PER_TICK - 8.0;
            h.output()
                .shapes
                .iter()
                .filter_map(|draw| match &draw.shape {
                    Shape::LineSegment { points, stroke }
                        if staff.contains(points[0]) && (points[0].x - points[1].x).abs() < 0.1 && (points[0].x - x).abs() < 0.1 =>
                    {
                        Some(stroke.width)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let assert_bars = |h: &Harness<'_, crate::SoundApp>, final_bar| {
            for label in ["Score staff for Lead", "Score staff for Counterline"] {
                let staff = h.get_by_label(label).rect();
                if final_bar {
                    assert_eq!(bars(h, staff, 7680), [3.0]);
                    let preceding_ticks = 7680 - (5.0 / super::PX_PER_TICK).round() as i64;
                    assert_eq!(bars(h, staff, preceding_ticks), [1.0]);
                    assert!(bars(h, staff, 11520).is_empty());
                } else {
                    assert_eq!(bars(h, staff, 7680), [1.0]);
                    assert_eq!(bars(h, staff, 11520), [1.0]);
                }
            }
        };

        assert_bars(&h, false);
        h.get_by_label("Show final double bar").click();
        h.run_steps(2);
        assert_bars(&h, true);
        assert!(h.state().engine.session().edit.flag(super::EDITOR_FINAL_BAR));
        h.get_by_label("Show final double bar").click();
        h.run_steps(2);
        assert_bars(&h, false);
        assert!(!h.state().engine.session().edit.flag(super::EDITOR_FINAL_BAR));
    }

    struct ScoreSelectionFixture {
        harness: egui_kittest::Harness<'static, crate::SoundApp>,
        clips: Vec<soundcraft_model::ClipId>,
        originals: Vec<Vec<Note>>,
        lead_head: egui::Pos2,
    }

    impl ScoreSelectionFixture {
        fn notes(&self) -> Vec<Vec<Note>> {
            self.clips
                .iter()
                .map(|id| {
                    let (_, clip) = self.harness.state().engine.session().find_clip(*id).unwrap();
                    let soundcraft_model::ClipContent::Midi { sequence } = &clip.content else { panic!("expected a MIDI clip") };
                    sequence.notes.clone()
                })
                .collect()
        }
    }

    fn select_two_score_parts() -> ScoreSelectionFixture {
        use egui::{Event, Modifiers, PointerButton, pos2, vec2};
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_engine::Engine;
        use soundcraft_model::{ChannelFormat, Clip, Session, TrackKind};

        let mut s = Session::default();
        let mut clips = Vec::new();
        let mut originals = Vec::new();
        for (name, pitch, neighbor) in [("Lead", 64, 67), ("Counterline", 60, 62)] {
            let track = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some(name));
            let id = s.new_clip_id();
            let notes = vec![glyph_note(960, 480, pitch), glyph_note(1920, 240, neighbor)];
            let sequence = soundcraft_midi::Sequence { notes: notes.clone(), ..Default::default() };
            s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::midi(id, "Phrase", 0, 96_000, sequence));
            s.edit.selected_tracks.push(track);
            clips.push(id);
            originals.push(notes);
        }
        s.edit.selected_clips.push(clips[0]);
        let mut app = crate::SoundApp::new(Engine::new(s), None, crate::Services::default());
        app.ui.show_score = true;
        let mut h = Harness::builder()
            .with_context_setup(setup_score_test)
            .with_size(vec2(1280.0, 1000.0))
            .build_ui_state(|ui, app| super::show(app, ui.ctx()), app);
        h.run_steps(3);
        h.get_by_label("Select notes").click();
        h.run_steps(2);

        let lead = h.get_by_label("Score staff for Lead").rect();
        let counterline = h.get_by_label("Score staff for Counterline").rect();
        let x = lead.left() + 70.0 + 960.0 * super::PX_PER_TICK;
        let from = pos2(x - 16.0, lead.top() + 92.0);
        let to = pos2(x + 16.0, counterline.top() + 130.0);
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        h.event(Event::PointerMoved(from));
        h.run_steps(1);
        h.event(button(from, true));
        h.run_steps(1);
        h.event(Event::PointerMoved(to));
        h.run_steps(1);
        h.event(button(to, false));
        h.run_steps(2);

        let lead_head = pos2(x, lead.top() + 115.0 - 2.0 * super::STEP);
        ScoreSelectionFixture { harness: h, clips, originals, lead_head }
    }

    #[test]
    fn score_marquee_deletes_only_the_notes_selected_across_two_staves() {
        use egui_kittest::kittest::Queryable;

        let mut fixture = select_two_score_parts();
        assert_eq!(fixture.notes(), fixture.originals);
        assert!(!fixture.harness.state().engine.can_undo());
        fixture.harness.get_by_label("Delete selected notes").click();
        fixture.harness.run_steps(2);
        assert_eq!(fixture.notes(), [vec![fixture.originals[0][1]], vec![fixture.originals[1][1]]]);
        assert!(fixture.harness.state_mut().engine.undo());
        assert_eq!(fixture.notes(), fixture.originals);
        assert!(!fixture.harness.state().engine.can_undo());
    }

    #[test]
    fn score_drag_transposes_selected_notes_across_staves_in_one_undo() {
        use egui::{Event, Modifiers, PointerButton, Shape, vec2};

        let mut fixture = select_two_score_parts();
        let from = fixture.lead_head;
        let to = from - vec2(0.0, 2.0 * super::STEP);
        let painted_at = |fixture: &ScoreSelectionFixture, point| {
            fixture.harness.output().shapes.iter().any(|draw| matches!(&draw.shape, Shape::Ellipse(ellipse) if ellipse.center.distance(point) < 0.2))
        };
        assert!(painted_at(&fixture, from));
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        fixture.harness.event(Event::PointerMoved(from));
        fixture.harness.run_steps(1);
        fixture.harness.event(button(from, true));
        fixture.harness.run_steps(1);
        fixture.harness.event(Event::PointerMoved(to));
        fixture.harness.run_steps(2);
        assert!(painted_at(&fixture, to));
        assert!(!painted_at(&fixture, from));
        assert_eq!(fixture.notes(), fixture.originals);
        assert!(!fixture.harness.state().engine.can_undo());
        fixture.harness.event(button(to, false));
        fixture.harness.run_steps(2);
        let mut expected = fixture.originals.clone();
        expected[0][0].pitch = 67;
        expected[1][0].pitch = 63;
        assert_eq!(fixture.notes(), expected);
        assert!(fixture.harness.state_mut().engine.undo());
        assert_eq!(fixture.notes(), fixture.originals);
        assert!(!fixture.harness.state().engine.can_undo());
    }

    #[test]
    fn two_selected_score_parts_share_bar_positions_and_hide_without_muting() {
        use egui::vec2;
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_engine::Engine;
        use soundcraft_model::{ChannelFormat, Clip, Session, TrackKind};

        let mut s = Session::default();
        let mut tracks = Vec::new();
        let mut clips = Vec::new();
        for (name, start, length, pitch) in [("Lead", 96_000, 96_000, 64), ("Counterline", 0, 192_000, 67), ("Third", 0, 96_000, 60)] {
            let track = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some(name));
            let cid = s.new_clip_id();
            let notes = vec![Note { start: 0, length: 480, pitch, velocity: 96, release_velocity: 64, muted: false, channel: 0 }];
            let sequence = soundcraft_midi::Sequence { notes, ..Default::default() };
            s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::midi(cid, "Phrase", start, length, sequence));
            tracks.push(track);
            clips.push(cid);
        }
        s.edit.selected_tracks.extend_from_slice(&tracks[..2]);
        s.edit.selected_clips.push(clips[0]);
        let (_, current) = s.find_clip(clips[0]).unwrap();
        let parts = super::selected_score_parts(&s, tracks[0], current);
        let (base, length) = super::score_span(&s, &parts, 3840, 3840);
        assert_eq!((base, length), (0, 7680));
        assert_eq!(score_measures(&s.tempo, base, length).iter().map(|m| m.start).collect::<Vec<_>>(), [0, 3840]);
        let mut app = crate::SoundApp::new(Engine::new(s), None, crate::Services::default());
        let before = app.engine.session().to_json().unwrap();
        app.ui.show_score = true;
        let mut h = Harness::builder()
            .with_context_setup(setup_score_test)
            .with_size(vec2(1280.0, 1000.0))
            .build_ui_state(|ui, app| super::show(app, ui.ctx()), app);
        h.run_steps(3);
        let lead = h.get_by_label("Score staff for Lead").rect();
        let counterline = h.get_by_label("Score staff for Counterline").rect();
        assert_eq!(lead.left(), counterline.left());
        assert!(lead.bottom() <= counterline.top());
        assert!(h.query_by_label("Score staff for Third").is_none());

        h.get_by_label("Show Lead staff").click();
        h.run_steps(2);
        assert!(h.query_by_label("Score staff for Lead").is_none());
        assert_eq!(h.get_by_label("Score staff for Counterline").rect().left(), counterline.left());
        h.get_by_label("Show Lead staff").click();
        h.run_steps(2);
        h.get_by_label("Show Counterline staff").click();
        h.run_steps(2);
        assert!(h.query_by_label("Score staff for Counterline").is_none());
        assert_eq!(h.get_by_label("Score staff for Lead").rect().left(), lead.left());
        assert_eq!(h.state().engine.session().to_json().unwrap(), before);
        assert!(!h.state().engine.can_undo());
    }

    #[test]
    fn score_audition_requests_inserted_and_dragged_pitches_only_when_enabled() {
        use egui::{Event, Modifiers, PointerButton, pos2, vec2};
        use egui_kittest::{Harness, kittest::Queryable};
        use serde_json::json;
        use soundcraft_engine::Engine;
        use soundcraft_model::{ChannelFormat, Clip, Insert, Session, TrackId, TrackKind};

        let mut session = Session::default();
        let track = session.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Keys"));
        let cid = session.new_clip_id();
        let part = session.track_mut(track).unwrap();
        part.instrument = Some(Insert::new("subtractive_synth"));
        part.playlist_mut().unwrap().clips.push(Clip::midi(cid, "Phrase", 0, 96_000, soundcraft_midi::Sequence::default()));
        session.edit.selected_clips.push(cid);
        let mut app = crate::SoundApp::new(Engine::new(session), None, crate::Services::default());
        app.ui.show_score = true;
        let mut h = Harness::builder()
            .with_context_setup(setup_score_test)
            .with_size(vec2(1200.0, 800.0))
            .build_ui_state(|ui, app| super::show(app, ui.ctx()), app);
        h.run_steps(3);
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let enter = |h: &mut Harness<'_, crate::SoundApp>, tick, step| {
            let staff = h.get_by_label("Score staff").rect();
            let at = pos2(staff.left() + 70.0 + tick as f32 * super::PX_PER_TICK, staff.top() + 115.0 - step as f32 * super::STEP);
            h.event(Event::PointerMoved(at));
            h.run_steps(1);
            h.event(button(at, true));
            h.run_steps(1);
            h.event(button(at, false));
            h.run_steps(1);
        };
        let transpose_last = |h: &mut Harness<'_, crate::SoundApp>| {
            let from =
                h.query_all_by_label("Change note pitch").map(|handle| handle.rect()).max_by(|a, b| a.left().total_cmp(&b.left())).unwrap().center();
            let to = from - vec2(0.0, 2.0 * super::STEP);
            h.event(Event::PointerMoved(from));
            h.run_steps(1);
            h.event(button(from, true));
            h.run_steps(1);
            h.event(Event::PointerMoved(to));
            h.run_steps(1);
            h.event(button(to, false));
            h.run_steps(1);
        };
        let tap = |h: &mut Harness<'_, crate::SoundApp>, label| {
            h.get_by_label(label).click();
            h.run_steps(2);
        };

        tap(&mut h, "Audition notes");
        tap(&mut h, "Pencil");
        enter(&mut h, 480, 2); // E4
        tap(&mut h, "Pencil");
        transpose_last(&mut h); // G4
        tap(&mut h, "Audition notes");
        tap(&mut h, "Pencil");
        enter(&mut h, 1920, 0); // C4, silent
        tap(&mut h, "Pencil");
        transpose_last(&mut h); // E4, silent

        let requests = h.ctx.data(|data| data.get_temp::<Vec<Option<(TrackId, u8, u8)>>>(egui::Id::unique("score audition test events")).unwrap());
        assert_eq!(requests, [Some((track, 64, 100)), Some((track, 67, 100)), None]);
        let result = h.state_mut().run("midi.notes", json!({"clip": cid.0})).unwrap();
        let notes: Vec<Note> = serde_json::from_value(result["notes"].clone()).unwrap();
        assert_eq!(notes.iter().map(|n| (n.start, n.pitch, n.length)).collect::<Vec<_>>(), [(480, 67, 960), (1920, 64, 960)]);
        assert!(!h.state().engine.transport.playing);
        assert_eq!(h.state().engine.transport.position, 0);
    }

    #[test]
    fn score_entry_defaults_apply_dotted_and_grid_durations_with_selected_velocity() {
        use egui::{Event, Modifiers, PointerButton, pos2, vec2};
        use egui_kittest::{Harness, kittest::Queryable};
        use serde_json::json;
        use soundcraft_engine::Engine;
        use soundcraft_model::{ChannelFormat, Clip, Session, TrackKind};
        use soundcraft_time::{GridValue, NoteValue};

        let mut session = Session::default();
        session.edit.grid = GridValue::Note { value: NoteValue::Quarter, dotted: false, triplet: true };
        let track = session.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Lead"));
        let cid = session.new_clip_id();
        let clip = Clip::midi(cid, "Phrase", 0, 96_000, soundcraft_midi::Sequence::default());
        session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
        session.edit.selected_clips.push(cid);
        let mut app = crate::SoundApp::new(Engine::new(session), None, crate::Services::default());
        app.ui.show_score = true;
        app.run("ui.score_entry", json!({"velocity": 77})).unwrap();
        let mut harness = Harness::builder()
            .with_context_setup(setup_score_test)
            .with_size(vec2(1200.0, 800.0))
            .build_ui_state(|ui, app| super::show(app, ui.ctx()), app);
        harness.run_steps(3);
        harness.get_by_label("Pencil").click();
        harness.run_steps(2);

        let enter_note = |h: &mut Harness<'_, crate::SoundApp>, duration: &str, tick: i64, step: f32| {
            h.get_by_label("Note duration").click();
            h.run_steps(2);
            h.get_by_label(duration).click();
            h.run_steps(2);
            let staff = h.get_by_label("Score staff").rect();
            let point = pos2(staff.left() + 70.0 + tick as f32 * super::PX_PER_TICK, staff.top() + 115.0 - step * super::STEP);
            h.event(Event::PointerMoved(point));
            h.run_steps(1);
            for pressed in [true, false] {
                h.event(Event::PointerButton { pos: point, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
                h.run_steps(1);
            }
        };
        enter_note(&mut harness, "Dotted 1/8 note", 480, 0.0);
        harness.state_mut().run("ui.score_entry", json!({"velocity": 109})).unwrap();
        enter_note(&mut harness, "Follow Grid", 1920, 1.0);

        let result = harness.state_mut().run("midi.notes", json!({"clip": cid.0})).unwrap();
        let notes: Vec<Note> = serde_json::from_value(result["notes"].clone()).unwrap();
        assert_eq!(notes.iter().map(|n| (n.start, n.length, n.velocity)).collect::<Vec<_>>(), [(480, 720, 77), (1920, 640, 109)]);
        let persisted: super::ScoreEntryDefaults = serde_json::from_str(&serde_json::to_string(&harness.state().ui.score_entry).unwrap()).unwrap();
        assert_eq!((persisted.duration, persisted.velocity), (super::ScoreEntryDuration::FollowGrid, 109));
        assert!(harness.state_mut().run("ui.score_entry", json!({"duration": "1/4", "velocity": 0})).is_err());
        assert_eq!(harness.state().ui.score_entry, persisted);
        assert!(harness.state_mut().engine.undo());
        assert!(harness.state_mut().engine.undo());
        assert!(!harness.state().engine.can_undo());
        assert_eq!(harness.state().ui.score_entry, persisted);
    }

    #[test]
    fn pencil_inserts_an_eighth_note_in_the_second_measure_and_undo_removes_it() {
        use egui::{Event, Modifiers, PointerButton, pos2, vec2};
        use egui_kittest::{Harness, kittest::Queryable};
        use serde_json::json;
        use soundcraft_engine::Engine;
        use soundcraft_model::{ChannelFormat, Clip, Session, TrackKind};

        let mut session = Session::default();
        let track = session.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Lead"));
        let cid = session.new_clip_id();
        let clip = Clip::midi(cid, "Phrase", 0, 192_000, soundcraft_midi::Sequence::default());
        session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
        session.edit.selected_clips.push(cid);
        session.key_signatures.push((96_000, "F major".into()));
        let mut app = crate::SoundApp::new(Engine::new(session), None, crate::Services::default());
        app.ui.show_score = true;
        let mut h = Harness::builder()
            .with_context_setup(setup_score_test)
            .with_size(vec2(1200.0, 800.0))
            .build_ui_state(|ui, app| super::show(app, ui.ctx()), app);
        h.run_steps(3);

        h.get_by_label("Pencil").click();
        h.run_steps(2);
        h.get_by_label("Note duration").click();
        h.run_steps(2);
        h.get_by_label("1/8 note").click();
        h.run_steps(2);
        let staff = h.get_by_label("Score staff").rect();
        let point = pos2(staff.left() + 70.0 + 3840.0 * super::PX_PER_TICK, staff.top() + 115.0 - 6.0 * super::STEP);
        h.event(Event::PointerMoved(point));
        h.run_steps(1);
        for pressed in [true, false] {
            h.event(Event::PointerButton { pos: point, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
            h.run_steps(1);
        }

        let roll = |app: &mut crate::SoundApp| -> Vec<Note> {
            let result = app.run("midi.notes", json!({"clip": cid.0})).unwrap();
            serde_json::from_value(result["notes"].clone()).unwrap()
        };
        assert_eq!(
            roll(h.state_mut()),
            [Note { start: 3840, length: 480, pitch: 70, velocity: 100, release_velocity: 64, muted: false, channel: 0 }]
        );
        assert!(h.state_mut().engine.undo());
        assert!(roll(h.state_mut()).is_empty());
        assert!(!h.state().engine.can_undo());
    }

    #[test]
    fn moving_a_score_note_across_its_neighbor_preserves_its_duration_and_undo() {
        use egui::{Event, Modifiers, PointerButton, vec2};
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_engine::Engine;
        use soundcraft_model::{ChannelFormat, Clip, ClipContent, Session, TrackKind};

        let mut session = Session::default();
        let track = session.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Lead"));
        let cid = session.new_clip_id();
        let moved = Note { start: 480, length: 480, pitch: 64, velocity: 91, release_velocity: 72, muted: false, channel: 1 };
        let neighbor = Note { start: 1200, length: 240, pitch: 67, velocity: 96, release_velocity: 65, muted: false, channel: 1 };
        let sequence = soundcraft_midi::Sequence { notes: vec![moved, neighbor], ..Default::default() };
        session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::midi(cid, "Phrase", 0, 72_000, sequence));
        session.edit.selected_clips.push(cid);
        let mut app = crate::SoundApp::new(Engine::new(session), None, crate::Services::default());
        app.ui.show_score = true;
        let mut harness = Harness::builder()
            .with_context_setup(setup_score_test)
            .with_size(vec2(1200.0, 800.0))
            .build_ui_state(|ui, app| super::show(app, ui.ctx()), app);
        harness.run_steps(3);

        let read_notes = |app: &crate::SoundApp| {
            let (_, clip) = app.engine.session().find_clip(cid).unwrap();
            let ClipContent::Midi { sequence } = &clip.content else { panic!("expected a MIDI clip") };
            sequence.notes.clone()
        };
        let from = harness
            .query_all_by_label("Move note in time")
            .map(|handle| handle.rect())
            .min_by(|a, b| a.left().total_cmp(&b.left()))
            .unwrap()
            .center();
        let to = from + vec2(960.0 * super::PX_PER_TICK, 0.0);
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        harness.event(Event::PointerMoved(from));
        harness.run_steps(1);
        harness.event(button(from, true));
        harness.run_steps(1);
        harness.event(Event::PointerMoved(to));
        harness.run_steps(1);
        assert_eq!(read_notes(harness.state()), [moved, neighbor]);
        harness.event(button(to, false));
        harness.run_steps(1);
        assert_eq!(read_notes(harness.state()), [neighbor, Note { start: 1440, ..moved }]);
        assert!(harness.state_mut().engine.undo());
        assert_eq!(read_notes(harness.state()), [moved, neighbor]);
        assert!(!harness.state().engine.can_undo());
    }

    #[test]
    fn score_editor_credits_follow_saved_text_and_independent_visibility() {
        use egui_kittest::{Harness, kittest::Queryable};
        use serde_json::json;
        use soundcraft_engine::{Engine, score::ScoreSetup};
        use soundcraft_model::{ChannelFormat, Clip, Session, TrackKind};

        let mut session = Session::default();
        let track = session.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Piano track"));
        let cid = session.new_clip_id();
        let clip = Clip::midi(cid, "Opening", 0, 48_000, soundcraft_midi::Sequence::default());
        session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
        session.edit.selected_clips.push(cid);
        let mut app = crate::SoundApp::new(Engine::new(session), None, crate::Services::default());
        app.ui.show_score = true;
        app.run("file.score_setup", json!({"title": "Night Signals", "composer": "Jules Vale"})).unwrap();
        let mut harness = Harness::builder()
            .with_context_setup(setup_score_test)
            .with_size(egui::vec2(1200.0, 800.0))
            .build_ui_state(|ui, app| super::show(app, ui.ctx()), app);
        harness.run_steps(3);
        assert!(harness.query_by_label("Night Signals").is_some());
        assert!(harness.query_by_label("Jules Vale").is_some());
        assert!(harness.query_by_label("Piano track — Opening").is_some());

        harness.state_mut().run("file.score_setup", json!({"show_editor_title": false})).unwrap();
        let saved = harness.state().engine.session().to_json().unwrap();
        harness.state_mut().engine.replace_session(Session::from_json(&saved).unwrap());
        harness.run_steps(2);
        assert!(harness.query_by_label("Night Signals").is_none());
        assert!(harness.query_by_label("Jules Vale").is_some());

        harness.state_mut().run("file.score_setup", json!({"show_editor_title": true, "show_editor_composer": false})).unwrap();
        harness.run_steps(2);
        assert!(harness.query_by_label("Night Signals").is_some());
        assert!(harness.query_by_label("Jules Vale").is_none());
        let credits = ScoreSetup::from_session(harness.state().engine.session());
        assert_eq!((credits.title.as_str(), credits.composer.as_str()), ("Night Signals", "Jules Vale"));
    }

    #[test]
    fn score_shows_exact_partial_rests_and_a_silent_measure_without_editing_midi() {
        const Q: i64 = TICKS_PER_QUARTER;
        let mut map = TempoMap::default();
        map.set_meter(4 * Q, 6, 8).unwrap();
        let note = |start, length, pitch| Note { pitch, velocity: 92, release_velocity: 64, muted: false, channel: 0, start, length };
        let notes = vec![note(7 * Q, Q, 64), note(Q, Q, 60), note(Q + Q / 2, Q / 2, 67), note(3 * Q, Q, 62)];
        let before = notes.clone();
        let measures = score_measures(&map, 0, 10 * Q);
        assert_eq!(measures.iter().map(|m| (m.start, m.end)).collect::<Vec<_>>(), [(0, 4 * Q), (4 * Q, 7 * Q), (7 * Q, 10 * Q)]);
        assert_eq!(
            score_rests(&notes, &measures),
            [
                ScoreRest { start: 0, length: Q, whole_measure: false },
                ScoreRest { start: 2 * Q, length: Q, whole_measure: false },
                ScoreRest { start: 4 * Q, length: 3 * Q, whole_measure: true },
                ScoreRest { start: 8 * Q, length: 2 * Q, whole_measure: false }
            ]
        );
        assert_eq!(notes, before);
    }

    #[test]
    fn cropped_score_measures_follow_the_session_meter_boundary() {
        const Q: i64 = TICKS_PER_QUARTER;
        let map = serde_json::from_value(serde_json::json!({
            "tempos": [{"tick": 0, "bpm": 120.0}],
            "meters": [{"tick": 0, "numerator": 4, "denominator": 4}, {"tick": 2 * Q, "numerator": 3, "denominator": 4}]
        }))
        .unwrap();
        let measures = score_measures(&map, Q, 3 * Q);
        assert_eq!(measures.iter().map(|m| (m.bar, m.start, m.end, m.complete)).collect::<Vec<_>>(), [(1, 0, Q, false), (2, Q, 3 * Q, false)]);
    }

    #[test]
    fn the_score_spells_one_pitch_differently_across_key_changes() {
        let keys = super::PartSpelling::new(&[(48_000, "B major".into()), (0, "F major".into())], super::WrittenTransposition::Concert);
        let notes = [
            Note { pitch: 70, velocity: 89, release_velocity: 65, muted: false, channel: 0, start: 0, length: 240 },
            Note { pitch: 70, velocity: 89, release_velocity: 65, muted: false, channel: 0, start: 1920, length: 240 },
        ];
        let map = TempoMap::default();
        let rate = soundcraft_time::SampleRate::default();
        let before = notes;
        let written = notes.map(|n| keys.at(map.tick_to_samples(n.start, rate)).spelling(n.pitch));
        assert_eq!(written, [(6, -1), (5, 1)]); // B-flat 4, A-sharp 4
        assert_eq!(notes, before);
    }

    #[test]
    fn spelling_preserves_register_across_enharmonic_octave_boundaries() {
        let c_flat = super::KeySpelling::from_key(super::ScoreKey::parse("C♭ major").unwrap());
        let c_sharp = super::KeySpelling::from_key(super::ScoreKey::parse("C# major").unwrap());
        assert_eq!(c_flat.staff_pitch(59), (0, -1)); // C-flat 4
        assert_eq!(c_sharp.staff_pitch(60), (-1, 1)); // B-sharp 3
        assert_eq!(super::PartSpelling::new(&[], super::WrittenTransposition::Concert).at(0).spelling(61), (0, 1)); // no key marker
    }

    #[test]
    fn straighten_swung_eighths_changes_only_display_positions() {
        let mut notes = vec![
            Note { start: 0, length: 640, pitch: 60, velocity: 100, release_velocity: 64, muted: false, channel: 0 },
            Note { start: 640, length: 320, pitch: 62, velocity: 100, release_velocity: 64, muted: false, channel: 0 },
        ];
        straighten_swung_eighths(&mut notes);
        assert_eq!(notes[0].length, TICKS_PER_QUARTER / 2);
        assert_eq!(notes[1].start, TICKS_PER_QUARTER / 2);
        assert_eq!(notes[1].length, TICKS_PER_QUARTER / 2);
    }

    fn score_harness(bars: i64, notes: Vec<Note>) -> egui_kittest::Harness<'static, crate::SoundApp> {
        use egui_kittest::Harness;
        use soundcraft_engine::Engine;
        use soundcraft_model::{ChannelFormat, Clip, Insert, Session, TrackKind};
        let mut session = Session::default();
        let track = session.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Long part"));
        let cid = session.new_clip_id();
        let bar = session.sample_rate.samples(2.0);
        let sequence = soundcraft_midi::Sequence { notes, ..Default::default() };
        let lead = session.track_mut(track).unwrap();
        lead.instrument = Some(Insert::new("subtractive_synth"));
        lead.playlist_mut().unwrap().clips.push(Clip::midi(cid, "Long phrase", 0, bar * bars, sequence));
        session.edit.selected_clips.push(cid);
        let mut app = crate::SoundApp::new(Engine::new(session), None, crate::Services::default());
        app.ui.show_score = true;
        Harness::builder()
            .with_context_setup(setup_score_test)
            .with_size(egui::vec2(1_200.0, 800.0))
            .build_ui_state(|ui, app| super::show(app, ui.ctx()), app)
    }

    #[test]
    fn score_view_appends_empty_bars_without_moving_notes_or_tempo() {
        use egui::accesskit::Role;
        use egui_kittest::kittest::Queryable;
        let bar = TICKS_PER_QUARTER * 4;
        let mut notes = Vec::new();
        for i in 0..8 {
            notes.push(Note { start: i * bar, length: 480, pitch: 60, velocity: 100, release_velocity: 64, muted: false, channel: 0 });
        }
        let before = notes.clone();
        let mut h = score_harness(8, notes);
        h.run_steps(3);
        assert!(h.query_by_label("Page 1 of 1 · measures 1–8").is_some(), "the written score starts with one page");
        h.get_by_role_and_label(Role::SpinButton, "Additional empty bars").set_value_accesskit(4.0);
        h.run_steps(3);
        assert!(h.query_by_label("Page 1 of 2 · measures 1–8").is_some(), "four empty bars add a second page");
        h.get_by_role_and_label(Role::SpinButton, "Score page").set_value_accesskit(2.0);
        h.run_steps(3);
        assert!(h.query_by_label("Page 2 of 2 · measures 9–12").is_some(), "page two shows the appended empty measures");
        let (_, clip) = h.state().engine.session().find_clip(h.state().engine.session().edit.selected_clips[0]).unwrap();
        let soundcraft_model::ClipContent::Midi { sequence } = &clip.content else { panic!("midi") };
        assert_eq!(sequence.notes, before, "the extra bars do not move or change any note");
    }

    #[test]
    fn score_pages_jump_to_numbered_measures_and_step_with_navigation() {
        use egui::accesskit::Role;
        use egui_kittest::kittest::Queryable;
        let bar = TICKS_PER_QUARTER * 4;
        let mut notes = Vec::new();
        for i in 0..40 {
            notes.push(Note {
                start: i * bar,
                length: 240,
                pitch: 60 + (i % 12) as u8,
                velocity: 100,
                release_velocity: 64,
                muted: false,
                channel: 0,
            });
        }
        let mut h = score_harness(40, notes);
        h.run_steps(3);
        assert!(h.query_by_label("Page 1 of 5 · measures 1–8").is_some(), "a long score pages by eight measures");
        h.get_by_role_and_label(Role::SpinButton, "Score page").set_value_accesskit(3.0);
        h.run_steps(3);
        assert!(h.query_by_label("Page 3 of 5 · measures 17–24").is_some(), "page three begins at measure 17");
        h.get_by_label(">").click();
        h.run_steps(2);
        assert!(h.query_by_label("Page 4 of 5 · measures 25–32").is_some(), "next page moves the measure range");
        h.get_by_label("<").click();
        h.run_steps(2);
        assert!(h.query_by_label("Page 3 of 5 · measures 17–24").is_some(), "previous page returns");
    }

    #[test]
    fn straighten_swing_control_changes_display_only() {
        use egui::accesskit::Role;
        use egui_kittest::kittest::Queryable;
        let swung = vec![
            Note { start: 0, length: 640, pitch: 60, velocity: 100, release_velocity: 64, muted: false, channel: 0 },
            Note { start: 640, length: 320, pitch: 62, velocity: 100, release_velocity: 64, muted: false, channel: 0 },
        ];
        let mut h = score_harness(1, swung.clone());
        h.run_steps(3);
        h.get_by_role_and_label(Role::CheckBox, "Straighten swung eighths").click();
        h.run_steps(2);
        assert!(h.query_by_label("Swing display: straight").is_some());
        let (_, clip) = h.state().engine.session().find_clip(clip_id(&h)).unwrap();
        let soundcraft_model::ClipContent::Midi { sequence } = &clip.content else { panic!("midi") };
        assert_eq!(sequence.notes, swung, "straight notation leaves the MIDI performance untouched");
    }

    fn clip_id(h: &egui_kittest::Harness<'_, crate::SoundApp>) -> soundcraft_model::ClipId {
        h.state().engine.session().edit.selected_clips[0]
    }
}
