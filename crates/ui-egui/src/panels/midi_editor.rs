//! The MIDI Editor: a piano roll with a velocity lane, docked under the Edit window.

use crate::SoundApp;
use crate::theme::{Tokens, bold, regular};
use egui::{Align2, Color32, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2};
use serde_json::json;
use soundcraft_engine::cmd::{MAX_MIDI_KEY_NAME, midi_key_names};
use soundcraft_midi::ops::DurationCurve;
use soundcraft_mix::MidiPlaybackTransform;
use soundcraft_model::{Clip, ClipContent, ClipId, MidiInput, Session, Tool, TrackId};
use soundcraft_time::{GridValue, NoteValue, TICKS_PER_QUARTER};
use std::collections::{BTreeMap, HashMap};

mod cc_lane;

const KEY_W: f32 = 48.0;
const DEFAULT_ROW_H: f32 = 9.0;
const MAX_ROW_H: f32 = 36.0;
const MIN_MANUAL_ROW_H: f32 = 3.0;
const VEL_H: f32 = 64.0;
const RULER_H: f32 = 18.0;

#[derive(Debug, Clone, Copy, Default)]
struct MidiRulers {
    bars: bool,
    tempo: bool,
    meter: bool,
}

impl MidiRulers {
    fn height(self) -> f32 {
        f32::from(u8::from(self.bars) + u8::from(self.tempo) + u8::from(self.meter)) * RULER_H
    }
}

#[derive(Debug, Clone, Copy)]
struct DurationRampSettings {
    from: i64,
    to: i64,
    curve: DurationCurve,
}

#[derive(Debug, Clone)]
struct KeyNameDraft {
    track: TrackId,
    pitch: u8,
    name: String,
    error: Option<String>,
}

impl KeyNameDraft {
    fn new(session: &Session, track: TrackId, pitch: u8) -> Self {
        let name = midi_key_names(session, track).get(&pitch).copied().unwrap_or_default().to_owned();
        Self { track, pitch, name, error: None }
    }
}

#[derive(Debug, Clone)]
pub struct MidiEditorState {
    pub selected: Vec<NoteRef>,
    pub drag: Option<NoteDrag>,
    pub scroll: f32,
    pub clip: Option<ClipId>,
    /// A separate editor pins its passage; the primary editor leaves this empty and follows Edit.
    pub pinned: Option<ClipId>,
    pub(crate) visible_clips: Vec<ClipId>,
    /// Parts the user hid from this editor alone; the session and other editors keep them.
    pub(crate) hidden_parts: Vec<ClipId>,
    pencil_target: Option<ClipId>,
    velocity_drag: Option<NoteRef>,
    pencil_drag: Option<PencilDrag>,
    pitch_anchor: Option<u8>,
    key_name_draft: Option<KeyNameDraft>,
    traversal: Option<NoteTraversal>,
    note_start_input: String,
    note_start_error: Option<String>,
    /// Rubber-band selection start (screen position).
    pub band: Option<egui::Pos2>,
    row_height: f32,
    fit_pitches: bool,
    flats: bool,
    used_pitches_only: bool,
    velocity_colors: bool,
    playback_preview: bool,
    audition_edits: bool,
    quantize_strength: u8,
    insertion_velocity: u8,
    insertion_length: Option<NoteValue>,
    legato_gap: i64,
    overlap_gap: i64,
    remove_baked_sustain: bool,
    duration_ramp: DurationRampSettings,
    grid: Option<GridValue>,
    rulers: MidiRulers,
    cc_lane: cc_lane::CcLane,
    pub(crate) recorded_pitches: HashMap<TrackId, [bool; 128]>,
}

impl Default for MidiEditorState {
    fn default() -> Self {
        Self {
            selected: Vec::new(),
            drag: None,
            scroll: 0.0,
            clip: None,
            pinned: None,
            visible_clips: Vec::new(),
            hidden_parts: Vec::new(),
            pencil_target: None,
            velocity_drag: None,
            pencil_drag: None,
            pitch_anchor: None,
            key_name_draft: None,
            traversal: None,
            note_start_input: String::new(),
            note_start_error: None,
            band: None,
            row_height: DEFAULT_ROW_H,
            fit_pitches: false,
            flats: false,
            used_pitches_only: false,
            velocity_colors: false,
            playback_preview: false,
            audition_edits: false,
            quantize_strength: 100,
            insertion_velocity: 100,
            insertion_length: None,
            legato_gap: 0,
            overlap_gap: 0,
            remove_baked_sustain: false,
            duration_ramp: DurationRampSettings { from: TICKS_PER_QUARTER / 8, to: TICKS_PER_QUARTER / 2, curve: DurationCurve::Linear },
            grid: None,
            rulers: MidiRulers::default(),
            cc_lane: cc_lane::CcLane::default(),
            recorded_pitches: HashMap::new(),
        }
    }
}

impl MidiEditorState {
    pub(crate) fn note_readout(&self, held: u128) -> Option<String> {
        if held == 0 {
            return None;
        }
        if let Some(chord) = soundcraft_engine::cmd::held_chord_name(held, self.flats) {
            return Some(crate::localized_format!("Chord · {chord}", chord = chord));
        }
        let notes = (0..128u8)
            .filter(|pitch| held & (1u128 << pitch) != 0)
            .map(|pitch| soundcraft_midi::spelled_note_name(pitch, self.flats))
            .collect::<Vec<_>>()
            .join(" ");
        Some(crate::localized_format!("Held notes · {notes}", notes = notes))
    }

    /// Fit the displayed MIDI pitches on the next draw.
    pub fn fit_pitches(&mut self) {
        self.fit_pitches = true;
    }

    /// Change the visible parts. Keep selected notes only while their clip stays visible.
    fn switch_clips(&mut self, visible: Vec<ClipId>) -> bool {
        let primary = visible.first().copied();
        self.clip = primary;
        if self.visible_clips == visible {
            return false;
        }
        self.selected.retain(|note| visible.contains(&note.clip));
        self.pencil_target = self.pencil_target.filter(|id| visible.contains(id));
        self.drag = None;
        self.velocity_drag = None;
        self.pencil_drag = None;
        self.cc_lane.cancel();
        self.pitch_anchor = None;
        self.key_name_draft = None;
        self.traversal = None;
        self.band = None;
        self.visible_clips = visible;
        true
    }

    fn follow_edited_note(&mut self, old: NoteRef, index: usize) {
        self.traversal = None;
        let new = NoteRef { index, ..old };
        for note in self.selected.iter_mut().filter(|note| note.clip == old.clip) {
            if *note == old {
                *note = new;
            } else if (old.index < note.index) && (note.index <= index) {
                note.index -= 1;
            } else if (index <= note.index) && (note.index < old.index) {
                note.index += 1;
            }
        }
        if self.velocity_drag == Some(old) {
            self.velocity_drag = Some(new);
        }
    }

    fn preview_velocity(&self, key: NoteRef, original: u8) -> u8 {
        match &self.drag {
            Some(NoteDrag { note, edit: NoteDragEdit::Velocity(value), .. }) if *note == key => *value,
            _ => original,
        }
    }

    pub(crate) fn clear_selection(&mut self) {
        self.selected.clear();
        self.drag = None;
        self.velocity_drag = None;
        self.pencil_drag = None;
        self.pitch_anchor = None;
        self.traversal = None;
        self.band = None;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoteRef {
    pub clip: ClipId,
    pub index: usize,
}

#[derive(Debug, Clone, Copy)]
struct NoteTraversal {
    anchor: NoteRef,
    cursor: NoteRef,
}

#[derive(Debug, Clone, Copy)]
struct PencilDrag {
    clip: ClipId,
    pitch: u8,
    first_tick: i64,
    grid_ticks: i64,
    length: i64,
    velocity: u8,
}

#[derive(Debug, Clone, Copy)]
enum NoteDragEdit {
    Move { ticks: i64, semitones: i64 },
    TrimStart { ticks: i64 },
    TrimEnd { ticks: i64 },
    Velocity(u8),
}

enum NoteHit {
    LeadingEdge,
    Body,
    TrailingEdge,
}

#[derive(Debug, Clone)]
pub struct NoteDrag {
    pub note: NoteRef,
    start: egui::Pos2,
    edit: NoteDragEdit,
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

/// Explicit MIDI clip selection takes priority. With a track selection, display one
/// relevant part per selected MIDI track, retaining the existing single-clip target.
fn visible_clips(app: &SoundApp) -> Vec<ClipId> {
    if let Some(pinned) = app.midi.pinned {
        return vec![pinned];
    }
    let s = app.engine.session();
    let selected: Vec<_> = s
        .edit
        .selected_clips
        .iter()
        .copied()
        .filter(|id| s.find_clip(*id).is_some_and(|(_, clip)| matches!(clip.content, ClipContent::Midi { .. })))
        .collect();
    if !selected.is_empty() {
        return selected;
    }
    let Some(primary) = target_clip(app) else { return Vec::new() };
    let mut clips = vec![primary];
    let primary_track = s.find_clip(primary).map(|(track, _)| track);
    let selection = s.edit.selection;
    for track in s.tracks.iter().filter(|track| track.kind.is_midi() && s.edit.selected_tracks.contains(&track.id)) {
        if Some(track.id) != primary_track
            && let Some(clip) = track
                .clips()
                .iter()
                .find(|clip| clip.range().contains(selection.start) || clip.range().overlaps(&selection))
                .or_else(|| track.clips().first())
        {
            clips.push(clip.id);
        }
    }
    clips
}

struct Part<'a> {
    clip: &'a Clip,
    track: TrackId,
    track_name: &'a str,
    sequence: &'a soundcraft_midi::Sequence,
    start: i64,
    length: i64,
    color: Color32,
}

impl<'a> Part<'a> {
    fn of(session: &'a Session, id: ClipId) -> Option<Self> {
        let (track, clip) = session.find_clip(id)?;
        let ClipContent::Midi { sequence } = &clip.content else { return None };
        let start = session.tempo.samples_to_ticks(clip.start, session.sample_rate);
        let end = session.tempo.samples_to_ticks(clip.end(), session.sample_rate);
        let owner = session.track(track)?;
        let [r, g, b] = owner.color;
        Some(Self {
            clip,
            track,
            track_name: &owner.name,
            sequence,
            start,
            length: end.saturating_sub(start).max(1),
            color: Color32::from_rgb(r, g, b),
        })
    }

    fn label(&self) -> String {
        if self.track_name == self.clip.name {
            self.clip.name.clone()
        } else {
            crate::localized_format!("{track} · {clip}", track = self.track_name, clip = self.clip.name)
        }
    }
}

fn is_black(p: u8) -> bool {
    matches!(p % 12, 1 | 3 | 6 | 8 | 10)
}

/// The piano roll's geometry: where it is drawn and how ticks and pitches map onto it.
#[derive(Clone, Copy)]
struct Roll<'a> {
    parts: &'a [Part<'a>],
    origin: i64,
    source_origin: i64,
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

    fn offset(&self, part: &Part<'_>) -> i64 {
        part.start.saturating_sub(self.origin)
    }

    fn part_x(&self, part: &Part<'_>, tick: i64) -> f32 {
        self.x_of(self.offset(part).saturating_add(tick))
    }

    fn notes(&self) -> impl DoubleEndedIterator<Item = (NoteRef, &Part<'_>, &soundcraft_midi::Note)> {
        self.parts
            .iter()
            .flat_map(|part| part.sequence.notes.iter().enumerate().map(move |(index, note)| (NoteRef { clip: part.clip.id, index }, part, note)))
    }

    fn note(&self, key: NoteRef) -> Option<(&Part<'_>, &soundcraft_midi::Note)> {
        let part = self.parts.iter().find(|part| part.clip.id == key.clip)?;
        Some((part, part.sequence.notes.get(key.index)?))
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

    fn note_rect(&self, part: &Part<'_>, start: i64, length: i64, pitch: u8) -> Option<Rect> {
        let row = pitch_row(self.pitches, pitch)?;
        let end = start.saturating_add(length).min(part.length);
        if end <= start.max(0) {
            return None;
        }
        let x = self.part_x(part, start.max(0));
        let y = self.y_of_row(row);
        let right = self.part_x(part, end).max(x + 3.0).min(self.part_x(part, part.length));
        Some(Rect::from_min_max(pos2(x, y), pos2(right, y + self.row_height)))
    }

    /// The note under `pos` and the portion of its visible bar that was hit.
    fn hit(&self, pos: egui::Pos2, only: Option<ClipId>) -> Option<(NoteRef, NoteHit)> {
        self.notes().rev().filter(|(key, _, _)| only.is_none_or(|id| key.clip == id)).find_map(|(key, part, n)| {
            let r = self.note_rect(part, n.start, n.length, n.pitch)?;
            if !r.contains(pos) {
                return None;
            }
            let edge = (r.width() / 3.0).min(8.0);
            let hit = if pos.x < r.min.x + edge {
                NoteHit::LeadingEdge
            } else if pos.x > r.max.x - edge {
                NoteHit::TrailingEdge
            } else {
                NoteHit::Body
            };
            Some((key, hit))
        })
    }

    /// `tk` ticks, rounded to the grid.
    fn snap(&self, tk: f32) -> i64 {
        ((tk / self.grid_ticks as f32).round() as i64).saturating_mul(self.grid_ticks)
    }
}

fn pitch_row(pitches: &[u8], pitch: u8) -> Option<usize> {
    pitches.binary_search_by(|probe| pitch.cmp(probe)).ok()
}

struct PreviewNote {
    ticks: [f64; 2],
    pitch: u8,
}

fn playback_preview(session: &Session, parts: &[Part<'_>]) -> Vec<PreviewNote> {
    let mut notes = Vec::new();
    for part in parts {
        if let Some(track) = session.track(part.track) {
            let transform = MidiPlaybackTransform::new(session, track);
            notes.extend(transform.preview_notes(session, part.clip, &part.sequence.notes).map(|note| PreviewNote {
                ticks: [note.on, note.off].map(|sample| session.tempo.samples_to_ticks_f(sample, session.sample_rate)),
                pitch: note.pitch,
            }));
        }
    }
    notes
}

fn used_pitches(parts: &[Part<'_>], recorded: &HashMap<TrackId, [bool; 128]>, preview: &[PreviewNote]) -> Vec<u8> {
    let mut used = [false; 128];
    for part in parts {
        if let Some(recorded) = recorded.get(&part.track) {
            for (used, recorded) in used.iter_mut().zip(recorded) {
                *used |= *recorded;
            }
        }
        for note in &part.sequence.notes {
            if note.start < part.length
                && let Some(present) = used.get_mut(usize::from(note.pitch))
            {
                *present = true;
            }
        }
    }
    for note in preview {
        used[usize::from(note.pitch)] = true;
    }
    (0..=127u8).rev().filter(|pitch| used[usize::from(*pitch)]).collect()
}

fn key_name_editor(app: &mut SoundApp, ctx: &egui::Context) {
    use crate::localization::text;

    let Some(mut draft) = app.midi.key_name_draft.take() else { return };
    let session = app.engine.session_arc();
    let Some(track) = session.track(draft.track) else { return };
    let mut open = true;
    let mut apply = None;
    egui::Window::new(text("Name Piano Key")).id(egui::Id::unique("name-piano-key")).open(&mut open).resizable(false).show(ctx, |ui| {
        ui.label(&track.name);
        ui.horizontal(|ui| {
            let pitch = ui.label(text("MIDI pitch"));
            if ui.add(egui::DragValue::new(&mut draft.pitch).range(0..=127)).labelled_by(pitch.id).changed() {
                draft = KeyNameDraft::new(&session, draft.track, draft.pitch);
            }
            ui.label(soundcraft_midi::spelled_note_name(draft.pitch, app.midi.flats));
        });
        let name = ui.label(text("Piano key name"));
        ui.add(egui::TextEdit::singleline(&mut draft.name).char_limit(MAX_MIDI_KEY_NAME)).labelled_by(name.id);
        if let Some(error) = &draft.error {
            ui.colored_label(Tokens::current().rec, error);
        }
        ui.horizontal(|ui| {
            if ui.button(text("Apply Key Name")).clicked() {
                apply = Some(draft.name.trim().to_owned());
            }
            if ui.button(text("Restore Standard Name")).clicked() {
                apply = Some(String::new());
            }
        });
    });
    if let Some(name) = apply {
        match app.run("track.midi_key_name", json!({"track": draft.track.0, "pitch": draft.pitch, "name": name})) {
            Ok(_) => return,
            Err(error) => draft.error = Some(error),
        }
    }
    if open {
        app.midi.key_name_draft = Some(draft);
    }
}

fn controller_tab_lane_id() -> egui::Id {
    egui::Id::unique("visible MIDI controller lane")
}

pub(crate) fn visible_controller_tab_lane(ctx: &egui::Context) -> Option<soundcraft_engine::cmd::MidiTabLane> {
    ctx.data(|data| data.get_temp(controller_tab_lane_id()))
}

/// Draw the independent second piano roll. Its state is swapped into the shared editor while it
/// draws, so every gesture and toolbar action runs through the same tested code.
pub fn show_second(app: &mut SoundApp, ctx: &egui::Context) {
    if !app.show_midi_editor_second {
        return;
    }
    let mut open = true;
    egui::Window::new(crate::localization::text("MIDI EDITOR 2"))
        .id(egui::Id::unique("secondary-midi-editor"))
        .open(&mut open)
        .default_size(egui::vec2(760.0, 480.0))
        .resizable(true)
        .show(ctx, |ui| {
            let mut state = std::mem::take(&mut app.midi_second);
            std::mem::swap(&mut app.midi, &mut state);
            show(app, ui);
            std::mem::swap(&mut app.midi, &mut state);
            app.midi_second = state;
        });
    app.show_midi_editor_second = open;
}

pub fn show(app: &mut SoundApp, ui: &mut Ui) {
    ui.ctx().data_mut(|data| data.remove::<soundcraft_engine::cmd::MidiTabLane>(controller_tab_lane_id()));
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
    let visible = visible_clips(app);
    let clips_changed = app.midi.switch_clips(visible);
    let s = app.engine.session_arc();
    let part_choices: Vec<(ClipId, String)> =
        app.midi.visible_clips.iter().filter_map(|id| s.find_clip(*id).map(|(_, clip)| (clip.id, clip.name.clone()))).collect();
    app.midi.hidden_parts.retain(|clip| part_choices.iter().any(|(id, _)| id == clip));
    let parts: Vec<_> = app.midi.visible_clips.iter().filter(|id| !app.midi.hidden_parts.contains(id)).filter_map(|id| Part::of(&s, *id)).collect();
    let Some(primary) = parts.first() else {
        empty_state(app, ui, full, header);
        return;
    };
    let names = if parts.len() == 1 { primary.clip.name.clone() } else { parts.iter().map(Part::label).collect::<Vec<_>>().join(", ") };
    let title = crate::localized_format!(
        "{clip} · {count} notes · {selected} selected",
        clip = names,
        count = parts.iter().map(|part| part.sequence.notes.len()).sum::<usize>(),
        selected = app.midi.selected.len()
    );
    let old_height = app.midi.row_height;
    let old_focus = app.midi.used_pitches_only;
    let old_preview = app.midi.playback_preview;
    let toolbar_bottom = midi_toolbar(app, ui, header, &parts, &part_choices);
    let pencil_target = parts.iter().find(|part| Some(part.clip.id) == app.midi.pencil_target).unwrap_or(primary);
    let live = live_note_readout(app, ui, pencil_target.track);
    let title = format!("{title} · {}", crate::localization::text("Drag a note end to resize"));
    header_detail(ui, header, Some(title), live);
    let grid_ticks = grid_ticks_of(app);
    let preview = if app.midi.playback_preview { playback_preview(&s, &parts) } else { Vec::new() };
    let source_origin = parts.iter().map(|part| part.start).min().unwrap_or(primary.start);
    let mut origin = source_origin;
    let mut end = parts.iter().map(|part| part.start.saturating_add(part.length)).max().unwrap_or(origin);
    for note in &preview {
        origin = origin.min(note.ticks[0].floor() as i64);
        end = end.max(note.ticks[1].ceil() as i64);
    }
    let len_ticks = end.saturating_sub(origin).max(1);
    let roll =
        Rect::from_min_max(pos2(full.min.x + KEY_W, toolbar_bottom + app.midi.rulers.height()), pos2(full.max.x - 4.0, full.max.y - VEL_H - 4.0));
    if roll.width() <= 0.0 || roll.height() <= 0.0 {
        return;
    }
    let keys = Rect::from_min_max(pos2(full.min.x, roll.min.y), pos2(roll.min.x, roll.max.y));
    let vel = Rect::from_min_max(pos2(roll.min.x, roll.max.y + 4.0), pos2(roll.max.x, full.max.y - 2.0));
    let used = used_pitches(&parts, &app.midi.recorded_pitches, &preview);
    let pitches: Vec<u8> = if app.midi.used_pitches_only && !used.is_empty() { used.clone() } else { (0..=127).rev().collect() };
    let first = used.first().and_then(|pitch| pitch_row(&pitches, *pitch)).unwrap_or(55);
    let last = used.last().and_then(|pitch| pitch_row(&pitches, *pitch)).unwrap_or(79);
    let height = roll.height();
    let fit = std::mem::take(&mut app.midi.fit_pitches);
    if fit {
        app.midi.row_height = (height / (last - first + 1) as f32).min(MAX_ROW_H);
    }
    let row_height = app.midi.row_height;
    if fit || clips_changed || old_focus != app.midi.used_pitches_only || old_preview != app.midi.playback_preview {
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
    let g = Roll {
        parts: &parts,
        origin,
        source_origin,
        roll,
        keys,
        vel,
        px_per_tick,
        len_ticks,
        scroll: app.midi.scroll,
        grid_ticks,
        pitches: &pitches,
        row_height,
    };
    let painter = ui.painter().with_clip_rect(roll.union(keys));
    draw_piano_rulers(ui, &g, &s, toolbar_bottom, app.midi.rulers);
    let key_names = midi_key_names(&s, pencil_target.track);
    let (pitch_focused, rename) = draw_roll_background(ui, &painter, &g, &mut app.midi, &key_names);
    if let Some(pitch) = rename {
        app.midi.key_name_draft = Some(KeyNameDraft::new(&s, pencil_target.track, pitch));
    }
    draw_notes(app, &painter, &g);
    draw_playback_preview(&painter.with_clip_rect(roll), &g, &preview);
    note_pointer(app, ui, &g, pencil_target, s.edit.tool == Tool::Pencil);
    note_keys(app, ui, &g, pitch_focused);
    if app.midi.cc_lane.open {
        cc_lane::show(app, ui, &g, pencil_target, &s, s.edit.tool == Tool::Pencil);
    } else {
        velocity_lane(app, ui, &g, full.min.x + 6.0);
    }
    key_name_editor(app, ui.ctx());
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
    app.midi.note_readout(feed.held_pitches(MidiInput::of(&track.mixer.input)))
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

fn insertion_length_selector(ui: &mut Ui, length: &mut Option<NoteValue>) {
    let follow = crate::localization::text("Follow piano roll grid");
    let current = length.map_or(follow, |note| crate::localization::text(note.label()));
    let label = ui.label(crate::localization::text("New note length"));
    egui::ComboBox::from_id_salt("pencil_note_length")
        .selected_text(current)
        .show_ui(ui, |ui| {
            ui.selectable_value(length, None, follow);
            for value in NoteValue::ALL.into_iter().filter(|value| *value != NoteValue::Bar) {
                ui.selectable_value(length, Some(value), crate::localization::text(value.label()));
            }
        })
        .response
        .labelled_by(label.id);
}

fn pencil_target_selector(ui: &mut Ui, parts: &[Part<'_>], target: &mut Option<ClipId>, session: &Session) {
    if parts.len() < 2 {
        return;
    }
    let labels: Vec<_> = parts.iter().map(Part::label).collect();
    let describe = |index| {
        let label: &String = &labels[index];
        if labels.iter().filter(|other| *other == label).count() > 1 {
            let part: &Part<'_> = &parts[index];
            let at = session.format_position(part.clip.start, session.edit.main_counter);
            crate::localized_format!("{part} · {position}", part = label, position = at)
        } else {
            label.clone()
        }
    };
    let selected = parts.iter().position(|part| Some(part.clip.id) == *target).unwrap_or(0);
    let label = ui.label(crate::localization::text("Pencil target"));
    egui::ComboBox::from_id_salt("pencil_target")
        .selected_text(describe(selected))
        .show_ui(ui, |ui| {
            for (i, part) in parts.iter().enumerate() {
                if ui.selectable_label(i == selected, describe(i)).clicked() {
                    *target = Some(part.clip.id);
                }
            }
        })
        .response
        .labelled_by(label.id);
}

fn note_start_control(app: &mut SoundApp, ui: &mut Ui, parts: &[Part<'_>]) {
    let button = ui.add_enabled(!app.midi.selected.is_empty(), egui::Button::new(crate::localization::text("Set note start")).small());
    if button.clicked() {
        let first = app
            .midi
            .selected
            .iter()
            .filter_map(|key| {
                let part = parts.iter().find(|part| part.clip.id == key.clip)?;
                Some(part.start.saturating_add(part.sequence.notes.get(key.index)?.start))
            })
            .min();
        app.midi.note_start_input = first.map_or_else(String::new, |tick| {
            let position = app.engine.session().tempo.bar_beat_at_tick(tick);
            format!("{}|{}|{:03}", position.bar, position.beat, position.tick)
        });
        app.midi.note_start_error = None;
    }
    egui::Popup::menu(&button).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        let label = ui.label(crate::localization::text("Bar|Beat|Tick"));
        let field = ui.add(egui::TextEdit::singleline(&mut app.midi.note_start_input).desired_width(120.0)).labelled_by(label.id);
        if button.clicked() {
            field.request_focus();
        }
        if field.changed() {
            app.midi.note_start_error = None;
        }
        let enter = (field.has_focus() || field.lost_focus()) && ui.input(|input| input.key_pressed(egui::Key::Enter));
        if ui.button(crate::localization::text("Apply")).clicked() || enter {
            let params = json!({"start": app.midi.note_start_input});
            match apply_selected_note_edit(app, "midi.notes_set_start", params) {
                Ok(_) => ui.close(),
                Err(error) => app.midi.note_start_error = Some(error),
            }
        }
        if let Some(error) = &app.midi.note_start_error {
            ui.colored_label(Tokens::current().rec, error);
        }
    });
}

fn duration_controls(ui: &mut Ui, midi: &mut MidiEditorState) -> Option<serde_json::Value> {
    let mut operation = ui.small_button(crate::localization::text("Legato")).clicked().then(|| json!({"legato": midi.legato_gap}));
    let settings = ui.small_button(crate::localization::text("Duration settings"));
    egui::Popup::menu(&settings).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        let gap = ui.label(crate::localization::text("Gap (+) or overlap (−) in ticks"));
        ui.add(egui::DragValue::new(&mut midi.legato_gap)).labelled_by(gap.id);
        if ui.button(crate::localization::text("Apply Legato")).clicked() {
            operation = Some(json!({"legato": midi.legato_gap}));
            ui.close();
        }
        ui.separator();
        let gap = ui.label(crate::localization::text("Same-pitch overlap gap (ticks)"));
        ui.add(egui::DragValue::new(&mut midi.overlap_gap).range(0..=i64::MAX)).labelled_by(gap.id);
        if ui.button(crate::localization::text("Trim same-pitch overlaps")).clicked() {
            operation = Some(json!({"remove_overlap": midi.overlap_gap}));
            ui.close();
        }
        ui.separator();
        let ramp = &mut midi.duration_ramp;
        let start = ui.label(crate::localization::text("Start length (ticks)"));
        ui.add(egui::DragValue::new(&mut ramp.from).range(1..=i64::MAX)).labelled_by(start.id);
        let end = ui.label(crate::localization::text("End length (ticks)"));
        ui.add(egui::DragValue::new(&mut ramp.to).range(1..=i64::MAX)).labelled_by(end.id);
        ui.label(crate::localization::text("Duration ramp curve"));
        ui.horizontal(|ui| {
            for value in DurationCurve::ALL {
                ui.radio_value(&mut ramp.curve, value, crate::localization::text(value.label()));
            }
        });
        if ui.button(crate::localization::text("Apply duration ramp")).clicked() {
            operation = Some(json!({"ramp": {"from": ramp.from, "to": ramp.to, "curve": ramp.curve.id()}}));
            ui.close();
        }
        ui.separator();
        ui.checkbox(&mut midi.remove_baked_sustain, crate::localization::text("Remove converted sustain events"));
        if ui.button(crate::localization::text("Convert sustain to note lengths")).clicked() {
            operation = Some(json!({"sustain": {"remove_processed": midi.remove_baked_sustain}}));
            ui.close();
        }
    });
    operation
}

fn select_chord_voice(notes: &mut [(i64, u8, NoteRef)], highest: bool) -> Vec<NoteRef> {
    notes.sort_by_key(|&(start, pitch, _)| (start, pitch));
    let mut selected = Vec::new();
    for chord in notes.chunk_by(|a, b| a.0 == b.0).filter(|group| group.len() > 1) {
        let extreme = if highest { chord.last() } else { chord.first() };
        if let Some(&(_, pitch, _)) = extreme {
            selected.extend(chord.iter().filter(|note| note.1 == pitch).map(|note| note.2));
        }
    }
    selected
}

/// Piano-roll edit operations and display controls.
fn midi_toolbar(app: &mut SoundApp, ui: &mut Ui, header: Rect, parts: &[Part<'_>], part_choices: &[(ClipId, String)]) -> f32 {
    let bar = Rect::from_min_max(pos2(header.min.x + 6.0, header.max.y), pos2(header.max.x - 6.0, ui.max_rect().max.y));
    let mut tb = ui.new_child(egui::UiBuilder::new().id_salt("midi_toolbar").max_rect(bar).layout(egui::Layout::top_down(egui::Align::Min)));
    let mut op = None;
    let mut duplicate = None;
    let mut velocity = None;
    let mut chord_voice = None;
    tb.horizontal_wrapped(|ui| {
        if part_choices.len() > 1 {
            ui.menu_button(crate::localization::text("MIDI Parts"), |ui| {
                for (clip, name) in part_choices {
                    let mut shown = !app.midi.hidden_parts.contains(clip);
                    if ui.checkbox(&mut shown, name).changed() {
                        if shown {
                            app.midi.hidden_parts.retain(|id| id != clip);
                        } else if !app.midi.hidden_parts.contains(clip) {
                            app.midi.hidden_parts.push(*clip);
                        }
                    }
                }
            });
        }
        grid_selector(ui, &mut app.midi.grid);
        if ui.small_button(crate::localization::text("Quantize")).on_hover_text(crate::localization::text("Quantize to the grid")).clicked() {
            op = Some(("event.quantize", json!({"grid": grid_ticks_of(app), "strength": app.midi.quantize_strength})));
        }
        let strength = ui.label(crate::localization::text("Quantize strength"));
        ui.add(egui::DragValue::new(&mut app.midi.quantize_strength).range(0..=100).suffix("%")).labelled_by(strength.id);
        ui.separator();
        if ui.small_button(crate::localization::text("Vel −10")).clicked() {
            velocity = Some(-10);
        }
        if ui.small_button(crate::localization::text("Vel +10")).clicked() {
            velocity = Some(10);
        }
        if let Some(params) = duration_controls(ui, &mut app.midi) {
            op = Some(("event.change_duration", params));
        }
        ui.add_enabled_ui(!app.midi.selected.is_empty(), |ui| {
            ui.menu_button(crate::localization::text("Duplicate notes"), |ui| {
                for (semitones, label, shortcut) in [(12, "Octave up", "Alt+Shift+PageUp"), (-12, "Octave down", "Alt+Shift+PageDown")] {
                    let shortcut = crate::shortcuts::display_shortcut(shortcut, ui.ctx().os().is_mac());
                    if ui.add(egui::Button::new(crate::localization::text(label)).shortcut_text(shortcut)).clicked() {
                        duplicate = Some(semitones);
                        ui.close();
                    }
                }
            });
        });
        ui.menu_button(crate::localization::text("Select chord voice"), |ui| {
            for (highest, label) in [(true, "Highest notes"), (false, "Lowest notes")] {
                if ui.button(crate::localization::text(label)).clicked() {
                    chord_voice = Some(highest);
                    ui.close();
                }
            }
        });
        note_start_control(app, ui, parts);
        ui.separator();
        pencil_target_selector(ui, parts, &mut app.midi.pencil_target, app.engine.session());
        insertion_length_selector(ui, &mut app.midi.insertion_length);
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
            ui.checkbox(&mut app.midi.audition_edits, crate::localization::text("Audition note edits"))
                .on_hover_text(crate::localization::text("Preview edits through the track instrument while stopped."));
            if ui.button(crate::localization::text("Name Piano Key…")).clicked()
                && let Some(part) = parts.iter().find(|part| Some(part.clip.id) == app.midi.pencil_target).or_else(|| parts.first())
            {
                app.midi.key_name_draft = Some(KeyNameDraft::new(app.engine.session(), part.track, app.midi.pitch_anchor.unwrap_or(60)));
                ui.close();
            }
            if ui.checkbox(&mut app.midi.cc_lane.open, crate::localization::text("Show MIDI controller lane")).changed() {
                app.midi.cc_lane.cancel();
            }
            ui.checkbox(&mut app.midi.flats, crate::localization::text("Spell notes with flats"));
            ui.checkbox(&mut app.midi.used_pitches_only, crate::localization::text("Show used pitches only"));
            ui.checkbox(&mut app.midi.velocity_colors, crate::localization::text("Color notes by velocity"));
            ui.checkbox(&mut app.midi.playback_preview, crate::localization::text("Show real-time note changes"))
                .on_hover_text(crate::localization::text("Outlines show playback positions. Edit the filled source notes."));
            ui.separator();
            ui.checkbox(&mut app.midi.rulers.bars, crate::localization::text("Show piano roll bars and beats"));
            ui.checkbox(&mut app.midi.rulers.tempo, crate::localization::text("Show piano roll tempo"));
            ui.checkbox(&mut app.midi.rulers.meter, crate::localization::text("Show piano roll meter"));
        });
    });
    if let Some(highest) = chord_voice {
        let mut notes: Vec<_> = parts
            .iter()
            .flat_map(|part| {
                part.sequence.notes.iter().enumerate().filter_map(|(index, note)| {
                    (note.start < part.length && note.end() > 0).then_some((
                        part.start.saturating_add(note.start),
                        note.pitch,
                        NoteRef { clip: part.clip.id, index },
                    ))
                })
            })
            .collect();
        app.midi.clear_selection();
        app.midi.selected = select_chord_voice(&mut notes, highest);
    }
    if let Some(add) = velocity {
        if app.midi.selected.is_empty() {
            op = Some(("event.change_velocity", json!({"add": add})));
        } else {
            let _ = apply_selected_note_edit(app, "event.change_velocity", json!({"add": add, "humanize": 0}));
        }
    }
    if let Some((id, mut params)) = op {
        params["clips"] = json!(parts.iter().map(|part| part.clip.id.0).collect::<Vec<_>>());
        if app.run(id, params).is_ok() {
            app.midi.clear_selection();
        }
    }
    if let Some(semitones) = duplicate {
        let _ = apply_selected_note_edit(app, "midi.notes_duplicate", json!({"semitones": semitones}));
    }
    tb.min_rect().bottom() + 3.0
}

/// The piano roll's local rulers use the same musical origin as its notes.
fn draw_piano_rulers(ui: &mut Ui, g: &Roll<'_>, session: &Session, mut top: f32, rulers: MidiRulers) {
    let tokens = Tokens::current();
    let mut row = |ui: &mut Ui, label| {
        let body = Rect::from_min_size(pos2(g.roll.left(), top), vec2(g.roll.width(), RULER_H));
        let title = Rect::from_min_max(pos2(g.keys.left(), top), pos2(body.left(), body.bottom()));
        ui.painter().rect_filled(body, 0.0, tokens.ruler_bg);
        ui.painter().rect_filled(title, 0.0, tokens.ruler_label_bg);
        ui.place(
            title.shrink2(vec2(3.0, 0.0)),
            egui::Label::new(egui::RichText::new(crate::localization::text(label)).font(bold(10.0)).color(tokens.ruler_text)).truncate(),
        );
        top += RULER_H;
        body
    };
    if rulers.bars {
        let body = row(ui, "Bars");
        draw_bar_labels(ui, g, &session.tempo, body);
    }
    if rulers.tempo {
        let body = row(ui, "Tempo");
        let changes = session.tempo.tempos();
        let start = changes.partition_point(|event| event.tick <= g.origin).saturating_sub(1);
        let labels = changes.iter().skip(start).map(|event| {
            let bpm = (event.bpm * 100.0).round() / 100.0;
            (event.tick, crate::localized_format!("{bpm} BPM", bpm = bpm))
        });
        draw_change_labels(ui, g, body, tokens.tempo_ruler, labels);
    }
    if rulers.meter {
        let body = row(ui, "Meter");
        let changes = session.tempo.meters();
        let start = changes.partition_point(|event| event.tick <= g.origin).saturating_sub(1);
        let labels = changes.iter().skip(start).map(|event| (event.tick, format!("{}/{}", event.numerator, event.denominator)));
        draw_change_labels(ui, g, body, tokens.meter_ruler, labels);
    }
}

fn draw_bar_labels(ui: &mut Ui, g: &Roll<'_>, tempo: &soundcraft_time::TempoMap, row: Rect) {
    let tokens = Tokens::current();
    let end = g.origin.saturating_add(g.len_ticks);
    let mut bar = tempo.bar_beat_at_tick(g.origin).bar;
    let label_step = (56.0 / g.px_per_tick).ceil() as i64;
    loop {
        let tick = tempo.bar_start_tick(bar);
        if tick >= end {
            break;
        }
        let x = g.x_of(tick.saturating_sub(g.origin).max(0));
        ruler_mark(ui, row, x, tokens.ruler_tick, bar.to_string());
        let meter = tempo.meter_at_tick(tick);
        let beat_ticks = meter.ticks_per_beat();
        if beat_ticks as f32 * g.px_per_tick >= 12.0 {
            let stop = tempo.bar_start_tick(bar.saturating_add(1)).min(end);
            for beat in 1..i64::from(meter.numerator) {
                let at = tick.saturating_add(beat_ticks.saturating_mul(beat));
                if at >= stop {
                    break;
                }
                if at >= g.origin {
                    let x = g.x_of(at.saturating_sub(g.origin));
                    ui.painter().line_segment([pos2(x, row.bottom() - 4.0), pos2(x, row.bottom())], Stroke::new(1.0, tokens.ruler_tick));
                }
            }
        }
        let sample = tick.max(g.origin).saturating_add(label_step.max(1));
        let next = tempo.bar_beat_at_tick(sample).bar.max(bar.saturating_add(1));
        if next <= bar {
            break;
        }
        bar = next;
    }
}

fn draw_change_labels(ui: &mut Ui, g: &Roll<'_>, row: Rect, accent: Color32, changes: impl Iterator<Item = (i64, String)>) {
    let end = g.origin.saturating_add(g.len_ticks);
    let mut last_mark = f32::NEG_INFINITY;
    let mut last_label = f32::NEG_INFINITY;
    for (tick, label) in changes.take_while(|(tick, _)| *tick < end) {
        let x = g.x_of(tick.saturating_sub(g.origin).max(0));
        if x - last_label >= 54.0 {
            ruler_mark(ui, row, x, accent, label);
            last_mark = x;
            last_label = x;
        } else if x - last_mark >= 2.0 {
            ruler_tick(ui, row, x, accent);
            last_mark = x;
        }
    }
}

fn ruler_tick(ui: &Ui, row: Rect, x: f32, accent: Color32) {
    ui.painter().with_clip_rect(row).line_segment([pos2(x, row.top() + 2.0), pos2(x, row.bottom() - 2.0)], Stroke::new(1.0, accent));
}

fn ruler_mark(ui: &mut Ui, row: Rect, x: f32, accent: Color32, label: String) {
    ruler_tick(ui, row, x, accent);
    if x + 5.0 < row.right() {
        let label_rect = Rect::from_min_max(pos2(x + 4.0, row.top()), pos2((x + 58.0).min(row.right()), row.bottom()));
        let label = egui::RichText::new(label).font(regular(10.0)).color(Tokens::current().ruler_text);
        ui.place(label_rect, egui::Label::new(label).truncate());
    }
}

/// Background rows, piano keys and the grid.
fn draw_roll_background(
    ui: &Ui,
    painter: &egui::Painter,
    g: &Roll<'_>,
    state: &mut MidiEditorState,
    key_names: &BTreeMap<u8, &str>,
) -> (bool, Option<u8>) {
    let Roll { roll, keys, px_per_tick, len_ticks, grid_ticks, row_height, pitches, .. } = *g;
    let mut pitch_focused = false;
    let mut rename = None;
    let mut selected_pitches = [false; 128];
    for (_, note) in state.selected.iter().filter_map(|key| g.note(*key)) {
        if let Some(selected) = selected_pitches.get_mut(usize::from(note.pitch)) {
            *selected = true;
        }
    }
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
        let custom = key_names.get(&pitch).copied();
        let name = custom.map(str::to_owned).unwrap_or_else(|| soundcraft_midi::spelled_note_name(pitch, state.flats));
        let response = ui.interact(key.intersect(keys), ui.scope_id().with(("pitch", pitch)), Sense::click());
        if response.secondary_clicked() {
            rename = Some(pitch);
        }
        if response.clicked() {
            let anchor = if ui.input(|input| input.modifiers.shift) { state.pitch_anchor.unwrap_or(pitch) } else { pitch };
            let range = anchor.min(pitch)..=anchor.max(pitch);
            state.pitch_anchor = Some(anchor);
            state.traversal = None;
            state.selected =
                g.notes().filter(|(_, part, note)| note.start < part.length && range.contains(&note.pitch)).map(|(key, _, _)| key).collect();
            response.request_focus();
        }
        let selected = selected_pitches[usize::from(pitch)];
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, &name));
        let focused = response.has_focus();
        pitch_focused |= focused;
        if selected || focused {
            painter.rect_stroke(
                key.shrink2(vec2(0.5, (row_height / 4.0).min(0.5))),
                1.0,
                Stroke::new(if focused { 2.0 } else { 1.0 }, if black { Color32::WHITE } else { Color32::BLACK }),
                StrokeKind::Inside,
            );
        }
        if row_height >= 8.0 {
            let font = regular(row_height.mul_add(0.5, 3.5).min(12.0));
            let color = if black { Color32::from_gray(220) } else { Color32::from_gray(40) };
            if let Some(custom) = custom {
                let galley = egui::WidgetText::from(custom).into_galley(ui, Some(egui::TextWrapMode::Truncate), key.width() - 6.0, font);
                let pos = pos2(key.right() - 3.0 - galley.size().x, key.center().y - galley.size().y * 0.5);
                painter.with_clip_rect(key.intersect(keys)).galley(pos, galley, color);
            } else {
                painter.text(pos2(key.max.x - 3.0, key.center().y), Align2::RIGHT_CENTER, &name, font, color);
            }
        }
        if row_height < 8.0 || custom.is_some() {
            response.on_hover_text_at_pointer(name);
        }
        if pitch % 12 == 0 {
            painter
                .line_segment([pos2(roll.min.x, y + row_height), pos2(roll.max.x, y + row_height)], Stroke::new(1.0, Color32::from_rgb(64, 64, 68)));
        }
    }
    // Grid.
    let step = grid_stride(grid_ticks, px_per_tick);
    let offset = g.source_origin.saturating_sub(g.origin);
    let mut tick = offset.rem_euclid(step);
    while tick <= len_ticks {
        let bar = (tick - offset) % (TICKS_PER_QUARTER * 4) == 0;
        let x = g.x_of(tick);
        painter.line_segment(
            [pos2(x, roll.min.y), pos2(x, roll.max.y)],
            Stroke::new(1.0, if bar { Color32::from_rgb(80, 80, 86) } else { Color32::from_rgb(50, 50, 54) }),
        );
        let Some(next) = tick.checked_add(step) else { break };
        tick = next;
    }
    (pitch_focused, rename)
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
fn draw_notes(app: &SoundApp, painter: &egui::Painter, g: &Roll<'_>) {
    let row_height = g.row_height;
    let theme = Tokens::current();
    for (key, part, note) in g.notes() {
        let (mut start, mut length, mut pitch) = (note.start, note.length, note.pitch);
        let selected = app.midi.selected.contains(&key);
        if selected && let Some(drag) = &app.midi.drag {
            match drag.edit {
                NoteDragEdit::TrimStart { ticks } => {
                    let end = note.end();
                    start = start.saturating_add(ticks);
                    length = end.saturating_sub(start).max(1);
                }
                NoteDragEdit::TrimEnd { ticks } => length = length.saturating_add(ticks).max(1),
                NoteDragEdit::Move { ticks, semitones } => {
                    start = start.saturating_add(ticks).max(0);
                    pitch = i64::from(pitch).saturating_add(semitones).clamp(0, 127) as u8;
                }
                NoteDragEdit::Velocity(_) => {}
            }
        }
        let Some(rect) = g.note_rect(part, start, length, pitch) else { continue };
        let rect = rect.shrink2(vec2(0.0, (row_height / 4.0).min(1.0)));
        let amount = f32::from(app.midi.preview_velocity(key, note.velocity)) / 127.0;
        let fill = if note.muted {
            Color32::TRANSPARENT
        } else if app.midi.velocity_colors {
            theme.midi_velocity_low.lerp_to_gamma(theme.midi_velocity_high, amount)
        } else if selected {
            Color32::WHITE
        } else {
            let base = part.color;
            let k = 0.45 + 0.55 * amount;
            Color32::from_rgb((f32::from(base.r()) * k) as u8, (f32::from(base.g()) * k) as u8, (f32::from(base.b()) * k) as u8)
        };
        let border = if selected && (note.muted || app.midi.velocity_colors) {
            Color32::WHITE
        } else if note.muted {
            part.color
        } else {
            Color32::BLACK
        };
        painter.rect(rect, 2.0, fill, Stroke::new((row_height / 4.0).min(1.0), border), StrokeKind::Inside);
    }
}

fn draw_playback_preview(painter: &egui::Painter, g: &Roll<'_>, notes: &[PreviewNote]) {
    let stroke = Stroke::new((g.row_height / 4.0).min(1.5), Tokens::current().accent);
    for note in notes {
        let Some(row) = pitch_row(g.pitches, note.pitch) else { continue };
        let [left, right] = note.ticks.map(|tick| g.roll.left() + (tick - g.origin as f64) as f32 * g.px_per_tick);
        let top = g.y_of_row(row);
        let rect = Rect::from_min_max(pos2(left, top), pos2(right.max(left + 3.0), top + g.row_height)).shrink2(vec2(0.0, stroke.width));
        if rect.intersects(g.roll) {
            painter.rect_stroke(rect, 2.0, stroke, StrokeKind::Inside);
        }
    }
}

pub(crate) fn selected_parts(selected: &[NoteRef]) -> Vec<serde_json::Value> {
    let mut grouped: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
    for note in selected {
        grouped.entry(note.clip.0).or_default().push(note.index);
    }
    grouped.into_iter().map(|(clip, indices)| json!({"clip": clip, "indices": indices})).collect()
}

pub(crate) fn apply_selected_note_edit(app: &mut SoundApp, command: &str, mut params: serde_json::Value) -> Result<serde_json::Value, String> {
    params["parts"] = json!(selected_parts(&app.midi.selected));
    let result = app.run(command, params)?;
    follow_note_edit_parts(app, &result);
    Ok(result)
}

fn follow_note_edit_parts(app: &mut SoundApp, result: &serde_json::Value) {
    // These edits can re-sort each sequence. Follow the note indices returned for each clip.
    app.midi.traversal = None;
    app.midi.selected = note_refs_from_parts(result);
}

pub(crate) fn note_refs_from_parts(result: &serde_json::Value) -> Vec<NoteRef> {
    result["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|part| {
            let clip = part["clip"].as_u64().map(ClipId);
            part["indices"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(move |index| Some(NoteRef { clip: clip?, index: usize::try_from(index.as_u64()?).ok()? }))
        })
        .collect()
}

fn note_menu(app: &mut SoundApp, ui: &Ui, g: &Roll<'_>, response: &egui::Response, only: Option<ClipId>) {
    let menu = response.id.with("note_menu");
    if response.secondary_clicked() {
        let candidate = response.interact_pointer_pos().and_then(|pos| {
            let (key, _) = g.hit(pos, only)?;
            let (part, note) = g.note(key)?;
            let timeline_offset = ((pos.x - g.roll.min.x) / g.px_per_tick).round() as i64;
            let tick = timeline_offset.saturating_sub(g.offset(part));
            let split = (tick > note.start && tick < note.end() && tick < part.length).then_some(tick);
            Some((key, split))
        });
        ui.ctx().data_mut(|data| data.insert_temp(menu, candidate));
    }
    let candidate = ui.ctx().data(|data| data.get_temp::<Option<(NoteRef, Option<i64>)>>(menu)).flatten();
    if let Some((key, split)) = candidate
        && let Some((_, note)) = g.note(key)
    {
        response.context_menu(|ui| {
            let label = if note.muted { "Unmute note" } else { "Mute note" };
            if ui.button(crate::localization::text(label)).clicked() {
                let params = json!({"clip": key.clip.0, "index": key.index, "muted": !note.muted});
                let _ = app.run("midi.note_edit", params);
                ui.close();
            }
            if let Some(tick) = split
                && ui.button(crate::localization::text("Split note here")).clicked()
            {
                let params = json!({"clip": key.clip.0, "index": key.index, "at_ticks": tick});
                if let Ok(result) = app.run("midi.note_split", params) {
                    app.midi.clear_selection();
                    follow_note_edit_parts(app, &result);
                }
                ui.close();
            }
        });
    }
}

fn pencil_note_timing(tick: i64, offset: i64, grid_ticks: i64, length: Option<NoteValue>) -> (i64, i64) {
    let start = (tick / grid_ticks * grid_ticks).saturating_sub(offset).max(0);
    (start, length.map_or(grid_ticks, NoteValue::ticks))
}

/// Pointer interaction on the roll: note and band selection, drags and clicks.
fn note_pointer(app: &mut SoundApp, ui: &mut Ui, g: &Roll<'_>, target: &Part<'_>, pencil: bool) {
    let Roll { roll, px_per_tick, grid_ticks, .. } = *g;
    let only = pencil.then_some(target.clip.id);
    let resp = ui.interact(roll, ui.scope_id().with("midi_roll"), Sense::click_and_drag());
    note_menu(app, ui, g, &resp, only);
    let velocity_modifier = ui.input(|input| input.modifiers.alt && !input.modifiers.ctrl && !input.modifiers.command);
    let adjusting_velocity = app.midi.drag.as_ref().is_some_and(|drag| matches!(drag.edit, NoteDragEdit::Velocity(_)));
    let hover = resp.hover_pos().and_then(|p| g.hit(p, only));
    if adjusting_velocity || (velocity_modifier && hover.is_some()) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
    }
    if resp.drag_started_by(egui::PointerButton::Primary)
        && let Some(p) = ui.input(|input| input.pointer.press_origin()).or_else(|| resp.interact_pointer_pos())
    {
        app.midi.pitch_anchor = None;
        app.midi.traversal = None;
        if let Some((note, edge)) = g.hit(p, only) {
            if !app.midi.selected.contains(&note) {
                app.midi.selected = vec![note];
            }
            let edit = if velocity_modifier && let Some((_, source)) = g.note(note) {
                NoteDragEdit::Velocity(source.velocity)
            } else {
                match edge {
                    NoteHit::LeadingEdge => NoteDragEdit::TrimStart { ticks: 0 },
                    NoteHit::TrailingEdge => NoteDragEdit::TrimEnd { ticks: 0 },
                    NoteHit::Body => NoteDragEdit::Move { ticks: 0, semitones: 0 },
                }
            };
            app.midi.drag = Some(NoteDrag { note, start: p, edit });
        } else if pencil {
            let tick = ((p.x - roll.min.x) / px_per_tick) as i64;
            let offset = g.offset(target);
            if (offset..offset.saturating_add(target.length)).contains(&tick)
                && let Some(pitch) = g.pitch_at(p.y)
            {
                app.midi.selected.clear();
                let (_, length) = pencil_note_timing(tick, offset, grid_ticks, app.midi.insertion_length);
                app.midi.pencil_drag =
                    Some(PencilDrag { clip: target.clip.id, pitch, first_tick: tick, grid_ticks, length, velocity: app.midi.insertion_velocity });
            }
        } else {
            app.midi.band = Some(p);
        }
    }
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
            app.midi.selected = g
                .notes()
                .filter(|(_, part, note)| g.note_rect(part, note.start, note.length, note.pitch).is_some_and(|rect| rect.intersects(band)))
                .map(|(key, _, _)| key)
                .collect();
            app.midi.band = None;
        }
    }
    update_pencil_drag(app, ui, g, &resp);
    update_note_drag(app, ui.ctx(), g, &resp);
    if !adjusting_velocity && (!velocity_modifier || app.midi.drag.is_some()) {
        draw_trim_feedback(app, ui, g, hover);
    }
    if resp.clicked()
        && let Some(p) = resp.interact_pointer_pos()
    {
        app.midi.pitch_anchor = None;
        app.midi.traversal = None;
        if let Some((note, _)) = g.hit(p, only) {
            if ui.input(|input| input.modifiers.shift) {
                if !app.midi.selected.contains(&note) {
                    app.midi.selected.push(note);
                }
            } else {
                app.midi.selected = vec![note];
            }
        } else {
            if pencil && let Some(pitch) = g.pitch_at(p.y) {
                let tick = ((p.x - roll.min.x) / px_per_tick) as i64;
                let offset = g.offset(target);
                if (offset..offset.saturating_add(target.length)).contains(&tick) {
                    let (start, length) = pencil_note_timing(tick, offset, grid_ticks, app.midi.insertion_length);
                    let velocity = app.midi.insertion_velocity;
                    if app
                        .run(
                            "midi.note_add",
                            json!({"clip": target.clip.id.0, "pitch": pitch, "start_ticks": start, "length_ticks": length, "velocity": velocity}),
                        )
                        .is_ok()
                    {
                        audition_note_edit(app, ui.ctx(), target.track, pitch, velocity);
                    }
                }
            }
            app.midi.selected.clear();
        }
    }
}

fn pencil_drag_span(first: i64, last: i64, offset: i64, length: i64, grid: i64) -> (i64, u64) {
    let last_in_clip = offset.saturating_add(length.saturating_sub(1));
    let first = first.clamp(offset, last_in_clip).div_euclid(grid);
    let last = last.clamp(offset, last_in_clip).div_euclid(grid);
    (first.min(last).saturating_mul(grid).saturating_sub(offset), first.abs_diff(last).saturating_add(1))
}

fn update_pencil_drag(app: &mut SoundApp, ui: &Ui, g: &Roll<'_>, response: &egui::Response) {
    let Some(drag) = app.midi.pencil_drag else { return };
    if !response.drag_started() && !response.dragged() && !response.drag_stopped() {
        app.midi.pencil_drag = None;
        return;
    }
    let Some(part) = g.parts.iter().find(|part| part.clip.id == drag.clip) else {
        app.midi.pencil_drag = None;
        return;
    };
    let Some(pos) = response.interact_pointer_pos().or_else(|| ui.ctx().pointer_latest_pos()) else {
        if response.drag_stopped() {
            app.midi.pencil_drag = None;
        }
        return;
    };
    let tick = ((pos.x - g.roll.min.x) / g.px_per_tick) as i64;
    let (first, count) = pencil_drag_span(drag.first_tick, tick, g.offset(part), part.length, drag.grid_ticks);
    if response.drag_stopped() {
        app.midi.pencil_drag = None;
        if app
            .run(
                "midi.notes_paint",
                json!({
                    "clip": drag.clip.0, "pitch": drag.pitch, "start_ticks": first, "count": count,
                    "step_ticks": drag.grid_ticks, "length_ticks": drag.length, "velocity": drag.velocity,
                }),
            )
            .is_ok()
        {
            audition_note_edit(app, ui.ctx(), part.track, drag.pitch, drag.velocity);
        }
    } else {
        let preview_step = (2.0 / (g.px_per_tick * drag.grid_ticks as f32)).ceil().max(1.0) as usize;
        let painter = ui.painter().with_clip_rect(g.roll);
        for index in (0..count).step_by(preview_step) {
            let start = first.saturating_add((index as i64).saturating_mul(drag.grid_ticks)).max(0);
            if let Some(rect) = g.note_rect(part, start, drag.length, drag.pitch) {
                painter.rect_filled(rect, 2.0, part.color.gamma_multiply(0.5));
            }
        }
    }
}

/// A shaped bracket marks the active trim end independently of colour.
fn draw_trim_feedback(app: &SoundApp, ui: &Ui, g: &Roll<'_>, hover: Option<(NoteRef, NoteHit)>) {
    let target = match &app.midi.drag {
        Some(drag) => match drag.edit {
            NoteDragEdit::TrimStart { ticks } => Some((drag.note, NoteHit::LeadingEdge, ticks)),
            NoteDragEdit::TrimEnd { ticks } => Some((drag.note, NoteHit::TrailingEdge, ticks)),
            _ => None,
        },
        None if app.midi.band.is_none() && app.midi.pencil_drag.is_none() => hover.map(|(note, end)| (note, end, 0)),
        None => None,
    };
    let Some((key, end, ticks)) = target else { return };
    let Some((part, note)) = g.note(key) else { return };
    let (start, length) = match end {
        NoteHit::LeadingEdge => (note.start.saturating_add(ticks), note.length.saturating_sub(ticks)),
        NoteHit::TrailingEdge => (note.start, note.length.saturating_add(ticks)),
        NoteHit::Body => return,
    };
    let Some(rect) = g.note_rect(part, start, length, note.pitch) else { return };
    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    let (x, inward) = if matches!(end, NoteHit::LeadingEdge) { (rect.left(), 1.0) } else { (rect.right(), -1.0) };
    let arm = x + (rect.width() / 2.0).min(4.0) * inward;
    let points = vec![pos2(arm, rect.top()), pos2(x, rect.top()), pos2(x, rect.bottom()), pos2(arm, rect.bottom())];
    let t = Tokens::current();
    let painter = ui.painter().with_clip_rect(g.roll);
    painter.add(Shape::line(points.clone(), Stroke::new(4.0, t.window_bg)));
    painter.add(Shape::line(points, Stroke::new(2.0, t.text)));
}

/// Limit a shared trim to the tightest selected note without widening existing overlaps.
fn trim_delta(g: &Roll<'_>, selected: &[NoteRef], ticks: i64, leading: bool) -> i64 {
    selected.iter().fold(ticks, |delta, &key| {
        let Some((part, note)) = g.note(key) else { return delta };
        let (mut lo, mut hi) = (0, i64::MAX);
        for (index, other) in part.sequence.notes.iter().enumerate() {
            if index == key.index || other.pitch != note.pitch || other.channel != note.channel {
                continue;
            }
            if other.start < note.start {
                lo = lo.max(other.end());
                if other.end() > note.end() {
                    hi = hi.min(note.end());
                }
            } else {
                hi = hi.min(other.start);
            }
        }
        let length = note.length.max(1);
        let shrink = length - g.grid_ticks.min(length).max(1);
        if leading {
            delta.clamp(lo.min(note.start).saturating_sub(note.start), shrink)
        } else {
            delta.clamp(-shrink, hi.max(note.end()).saturating_sub(note.end()))
        }
    })
}

fn update_note_drag(app: &mut SoundApp, ctx: &egui::Context, g: &Roll<'_>, resp: &egui::Response) {
    if (resp.dragged() || resp.drag_stopped())
        && let (Some(drag), Some(p)) = (&mut app.midi.drag, resp.interact_pointer_pos())
    {
        let ticks = g.snap((p.x - drag.start.x) / g.px_per_tick);
        match &mut drag.edit {
            NoteDragEdit::Move { ticks: delta, semitones } => {
                *delta = ticks;
                if let Some(earliest) = app.midi.selected.iter().filter_map(|key| g.note(*key)).map(|(_, note)| note.start).min() {
                    *delta = ticks.max(0i64.saturating_sub(earliest).min(0));
                }
                if let Some((_, note)) = g.note(drag.note)
                    && let Some(row) = pitch_row(g.pitches, note.pitch)
                {
                    let offset = ((p.y - drag.start.y) / g.row_height).round() as isize;
                    let pitch = g.pitches[row.saturating_add_signed(offset).min(g.pitches.len() - 1)];
                    *semitones = i64::from(pitch) - i64::from(note.pitch);
                }
            }
            NoteDragEdit::TrimStart { ticks: delta } => {
                *delta = trim_delta(g, &app.midi.selected, ticks, true);
            }
            NoteDragEdit::TrimEnd { ticks: delta } => {
                *delta = trim_delta(g, &app.midi.selected, ticks, false);
            }
            NoteDragEdit::Velocity(value) => {
                if let Some((_, note)) = g.note(drag.note) {
                    let dragged_up = drag.start.y - p.y;
                    *value = (f32::from(note.velocity) + dragged_up).round().clamp(1.0, 127.0) as u8;
                }
            }
        }
    }
    if resp.drag_stopped()
        && let Some(drag) = app.midi.drag.take()
    {
        let Some((part, note)) = g.note(drag.note) else { return };
        let (mut pitch, mut velocity) = (note.pitch, note.velocity);
        let result = match drag.edit {
            NoteDragEdit::Move { ticks, semitones } if ticks != 0 || semitones != 0 => {
                pitch = i64::from(pitch).saturating_add(semitones).clamp(0, 127) as u8;
                apply_selected_note_edit(app, "midi.notes_move", json!({"ticks": ticks, "semitones": semitones}))
            }
            NoteDragEdit::TrimStart { ticks } if ticks != 0 => apply_selected_note_edit(app, "midi.notes_trim_start", json!({"ticks": ticks})),
            NoteDragEdit::TrimEnd { ticks } if ticks != 0 => apply_selected_note_edit(app, "midi.notes_trim_end", json!({"ticks": ticks})),
            NoteDragEdit::Velocity(value) if velocity != value => {
                velocity = value;
                let params = json!({"clip": drag.note.clip.0, "index": drag.note.index, "velocity": value});
                let result = app.run("midi.note_edit", params);
                if let Ok(result) = &result {
                    follow_edit_result(app, drag.note, result);
                }
                result
            }
            _ => return,
        };
        if result.is_ok() {
            audition_note_edit(app, ctx, part.track, pitch, velocity);
        }
    }
}

fn audition_note_edit(app: &SoundApp, _ctx: &egui::Context, track: TrackId, pitch: u8, velocity: u8) {
    if !app.midi.audition_edits
        || app.engine.transport.playing
        || app.engine.transport.recording
        || !app.engine.session().track(track).is_some_and(|track| track.instrument.is_some() && !track.inactive)
    {
        return;
    }
    #[cfg(test)]
    _ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<Vec<(TrackId, u8, u8)>>(egui::Id::unique("piano roll audition requests")).push((track, pitch, velocity));
    });
    if let Some(player) = &app.player {
        player.audition_note(track, pitch, velocity);
    }
}

/// Navigate notes in time, with pitch and clip identity breaking simultaneous-onset ties.
fn traverse_notes(state: &mut MidiEditorState, g: &Roll<'_>, forward: bool, extend: bool) {
    let mut events: Vec<_> = g
        .notes()
        .filter(|(_, part, note)| note.start < part.length && note.end() > 0)
        .map(|(key, part, note)| (part.start.saturating_add(note.start), note.pitch, key))
        .collect();
    events.sort_unstable_by_key(|(time, pitch, key)| (*time, *pitch, key.clip.0, key.index));
    let ordered: Vec<_> = events.into_iter().map(|(_, _, key)| key).collect();
    step_note_selection(state, &ordered, forward, extend);
}

fn step_note_selection(state: &mut MidiEditorState, ordered: &[NoteRef], forward: bool, extend: bool) {
    let Some(last) = ordered.len().checked_sub(1) else { return };
    let position = |note| ordered.iter().position(|key| *key == note);
    let (first_selected, last_selected) = state.selected.iter().filter_map(|note| position(*note)).fold((None, None), |(first, last), found| {
        (Some(first.map_or(found, |i: usize| i.min(found))), Some(last.map_or(found, |i: usize| i.max(found))))
    });
    let current = state.traversal.and_then(|step| position(step.cursor)).or(if forward { last_selected } else { first_selected });
    let next = match current {
        Some(index) if forward => (index + 1).min(last),
        Some(index) => index.saturating_sub(1),
        None if forward => 0,
        None => last,
    };
    let anchor = if extend {
        state.traversal.and_then(|step| position(step.anchor)).or(if forward { first_selected } else { last_selected }).unwrap_or(next)
    } else {
        next
    };
    state.selected = ordered[anchor.min(next)..=anchor.max(next)].to_vec();
    state.pitch_anchor = None;
    state.traversal = Some(NoteTraversal { anchor: ordered[anchor], cursor: ordered[next] });
}

/// Keyboard: select, navigate, move and delete notes.
fn note_keys(app: &mut SoundApp, ui: &mut Ui, g: &Roll<'_>, pitch_focused: bool) {
    let Roll { roll, grid_ticks, .. } = *g;
    let available = !crate::framework::overlay_open(app, ui.ctx()) && (pitch_focused || !crate::framework::widget_has_keyboard(ui.ctx()));
    if pitch_focused && available {
        let undo = ui.input(|input| (input.modifiers.command && input.key_pressed(egui::Key::Z)).then_some(input.modifiers.shift));
        if let Some(redo) = undo {
            let _ = app.run(if redo { "edit.redo" } else { "edit.undo" }, json!({}));
        }
    }
    if available && (pitch_focused || ui.rect_contains_pointer(roll)) {
        let (step, duplicate, extend) = ui.input(|input| {
            let m = input.modifiers;
            if m.alt && !m.command && !m.ctrl {
                let step = i8::from(input.key_pressed(egui::Key::ArrowRight)) - i8::from(input.key_pressed(egui::Key::ArrowLeft));
                let pitch = i64::from(input.key_pressed(egui::Key::PageUp)) - i64::from(input.key_pressed(egui::Key::PageDown));
                (step, if m.shift { 12 * pitch } else { 0 }, m.shift)
            } else {
                (0, 0, false)
            }
        });
        if step != 0 {
            traverse_notes(&mut app.midi, g, step > 0, extend);
        }
        if duplicate != 0 && !app.midi.selected.is_empty() {
            let _ = apply_selected_note_edit(app, "midi.notes_duplicate", json!({"semitones": duplicate}));
        }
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
            app.midi.traversal = None;
            app.midi.selected = g.notes().filter(|(_, part, note)| note.start < part.length).map(|(key, _, _)| key).collect();
        }
        let semitones = (i64::from(up) - i64::from(down)) * if shift { 12 } else { 1 };
        let ticks = (i64::from(right) - i64::from(left)) * grid_ticks;
        if (semitones != 0 || ticks != 0)
            && let Some((part, note)) = app.midi.selected.first().and_then(|key| g.note(*key))
            && apply_selected_note_edit(app, "midi.notes_move", json!({"ticks": ticks, "semitones": semitones})).is_ok()
        {
            let pitch = (i64::from(note.pitch) + semitones).clamp(0, 127) as u8;
            audition_note_edit(app, ui.ctx(), part.track, pitch, note.velocity);
        }
    }
    if !app.midi.selected.is_empty() && available && ui.input(|i| i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace)) {
        let parts = selected_parts(&app.midi.selected);
        if app.run("midi.note_delete", json!({"parts": parts})).is_ok() {
            app.midi.clear_selection();
        }
    }
}

fn follow_edit_result(app: &mut SoundApp, note: NoteRef, result: &serde_json::Value) {
    if let Some(index) = result["index"].as_u64().and_then(|index| usize::try_from(index).ok()) {
        app.midi.follow_edited_note(note, index);
    }
}

/// The velocity lane under the roll.
fn velocity_lane(app: &mut SoundApp, ui: &mut Ui, g: &Roll<'_>, label_x: f32) {
    let vel = g.vel;
    let t = Tokens::current();
    let painter = ui.painter().with_clip_rect(vel);
    painter.rect_filled(vel, 0.0, Color32::from_rgb(28, 28, 30));
    let label = match &app.midi.drag {
        Some(NoteDrag { edit: NoteDragEdit::Velocity(value), .. }) => crate::localized_format!("Vel {value}", value = value),
        _ => crate::localization::text("Velocity").to_owned(),
    };
    ui.painter().text(pos2(label_x, vel.center().y), Align2::LEFT_CENTER, label, regular(10.0), t.text_dim);
    let closest = |x: f32, selected: &[NoteRef]| {
        g.notes()
            .rev()
            .filter(|(_, part, note)| note.start < part.length)
            .filter_map(|(key, part, note)| {
                let distance = (g.part_x(part, note.start) - x).abs();
                (distance < 8.0).then_some((key, distance))
            })
            .min_by_key(|(key, distance)| (((distance * 10.0) as i64), !selected.contains(key)))
            .map(|(key, _)| key)
    };
    let response = ui.interact(vel, ui.scope_id().with("midi_velocity"), Sense::click_and_drag());
    for (key, part, note) in g.notes().filter(|(_, part, note)| note.start < part.length) {
        let x = g.part_x(part, note.start);
        let velocity = app.midi.preview_velocity(key, note.velocity);
        let h = (vel.height() - 4.0) * f32::from(velocity) / 127.0;
        let color = if app.midi.selected.contains(&key) { Color32::WHITE } else { part.color };
        painter.line_segment([pos2(x + 1.0, vel.max.y - 2.0), pos2(x + 1.0, vel.max.y - 2.0 - h)], Stroke::new(3.0, color));
        painter.circle_filled(pos2(x + 1.0, vel.max.y - 2.0 - h), 2.5, color);
    }
    if response.drag_started() {
        app.midi.velocity_drag = ui.input(|input| input.pointer.press_origin()).and_then(|p| closest(p.x, &app.midi.selected));
    }
    if (response.clicked() || response.dragged())
        && let Some(p) = response.interact_pointer_pos()
    {
        let key = if response.clicked() { closest(p.x, &app.midi.selected) } else { app.midi.velocity_drag };
        if let Some(key) = key {
            let velocity = (((vel.max.y - 2.0 - p.y) / (vel.height() - 4.0)) * 127.0).round().clamp(1.0, 127.0) as i64;
            let params = json!({"clip": key.clip.0, "index": key.index, "velocity": velocity});
            if response.dragged() {
                if let Ok(result) = app.engine.execute_merged("midi.note_edit", &params, &format!("velocity:{}", key.clip.0)) {
                    follow_edit_result(app, key, &result);
                }
            } else if let Ok(result) = app.run("midi.note_edit", params) {
                follow_edit_result(app, key, &result);
            }
        }
    }
    if response.drag_stopped() && app.midi.velocity_drag.take().is_some() {
        app.engine.end_merge();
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
    fn switching_clips_retains_only_selection_on_visible_parts() {
        let a = NoteRef { clip: ClipId(1), index: 0 };
        let b = NoteRef { clip: ClipId(2), index: 0 };
        let mut st = MidiEditorState {
            selected: vec![a, b],
            clip: Some(a.clip),
            visible_clips: vec![a.clip, b.clip],
            band: Some(pos2(1.0, 2.0)),
            ..Default::default()
        };
        assert!(!st.switch_clips(vec![a.clip, b.clip]));
        assert_eq!(st.selected, vec![a, b]);
        assert!(st.switch_clips(vec![b.clip]));
        assert_eq!(st.selected, vec![b]);
        assert!(st.drag.is_none() && st.band.is_none());
        assert_eq!(st.clip, Some(b.clip));
    }

    #[test]
    fn hiding_a_part_changes_only_this_midi_editor() {
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_engine::Engine;
        use soundcraft_midi::{Note, Sequence};
        use soundcraft_model::{ChannelFormat, TrackKind};

        let mut session = Session::default();
        let mut clips = Vec::new();
        for (track_name, clip_name, pitch) in [("Piano A", "Lead A", 60), ("Piano B", "Lead B", 67)] {
            let track = session.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some(track_name));
            let clip = session.new_clip_id();
            let note = Note { pitch, velocity: 100, release_velocity: 64, muted: false, channel: 0, start: 0, length: 480 };
            let owner = session.track_mut(track).unwrap();
            owner.playlist_mut().unwrap().clips.push(Clip::midi(clip, clip_name, 0, 48_000, Sequence { notes: vec![note], ..Sequence::default() }));
            clips.push((track, clip));
        }
        session.edit.selected_tracks = clips.iter().map(|(track, _)| *track).collect();
        let app = SoundApp::new(Engine::new(session), None, crate::Services::default());
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, false);
            })
            .with_size(vec2(1_400.0, 600.0))
            .build_ui_state(|ui, app| super::show(app, ui), app);
        h.run_steps(4);

        h.get_by_label("MIDI Parts").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::CheckBox, "Lead A").click();
        h.run_steps(2);
        assert_eq!(h.state().midi.hidden_parts, vec![clips[0].1]);
        let session = h.state().engine.session();
        assert!(session.track(clips[0].0).is_some(), "the Edit and Mix track remains");
        assert!(session.track(clips[1].0).is_some());
        assert_eq!(session.track(clips[0].0).unwrap().folder, None, "hiding a part does not move its track into a closed folder");
        assert!(!session.track(clips[0].0).unwrap().inactive, "the track stays visible in the Edit and Mix windows");

        let edit_app = SoundApp::new(Engine::new(session.clone()), None, crate::Services::default());
        let mut edit = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, false);
            })
            .with_size(vec2(1_400.0, 700.0))
            .build_ui_state(
                |ui, app: &mut SoundApp| {
                    let ctx = ui.ctx().clone();
                    app.logic(&ctx);
                    app.ui(ui);
                },
                edit_app,
            );
        edit.run_steps(3);
        let painted = |h: &Harness<'_, SoundApp>, name: &str| {
            h.output().shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == name))
        };
        assert!(painted(&edit, "Piano A"), "the hidden part's track stays in the Edit window");
        assert!(painted(&edit, "Piano B"));

        let mut mix_app = SoundApp::new(Engine::new(session.clone()), None, crate::Services::default());
        mix_app.run("window.mix", json!({})).unwrap();
        let mut mix = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, false);
            })
            .with_size(vec2(1_400.0, 900.0))
            .build_ui_state(
                |ui, app: &mut SoundApp| {
                    let ctx = ui.ctx().clone();
                    app.logic(&ctx);
                    app.ui(ui);
                },
                mix_app,
            );
        mix.run_steps(3);
        assert!(mix.query_by_label("Piano A level").is_some(), "the hidden part's track stays in the Mix window");
        assert!(mix.query_by_label("Piano B level").is_some());

        let mut score_app = SoundApp::new(Engine::new(session.clone()), None, crate::Services::default());
        score_app.ui.show_score = true;
        score_app.engine.session_mut().edit.selected_clips = clips.iter().map(|(_, clip)| *clip).collect();
        let mut score = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, false);
            })
            .with_size(vec2(1_200.0, 900.0))
            .build_ui_state(|ui, app: &mut SoundApp| crate::score_editor::show(app, ui.ctx()), score_app);
        score.run_steps(3);
        assert!(score.query_by_label("Score staff for Piano A").is_some(), "a second editor still shows the hidden part's track");
        assert!(score.query_by_label("Score staff for Piano B").is_some());

        h.get_by_label("MIDI Parts").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::Role::CheckBox, "Lead A").click();
        h.run_steps(2);
        assert!(h.state().midi.hidden_parts.is_empty(), "the part can be shown again");
    }

    #[test]
    fn piano_roll_note_drag_auditions_the_edited_pitch_only_when_enabled() {
        use egui::{Event, Modifiers, PointerButton, accesskit::Role};
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_engine::Engine;
        use soundcraft_midi::{Note, Sequence};
        use soundcraft_model::{ChannelFormat, Insert, TrackKind};

        // Original test phrase: one movable note and a local synthesizer.
        let mut session = Session::default();
        let track = session.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Audition keys"));
        let clip = session.new_clip_id();
        let sequence = Sequence {
            notes: vec![Note { pitch: 60, velocity: 83, release_velocity: 45, muted: false, channel: 0, start: 480, length: 240 }],
            ..Sequence::default()
        };
        let owner = session.track_mut(track).unwrap();
        owner.instrument = Some(Insert::new("subtractive_synth"));
        owner.playlist_mut().unwrap().clips.push(Clip::midi(clip, "Preview phrase", 0, 48_000, sequence));
        session.edit.selected_clips.push(clip);
        let app = SoundApp::new(Engine::new(session), None, crate::Services::default());
        let mut h = Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, false);
            })
            .with_size(vec2(1400.0, 600.0))
            .build_ui_state(|ui, app| super::show(app, ui), app);
        h.run_steps(4);

        let toggle = |h: &mut Harness<'_, SoundApp>| {
            h.get_by_label("Piano roll view").click();
            h.run_steps(3);
            h.get_by_role_and_label(Role::CheckBox, "Audition note edits").click();
            h.run_steps(2);
            h.key_press(egui::Key::Escape);
            h.run_steps(3);
        };
        let drag = |h: &mut Harness<'_, SoundApp>, from: &str, to: &str| {
            let from_key = h.get_by_role_and_label(Role::Button, from).rect();
            let to_key = h.get_by_role_and_label(Role::Button, to).rect();
            let from = h
                .output()
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Rect(note)
                        if note.rect.left() > from_key.right() && note.rect.top() > from_key.top() && note.rect.bottom() < from_key.bottom() =>
                    {
                        Some(note.rect.center())
                    }
                    _ => None,
                })
                .unwrap();
            let to = pos2(from.x, to_key.center().y);
            let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            for event in [Event::PointerMoved(from), button(from, true), Event::PointerMoved(to), button(to, false)] {
                h.event(event);
                h.step();
            }
            h.run_steps(2);
        };
        toggle(&mut h);
        drag(&mut h, "C3", "D3");
        toggle(&mut h);
        drag(&mut h, "D3", "E3");
        let requests = h.ctx.data(|data| data.get_temp::<Vec<(TrackId, u8, u8)>>(egui::Id::unique("piano roll audition requests")).unwrap());
        assert_eq!(requests, [(track, 62, 83)]);
        let notes = h.state_mut().run("midi.notes", json!({"clip": clip.0})).unwrap();
        assert_eq!(notes["notes"][0]["pitch"], 64);
        assert_eq!(notes["notes"][0]["start"], 480);
        assert!(!h.state().engine.transport.playing);
        assert_eq!(h.state().engine.transport.position, 0);
    }

    #[test]
    fn a_pinned_editor_keeps_its_passage_while_the_primary_editor_follows_edit() {
        use soundcraft_midi::Sequence;
        use soundcraft_model::{ChannelFormat, Clip, Session, TrackKind};

        let mut session = Session::default();
        let mut clip = |name: &str, at: i64| {
            let track = session.add_track(TrackKind::Midi, ChannelFormat::Stereo, Some(name));
            let id = session.new_clip_id();
            let clip = Clip::midi(id, name, 0, at, Sequence::default());
            session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
            id
        };
        let first = clip("First", 0);
        let second = clip("Second", 4_800);
        let engine = soundcraft_engine::Engine::new(session);
        let mut app = SoundApp::new(engine, None, crate::Services::default());
        app.run("edit.select", json!({"clips":[first.0]})).unwrap();
        assert_eq!(visible_clips(&app), vec![first]);
        app.midi.pinned = Some(second);
        assert_eq!(visible_clips(&app), vec![second], "the pinned editor stays on its passage");
        app.run("edit.select", json!({"clips":[first.0]})).unwrap();
        assert_eq!(visible_clips(&app), vec![second], "an Edit selection change does not move the pinned editor");
        app.midi.pinned = None;
        assert_eq!(visible_clips(&app), vec![first], "the targeted editor follows Edit again");
        app.run("edit.select", json!({"clips":[second.0]})).unwrap();
        app.run("window.midi_editor_second", json!({})).unwrap();
        assert!(app.show_midi_editor_second);
        assert_eq!(app.midi_second.pinned, Some(second), "the new editor opens on its own passage");
        app.run("edit.select", json!({"clips":[first.0]})).unwrap();
        assert_eq!(visible_clips(&app), vec![first], "the first editor follows Edit");
        assert_eq!(app.midi_second.visible_clips, vec![second], "the second editor stays on the other passage");
        app.midi.clip = Some(first);
        app.run("window.midi_target_second", json!({})).unwrap();
        assert_eq!(app.midi.pinned, Some(first));
        assert_eq!(app.midi_second.pinned, None, "targeting transfers follow to the second editor");
        app.run("window.midi_target_primary", json!({})).unwrap();
        assert_eq!(app.midi.pinned, None);
        assert_eq!(app.midi_second.pinned, app.midi_second.clip, "the first editor follows Edit again");

        let mut app = app;
        assert_eq!((app.midi.pinned, app.midi_second.pinned), (None, Some(second)), "both editors keep separate passages and targets");
        app.show_midi_editor_second = true;
        let mut h = egui_kittest::Harness::builder()
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx);
                crate::fonts::install(ctx, true);
            })
            .with_size(egui::vec2(900.0, 600.0))
            .build_ui_state(|ui, app: &mut SoundApp| show_second(app, ui.ctx()), app);
        h.run_steps(3);
        assert!(h.state().show_midi_editor_second, "the independent editor window stays open");
        assert_eq!(h.state().midi_second.pinned, Some(second), "the second window keeps its own passage");
    }
}
