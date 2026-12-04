//! MIDI note editing (MIDI Editor, pencil on MIDI tracks).
use super::{CommandSpec, always, bad, clip_id, clip_ids_param, has_selection, has_tracks, i64_or, range_param, str_param, tracks_required};

use crate::{Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_midi::{CtrlEvent, CtrlKind, Note, Sequence};
use soundcraft_model::{Clip, ClipContent, ClipId, Session, TrackId};
use soundcraft_time::{BarBeat, TICKS_PER_QUARTER, TempoMap};
use std::collections::{BTreeMap, HashMap, HashSet};

mod expression;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "track.midi_note_chase",
            "Chase Held MIDI Notes",
            ["Track"],
            None,
            "{track? | tracks?, enabled?: bool} (toggles when omitted)",
            has_selection,
            set_note_chase
        ),
        cmd!(
            "track.midi_expression",
            "MIDI Polyphonic Expression",
            ["Track"],
            None,
            "{track? | tracks?, enabled?: bool}",
            has_selection,
            set_expression
        ),
        cmd!(
            "track.midi_key_name",
            "Set MIDI Key Name",
            [],
            None,
            "{track?, pitch: 0..127, name?: text (empty restores standard name)}",
            always,
            midi_key_name
        ),
        cmd!(query "midi.notes", "List MIDI Notes", [], None, "{clip}", always, notes),
        cmd!(
            "midi.paste_passage",
            "Paste MIDI Passage",
            [],
            None,
            "{track, at, bytes: [Standard MIDI File octets]} — insert the passage on an existing MIDI or instrument track",
            has_tracks,
            paste_passage
        ),
        cmd!(
            "midi.new_clip",
            "New MIDI Clip",
            ["Clip"],
            None,
            "{track, start?, end?|length?} (default: the edit selection, or 1 bar)",
            has_tracks,
            new_clip
        ),
        cmd!("midi.note_add", "Add Note", [], None, "{clip, pitch, start_ticks, length_ticks?: 480, velocity?: 100, channel?: 0}", always, note_add),
        cmd!(
            "midi.notes_paint",
            "Paint MIDI Notes",
            [],
            None,
            "{clip, pitch, start_ticks, step_ticks, count, length_ticks?, velocity?, channel?}",
            always,
            notes_paint
        ),
        cmd!(
            "midi.cc_edit",
            "Edit MIDI Control Changes",
            [],
            None,
            "{clip, controller: 0..127, channel: 0..15, points: [{tick, value: 0..127}]} | {clip, controller, channel, move: {index, expected: {tick, value}, point: {tick, value}}}",
            always,
            cc_edit
        ),
        cmd!("midi.note_edit", "Edit Note", [], None, "{clip, index, pitch?, start_ticks?, length_ticks?, velocity?, muted?}", always, note_edit),
        cmd!("midi.note_split", "Split MIDI Note", [], None, "{clip, index, at_ticks: clip-local split point}", always, note_split),
        cmd!("midi.note_delete", "Delete Notes", [], None, "{clip, indices: [n]} | {parts: [{clip, indices: [n]}]}", always, note_delete),
        cmd!(
            "midi.notes_duplicate",
            "Duplicate Notes at New Pitch",
            [],
            None,
            "{clip, indices: [n] | parts: [{clip, indices: [n]}], semitones?: 12}",
            always,
            notes_duplicate
        ),
        cmd!(
            "midi.notes_trim_start",
            "Trim Note Attacks",
            [],
            None,
            "{clip, indices: [n] | parts: [{clip, indices: [n]}], ticks: signed delta}",
            always,
            |e, p| notes_trim(e, p, true)
        ),
        cmd!(
            "midi.notes_trim_end",
            "Trim Note Releases",
            [],
            None,
            "{clip, indices: [n] | parts: [{clip, indices: [n]}], ticks: signed delta}",
            always,
            |e, p| notes_trim(e, p, false)
        ),
        cmd!(
            "midi.notes_set_start",
            "Set Selected Notes Start",
            [],
            None,
            "{clip, indices: [n] | parts: [{clip, indices: [n]}], start: 'bar|beat|tick'}",
            always,
            notes_set_start
        ),
        cmd!(
            "midi.notes_move",
            "Move Notes",
            [],
            None,
            "{clip, indices: [n] | parts: [{clip, indices: [n]}], ticks?: 0, semitones?: 0}",
            always,
            notes_move
        ),
    ]
}

pub const MAX_MIDI_KEY_NAME: usize = 80;

fn midi_key_prefix(track: TrackId) -> String {
    format!("midi.key_name.{}.", track.0)
}

/// Custom piano-roll labels on one MIDI or Instrument track, indexed by the sounding pitch.
pub fn midi_key_names(session: &Session, track: TrackId) -> BTreeMap<u8, &str> {
    let prefix = midi_key_prefix(track);
    session
        .edit
        .flags
        .range(prefix.clone()..)
        .map_while(|flag| flag.strip_prefix(&prefix))
        .filter_map(|entry| {
            let (pitch, name) = entry.split_once('=')?;
            let pitch = pitch.parse::<u8>().ok().filter(|pitch| *pitch <= 127)?;
            (!name.is_empty()).then_some((pitch, name))
        })
        .collect()
}

fn midi_key_name(e: &mut Engine, p: &Value) -> Result<Value> {
    let command = "track.midi_key_name";
    let tracks = tracks_required(e, command, p)?;
    let [track] = tracks.as_slice() else { return Err(bad(command, "choose one MIDI or Instrument track")) };
    if !e.session().track(*track).is_some_and(|owner| owner.kind.is_midi()) {
        return Err(bad(command, "choose one MIDI or Instrument track"));
    }
    let pitch = p
        .get("pitch")
        .and_then(Value::as_u64)
        .filter(|pitch| *pitch <= 127)
        .map(|pitch| pitch as u8)
        .ok_or_else(|| bad(command, "`pitch` must be in 0..=127"))?;
    let key = format!("{}{pitch}", midi_key_prefix(*track));
    let current = super::more_util::text(&e.session().edit, &key);
    let name = match p.get("name") {
        None => current,
        Some(value) => {
            let name = value
                .as_str()
                .map(str::trim)
                .filter(|name| name.chars().count() <= MAX_MIDI_KEY_NAME && !name.chars().any(char::is_control))
                .ok_or_else(|| bad(command, "a key name must be plain text of at most 80 characters"))?;
            let custom = (!name.is_empty()).then_some(name);
            if current.as_deref() != custom {
                super::more_util::set_text(&mut e.session_mut().edit, &key, custom);
            }
            custom.map(str::to_owned)
        }
    };
    Ok(json!({"track": track.0, "pitch": pitch, "name": name}))
}

fn set_note_chase(e: &mut Engine, p: &Value) -> Result<Value> {
    let command = "track.midi_note_chase";
    let tracks: Vec<_> =
        tracks_required(e, command, p)?.into_iter().filter(|id| e.session().track(*id).is_some_and(|track| track.kind.is_midi())).collect();
    let Some(&first) = tracks.first() else { return Err(bad(command, "choose a MIDI or Instrument track")) };
    let enabled = p.get("enabled").and_then(Value::as_bool).unwrap_or_else(|| !soundcraft_mix::midi_note_chase_enabled(e.session(), first));
    let s = e.session_mut();
    for track in &tracks {
        let flag = format!("{}{}", soundcraft_mix::MIDI_NOTE_CHASE_DISABLED_PREFIX, track.0);
        s.edit.set_flag(&flag, !enabled);
    }
    Ok(json!({"tracks": tracks, "enabled": enabled}))
}

fn set_expression(e: &mut Engine, p: &Value) -> Result<Value> {
    let command = "track.midi_expression";
    let tracks: Vec<_> =
        tracks_required(e, command, p)?.into_iter().filter(|id| e.session().track(*id).is_some_and(|track| track.kind.is_midi())).collect();
    let Some(&first) = tracks.first() else { return Err(bad(command, "choose a MIDI or Instrument track")) };
    let enabled = match p.get("enabled") {
        Some(value) => value.as_bool().ok_or_else(|| bad(command, "enabled must be a boolean"))?,
        None => !soundcraft_mix::midi_expression_enabled(e.session(), first),
    };
    let edit = &mut e.session_mut().edit;
    for track in &tracks {
        edit.set_flag(&format!("{}{}", soundcraft_mix::MIDI_EXPRESSION_PREFIX, track.0), enabled);
    }
    Ok(json!({"tracks": tracks, "enabled": enabled}))
}

fn expressive_clip(session: &Session, clip: ClipId) -> bool {
    session.find_clip(clip).is_some_and(|(track, _)| soundcraft_mix::midi_expression_enabled(session, track))
}

fn seq_mut<'a>(e: &'a mut Engine, id: ClipId, cmd: &str) -> Result<&'a mut Sequence> {
    match e.session_mut().find_clip_mut(id).map(|c| &mut c.content) {
        Some(ClipContent::Midi { sequence }) => Ok(sequence),
        Some(_) => Err(bad(cmd, "not a MIDI clip")),
        None => Err(bad(cmd, "no such clip")),
    }
}

fn notes(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = clip_id(p, "midi.notes")?;
    match e.session().find_clip(id).map(|(_, c)| &c.content) {
        Some(ClipContent::Midi { sequence }) => Ok(json!({"notes": sequence.notes})),
        _ => Err(bad("midi.notes", "not a MIDI clip")),
    }
}

fn paste_passage(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "midi.paste_passage";
    const MAX_BYTES: usize = 1024 * 1024;
    let session = e.session();
    let ids = tracks_required(e, ID, p)?;
    let [track] = ids.as_slice() else { return Err(bad(ID, "Select one MIDI or instrument track")) };
    if !session.track(*track).is_some_and(|track| track.kind.is_midi()) {
        return Err(bad(ID, "Select one MIDI or instrument track"));
    }
    let at = super::position_param(e, ID, p, "at")?.unwrap_or(session.edit.selection.start);
    let values = p
        .get("bytes")
        .and_then(Value::as_array)
        .filter(|bytes| bytes.len() <= MAX_BYTES)
        .ok_or_else(|| bad(ID, "MIDI clipboard contents exceed the size limit or are missing"))?;
    let bytes: Option<Vec<u8>> = values.iter().map(|value| value.as_u64().and_then(|value| u8::try_from(value).ok())).collect();
    let bytes = bytes.ok_or_else(|| bad(ID, "Invalid MIDI data"))?;
    let file = soundcraft_midi::read_smf(&bytes).map_err(|error| bad(ID, error.to_string()))?;
    if file.format > 1 {
        return Err(bad(ID, "MIDI clipboard requires a type 0 or type 1 file"));
    }
    let mut sequence = Sequence::default();
    let mut name = None;
    for track in file.tracks {
        if !track.sequence.notes.is_empty() || !track.sequence.ctrls.is_empty() {
            name = name.or_else(|| (!track.name.is_empty()).then_some(track.name));
            sequence.notes.extend(track.sequence.notes);
            sequence.ctrls.extend(track.sequence.ctrls);
        }
    }
    if sequence.notes.is_empty() && sequence.ctrls.is_empty() {
        return Err(bad(ID, "No MIDI notes or controllers in the clipboard"));
    }
    sequence.sort();
    let tempo = &session.tempo;
    let rate = session.sample_rate;
    let tick_at = tempo.samples_to_ticks(at, rate);
    let length = tempo.tick_to_samples(tick_at.saturating_add(sequence.end_tick()), rate).saturating_sub(tempo.tick_to_samples(tick_at, rate)).max(1);
    crate::io::refuse_longer(session, ID, "MIDI passage", "paste", length, crate::io::MAX_IMPORT_SAMPLES)?;
    if at < 0 || at.checked_add(length).is_none_or(|end| end > soundcraft_time::MAX_POSITION) {
        return Err(bad(ID, "MIDI passage is outside the session timeline"));
    }

    let session = e.session_mut();
    let clip = session.new_clip_id();
    crate::edit::place_clip(session, *track, Clip::midi(clip, name.unwrap_or_else(|| "MIDI Passage".into()), at, length, sequence));
    Ok(json!({"clip": clip, "start": at, "end": at + length}))
}

fn new_clip(e: &mut Engine, p: &Value) -> Result<Value> {
    let t = tracks_required(e, "midi.new_clip", p)?.first().copied().ok_or_else(|| bad("midi.new_clip", "no track"))?;
    if !e.session().track(t).is_some_and(|x| x.kind.is_midi()) {
        return Err(bad("midi.new_clip", "not a MIDI or instrument track"));
    }
    let mut r = range_param(e, "midi.new_clip", p)?;
    if r.is_empty() {
        let s = e.session();
        let bar = soundcraft_time::GridValue::Note { value: soundcraft_time::NoteValue::Bar, dotted: false, triplet: false };
        let start = bar.line_at_or_before(r.start, s.sample_rate, &s.tempo, s.frame_rate);
        r = soundcraft_time::Range::new(start, bar.next_line(start, s.sample_rate, &s.tempo, s.frame_rate));
    }
    let s = e.session_mut();
    let id = s.new_clip_id();
    let name = s.track(t).map(|x| x.name.clone()).unwrap_or_default();
    crate::edit::place_clip(s, t, Clip::midi(id, name, r.start, r.len(), Sequence::default()));
    Ok(json!({"clip": id, "start": r.start, "end": r.end}))
}

fn new_note(p: &Value, start: i64) -> Note {
    Note {
        pitch: i64_or(p, "pitch", 60).clamp(0, 127) as u8,
        velocity: i64_or(p, "velocity", 100).clamp(1, 127) as u8,
        release_velocity: 64,
        muted: false,
        channel: i64_or(p, "channel", 0).clamp(0, 15) as u8,
        start,
        length: i64_or(p, "length_ticks", TICKS_PER_QUARTER / 2).max(1),
    }
}

fn note_add(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = clip_id(p, "midi.note_add")?;
    let n = new_note(p, i64_or(p, "start_ticks", 0).max(0));
    let seq = seq_mut(e, id, "midi.note_add")?;
    seq.notes.push(n);
    seq.sort();
    let index = seq.notes.iter().position(|x| *x == n).unwrap_or(0);
    Ok(json!({"index": index, "notes": seq.notes.len()}))
}

fn notes_paint(e: &mut Engine, p: &Value) -> Result<Value> {
    let command = "midi.notes_paint";
    let id = clip_id(p, command)?;
    let count = p
        .get("count")
        .and_then(Value::as_u64)
        .filter(|count| (1..=soundcraft_midi::MAX_EVENTS as u64).contains(count))
        .ok_or_else(|| bad(command, "`count` must be a positive number of Pencil notes within the MIDI event limit"))? as i64;
    let step = p
        .get("step_ticks")
        .and_then(Value::as_i64)
        .filter(|step| *step > 0)
        .ok_or_else(|| bad(command, "`step_ticks` must be a positive tick interval"))?;
    let first = p
        .get("start_ticks")
        .and_then(Value::as_i64)
        .filter(|start| *start > -step)
        .ok_or_else(|| bad(command, "`start_ticks` cannot begin before the first grid cell"))?;
    if step.checked_mul(count - 1).and_then(|span| first.checked_add(span)).is_none() {
        return Err(bad(command, "Pencil steps exceed the MIDI tick range"));
    }
    let base = new_note(p, 0);
    let notes = seq_mut(e, id, command)?;
    let existing: HashSet<_> =
        notes.notes.iter().filter(|note| note.pitch == base.pitch && note.channel == base.channel).map(|note| note.start).collect();
    let before = notes.notes.len();
    notes
        .notes
        .extend((0..count).map(|index| (first + step * index).max(0)).filter(|start| !existing.contains(start)).map(|start| Note { start, ..base }));
    let added = notes.notes.len() - before;
    if added > 0 {
        notes.sort();
    }
    Ok(json!({"notes":added}))
}

const MAX_CC_POINTS: usize = 4096;

#[derive(serde::Deserialize)]
struct CcPoint {
    tick: i64,
    value: u8,
}

#[derive(serde::Deserialize)]
struct CcMove {
    index: usize,
    expected: CcPoint,
    point: CcPoint,
}

fn cc_edit(e: &mut Engine, p: &Value) -> Result<Value> {
    let command = "midi.cc_edit";
    let id = clip_id(p, command)?;
    let number = |key, max| {
        p.get(key)
            .and_then(Value::as_u64)
            .filter(|value| *value <= max)
            .map(|value| value as u8)
            .ok_or_else(|| bad(command, format!("`{key}` must be in 0..={max}")))
    };
    let controller = number("controller", 127)?;
    let channel = number("channel", 15)?;
    let session = e.session();
    let (_, clip) = session.find_clip(id).ok_or_else(|| bad(command, "no such clip"))?;
    let ClipContent::Midi { sequence } = &clip.content else { return Err(bad(command, "not a MIDI clip")) };
    if crate::edit::locked(clip) {
        return Err(bad(command, "the clip is locked"));
    }
    let length = session
        .tempo
        .samples_to_ticks(clip.end(), session.sample_rate)
        .saturating_sub(session.tempo.samples_to_ticks(clip.start, session.sample_rate))
        .max(1);
    let event = |point: CcPoint| {
        if !(0..length).contains(&point.tick) || point.value > 127 {
            return Err(bad(command, "control changes require a tick inside the clip and a value from 0 to 127"));
        }
        Ok(CtrlEvent { tick: point.tick, channel, kind: CtrlKind::Cc(controller), value: i32::from(point.value) })
    };
    let mut draw = BTreeMap::new();
    let moved = match (p.get("points"), p.get("move")) {
        (None, Some(move_args)) => {
            let change: CcMove = serde_json::from_value(move_args.clone()).map_err(|error| bad(command, error.to_string()))?;
            if sequence.ctrls.get(change.index) != Some(&event(change.expected)?) {
                return Err(bad(command, "the control change moved or changed before the edit"));
            }
            Some((change.index, event(change.point)?))
        }
        (Some(Value::Array(points)), None) if (1..=MAX_CC_POINTS).contains(&points.len()) => {
            for point in points {
                let event = event(serde_json::from_value(point.clone()).map_err(|error| bad(command, error.to_string()))?)?;
                draw.insert(event.tick, event);
            }
            None
        }
        _ => return Err(bad(command, "provide one move or 1 to 4096 points")),
    };
    let count = if moved.is_some() { 1 } else { draw.len() };
    let sequence = seq_mut(e, id, command)?;
    if let Some((index, event)) = moved {
        sequence.ctrls[index] = event;
    } else {
        // Preserve earlier duplicates at the same tick and update the last effective point on this lane.
        for current in sequence.ctrls.iter_mut().rev().filter(|cc| cc.channel == channel && cc.kind == CtrlKind::Cc(controller)) {
            if let Some(event) = draw.remove(&current.tick) {
                *current = event;
            }
        }
        sequence.ctrls.extend(draw.into_values());
    }
    sequence.ctrls.sort_by_key(|cc| cc.tick);
    Ok(json!({"points": count}))
}

fn note_edit(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = clip_id(p, "midi.note_edit")?;
    let idx = p.get("index").and_then(Value::as_u64).ok_or_else(|| bad("midi.note_edit", "`index` required"))? as usize;
    let expressive = expressive_clip(e.session(), id);
    let seq = seq_mut(e, id, "midi.note_edit")?;
    let mut n = *seq.notes.get(idx).ok_or_else(|| bad("midi.note_edit", "index out of range"))?;
    if let Some(v) = p.get("pitch").and_then(Value::as_i64) {
        n.pitch = v.clamp(0, 127) as u8;
    }
    if let Some(v) = p.get("start_ticks").and_then(Value::as_i64) {
        n.start = v.max(0);
    }
    if let Some(v) = p.get("length_ticks").and_then(Value::as_i64) {
        n.length = v.max(1);
    }
    if let Some(v) = p.get("velocity").and_then(Value::as_i64) {
        n.velocity = v.clamp(1, 127) as u8;
    }
    if let Some(muted) = p.get("muted") {
        n.muted = muted.as_bool().ok_or_else(|| bad("midi.note_edit", "`muted` must be a boolean"))?;
    }
    if expressive && (n.start != seq.notes[idx].start || n.pitch != seq.notes[idx].pitch) {
        expression::edit(seq, |index, _| if index == idx { expression::Edit::Move(n) } else { expression::Edit::Unchanged });
    }
    seq.notes[idx] = n;
    let edited = n;
    let index = sort_and_follow_notes(seq, &HashSet::from([idx])).into_iter().next();
    Ok(json!({"note": edited, "index": index}))
}

fn split_note_at(note: Note, at: i64) -> Option<[Note; 2]> {
    let left = at.checked_sub(note.start)?;
    if left <= 0 || left >= note.length {
        return None;
    }
    Some([Note { length: left, ..note }, Note { start: at, length: note.length - left, ..note }])
}

fn note_split(e: &mut Engine, p: &Value) -> Result<Value> {
    let command = "midi.note_split";
    let clip = clip_id(p, command)?;
    let index = p
        .get("index")
        .and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .ok_or_else(|| bad(command, "`index` must be a note index"))?;
    let at = p.get("at_ticks").and_then(Value::as_i64).ok_or_else(|| bad(command, "`at_ticks` must be a clip-local tick"))?;
    let sequence = seq_mut(e, clip, command)?;
    let original = *sequence.notes.get(index).ok_or_else(|| bad(command, "note index out of range"))?;
    let [left, right] = split_note_at(original, at).ok_or_else(|| bad(command, "the split point must be inside the note"))?;
    sequence.notes[index] = left;
    let right_index = sequence.notes.len();
    sequence.notes.push(right);
    let indices = sort_and_follow_notes(sequence, &HashSet::from([index, right_index]));
    Ok(json!({"parts":[{"clip": clip.0, "indices": indices}]}))
}

fn indices(p: &Value) -> Vec<usize> {
    p.get("indices").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).map(|x| x as usize).collect()).unwrap_or_default()
}

pub(super) struct NotePart {
    pub(super) clip: ClipId,
    pub(super) indices: Vec<usize>,
}

pub(super) fn note_parts(p: &Value, command: &str) -> Result<Option<Vec<NotePart>>> {
    let Some(parts) = p.get("parts") else { return Ok(None) };
    let parts = parts.as_array().ok_or_else(|| bad(command, "`parts` must be an array"))?;
    let mut seen = HashSet::new();
    let mut result = Vec::with_capacity(parts.len());
    for part in parts {
        let id = clip_id(part, command)?;
        if !seen.insert(id) {
            return Err(bad(command, "a MIDI clip may occur only once in `parts`"));
        }
        result.push(NotePart { clip: id, indices: indices(part) });
    }
    Ok(Some(result))
}

/// Apply a note operation and return the selected note indices after sorting.
/// When grouping across clips, the operation reads timeline ticks and the saved starts stay local.
pub(super) fn apply_to_selected_notes(
    e: &mut Engine,
    p: &Value,
    command: &str,
    span_across_clips: bool,
    apply: impl Fn(&mut [Note]),
) -> Result<Value> {
    let session = e.session();
    let mut parts = note_parts(p, command)?.unwrap_or_else(|| {
        clip_ids_param(e, p)
            .into_iter()
            .filter_map(|clip| {
                let (_, c) = session.find_clip(clip)?;
                let ClipContent::Midi { sequence } = &c.content else { return None };
                Some(NotePart { clip, indices: (0..sequence.notes.len()).collect() })
            })
            .collect()
    });
    let mut selected = Vec::new();
    let mut ranges = Vec::with_capacity(parts.len());
    for part in &mut parts {
        part.indices.sort_unstable();
        part.indices.dedup();
        let (_, clip) = session.find_clip(part.clip).ok_or_else(|| bad(command, "no such clip"))?;
        let ClipContent::Midi { sequence } = &clip.content else { return Err(bad(command, "not a MIDI clip")) };
        let base = session.tempo.samples_to_ticks(clip.start, session.sample_rate);
        let first = selected.len();
        for &index in &part.indices {
            let mut note = *sequence.notes.get(index).ok_or_else(|| bad(command, "note index out of range"))?;
            if span_across_clips {
                note.start = base.saturating_add(note.start);
            }
            selected.push(note);
        }
        ranges.push(first..selected.len());
    }
    if span_across_clips {
        apply(&mut selected);
    } else {
        // Existing per-clip transforms restart their seeded variation for each sequence.
        for range in &ranges {
            apply(&mut selected[range.clone()]);
        }
    }
    let mut edited = Vec::with_capacity(parts.len());
    for (part, range) in parts.into_iter().zip(ranges) {
        if range.is_empty() {
            continue;
        }
        let sequence = seq_mut(e, part.clip, command)?;
        for (&index, note) in part.indices.iter().zip(&selected[range]) {
            let start = if span_across_clips { sequence.notes[index].start } else { note.start };
            sequence.notes[index] = Note { start, ..*note };
        }
        edited.push(json!({"clip": part.clip.0, "indices": sort_and_follow_notes(sequence, &part.indices.into_iter().collect())}));
    }
    Ok(json!({"notes": selected.len(), "parts": edited}))
}

fn note_delete(e: &mut Engine, p: &Value) -> Result<Value> {
    let command = "midi.note_delete";
    let parts = match note_parts(p, command)? {
        Some(parts) => parts,
        None => vec![NotePart { clip: clip_id(p, command)?, indices: indices(p) }],
    };
    let mut deleted = 0;
    for part in parts {
        let expressive = expressive_clip(e.session(), part.clip);
        let seq = seq_mut(e, part.clip, command)?;
        let selected: HashSet<_> = part.indices.into_iter().collect();
        if expressive && !selected.is_empty() {
            expression::edit(seq, |index, _| if selected.contains(&index) { expression::Edit::Delete } else { expression::Edit::Unchanged });
        }
        let before = seq.notes.len();
        let mut i = 0;
        seq.notes.retain(|_| {
            let keep = !selected.contains(&i);
            i += 1;
            keep
        });
        deleted += before - seq.notes.len();
    }
    Ok(json!({"deleted": deleted}))
}

fn notes_duplicate(e: &mut Engine, p: &Value) -> Result<Value> {
    let command = "midi.notes_duplicate";
    let semitones = i64_or(p, "semitones", 12);
    if semitones == 0 || !(-127..=127).contains(&semitones) {
        return Err(bad(command, "`semitones` must move notes by 1 to 127 semitones"));
    }
    let parts = match note_parts(p, command)? {
        Some(parts) => parts,
        None => vec![NotePart { clip: clip_id(p, command)?, indices: indices(p) }],
    };
    let mut duplicated = Vec::with_capacity(parts.len());
    for part in parts.into_iter().filter(|part| !part.indices.is_empty()) {
        let seq = seq_mut(e, part.clip, command)?;
        let mut selected = part.indices;
        selected.sort_unstable();
        selected.dedup();
        let copies = duplicate_notes(seq, &selected, semitones)?;
        duplicated.push(json!({"clip": part.clip.0, "indices": copies}));
    }
    Ok(json!({"parts": duplicated}))
}

fn duplicate_notes(seq: &mut Sequence, indices: &[usize], semitones: i64) -> Result<Vec<usize>> {
    let command = "midi.notes_duplicate";
    let start = seq.notes.len();
    let copies = indices
        .iter()
        .map(|i| {
            let mut copy = *seq.notes.get(*i).ok_or_else(|| bad(command, "note index out of range"))?;
            let pitch = i64::from(copy.pitch) + semitones;
            if !(0..=127).contains(&pitch) {
                return Err(bad(command, "a copied note would be outside the MIDI pitch range"));
            }
            copy.pitch = pitch as u8;
            Ok(copy)
        })
        .collect::<Result<Vec<_>>>()?;
    seq.notes.extend(copies);
    let copied = (start..seq.notes.len()).collect();
    Ok(sort_and_follow_notes(seq, &copied))
}

/// Clamp a shared release adjustment to keep each note positive and its end representable.
pub fn trim_note_end_delta<'a>(notes: impl IntoIterator<Item = &'a Note>, ticks: i64) -> i64 {
    notes.into_iter().fold(ticks, |delta, note| {
        let length = note.length.max(1);
        let end = note.start.max(0).saturating_add(length);
        delta.clamp(1 - length, i64::MAX - end)
    })
}

/// Clamp a shared attack adjustment to keep starts in the clip and releases fixed.
pub fn trim_note_start_delta<'a>(notes: impl IntoIterator<Item = &'a Note>, ticks: i64) -> i64 {
    notes.into_iter().fold(ticks, |delta, note| {
        let room_before = note.start.max(0);
        let room_after = note.end().saturating_sub(note.start).saturating_sub(1).max(0);
        delta.clamp(-room_before, room_after)
    })
}

fn notes_trim(e: &mut Engine, p: &Value, leading: bool) -> Result<Value> {
    let command = if leading { "midi.notes_trim_start" } else { "midi.notes_trim_end" };
    let parts = match note_parts(p, command)? {
        Some(parts) => parts,
        None => vec![NotePart { clip: clip_id(p, command)?, indices: indices(p) }],
    };
    let mut delta = i64_or(p, "ticks", 0);
    for part in &parts {
        let Some((_, clip)) = e.session().find_clip(part.clip) else { return Err(bad(command, "no such clip")) };
        let ClipContent::Midi { sequence } = &clip.content else { return Err(bad(command, "not a MIDI clip")) };
        if part.indices.iter().any(|index| *index >= sequence.notes.len()) {
            return Err(bad(command, "note index out of range"));
        }
        let notes = part.indices.iter().map(|index| &sequence.notes[*index]);
        delta = if leading { trim_note_start_delta(notes, delta) } else { trim_note_end_delta(notes, delta) };
    }
    let mut adjusted = Vec::with_capacity(parts.len());
    for part in parts.into_iter().filter(|part| !part.indices.is_empty()) {
        let indices = if delta == 0 {
            part.indices
        } else {
            let sequence = seq_mut(e, part.clip, command)?;
            let selected: HashSet<_> = part.indices.into_iter().collect();
            for index in &selected {
                let note = &mut sequence.notes[*index];
                if leading {
                    let end = note.end();
                    note.start = note.start.saturating_add(delta);
                    note.length = end.saturating_sub(note.start).max(1);
                } else {
                    note.length = note.length.max(1).saturating_add(delta);
                }
            }
            sort_and_follow_notes(sequence, &selected)
        };
        adjusted.push(json!({"clip": part.clip.0, "indices": indices}));
    }
    Ok(json!({"parts": adjusted, "ticks": delta}))
}

/// Parse directly to musical ticks. The sample clock may quantize positions at fast tempos.
fn parse_note_start(tempo: &TempoMap, input: &str) -> Option<i64> {
    let mut fields = input.split(['|', '.', ' ']).filter(|part| !part.is_empty());
    let position = BarBeat { bar: fields.next()?.parse().ok()?, beat: fields.next()?.parse().ok()?, tick: fields.next()?.parse().ok()? };
    if fields.next().is_some() || position.bar < 1 {
        return None;
    }
    let tick = tempo.tick_at_bar_beat(position);
    ((0..i64::MAX).contains(&tick) && tempo.bar_beat_at_tick(tick) == position).then_some(tick)
}

fn notes_set_start(e: &mut Engine, p: &Value) -> Result<Value> {
    let command = "midi.notes_set_start";
    let session = e.session();
    let start = str_param(p, "start")
        .and_then(|text| parse_note_start(&session.tempo, text))
        .ok_or_else(|| bad(command, "`start` must be a valid bar, beat and tick, such as 2|1|000"))?;
    let parts = match note_parts(p, command)? {
        Some(parts) => parts,
        None => vec![NotePart { clip: clip_id(p, command)?, indices: indices(p) }],
    };
    let mut first = None;
    let mut earliest_delta = i64::MIN;
    let mut latest_delta = i64::MAX;
    for part in &parts {
        let Some((_, clip)) = session.find_clip(part.clip) else { return Err(bad(command, "no such clip")) };
        let ClipContent::Midi { sequence } = &clip.content else { return Err(bad(command, "not a MIDI clip")) };
        let clip_start = session.tempo.samples_to_ticks(clip.start, session.sample_rate);
        let clip_end = session.tempo.samples_to_ticks(clip.end(), session.sample_rate);
        let length = clip_end.saturating_sub(clip_start).max(1);
        for index in &part.indices {
            let note = sequence.notes.get(*index).ok_or_else(|| bad(command, "note index out of range"))?;
            let onset = clip_start.saturating_add(note.start);
            first = Some(first.map_or(onset, |prior: i64| prior.min(onset)));
            earliest_delta = earliest_delta.max(note.start.saturating_neg());
            latest_delta = latest_delta.min((length - 1).saturating_sub(note.start));
        }
    }
    let first = first.ok_or_else(|| bad(command, "select at least one MIDI note"))?;
    let ticks = start.checked_sub(first).ok_or_else(|| bad(command, "note position is out of range"))?;
    if !(earliest_delta..=latest_delta).contains(&ticks) {
        return Err(bad(command, "the new position would move an onset outside its MIDI clip"));
    }
    let mut moved = Vec::with_capacity(parts.len());
    for part in parts.into_iter().filter(|part| !part.indices.is_empty()) {
        let indices = if ticks != 0 {
            let expressive = expressive_clip(e.session(), part.clip);
            move_notes(seq_mut(e, part.clip, command)?, &part.indices, ticks, 0, expressive)
        } else {
            part.indices
        };
        moved.push(json!({"clip": part.clip.0, "indices": indices}));
    }
    Ok(json!({"parts": moved, "start_ticks": start, "ticks": ticks}))
}

fn notes_move(e: &mut Engine, p: &Value) -> Result<Value> {
    let command = "midi.notes_move";
    let dt = i64_or(p, "ticks", 0);
    let ds = i64_or(p, "semitones", 0);
    let Some(parts) = note_parts(p, command)? else {
        let clip = clip_id(p, command)?;
        let expressive = expressive_clip(e.session(), clip);
        let seq = seq_mut(e, clip, command)?;
        let idx = indices(p);
        let dt = clip_note_delta(seq, &idx, dt);
        return Ok(json!({"moved": idx.len(), "indices": move_notes(seq, &idx, dt, ds, expressive)}));
    };
    // Use one delta for the whole selection, so a note at the beginning of a part holds
    // the whole selection in place instead of shearing it against notes in other parts.
    let mut dt = dt;
    for part in &parts {
        let Some((_, clip)) = e.session().find_clip(part.clip) else { return Err(bad(command, "no such clip")) };
        let ClipContent::Midi { sequence } = &clip.content else { return Err(bad(command, "not a MIDI clip")) };
        dt = clip_note_delta(sequence, &part.indices, dt);
    }
    let mut moved = Vec::with_capacity(parts.len());
    for part in parts {
        let expressive = expressive_clip(e.session(), part.clip);
        let seq = seq_mut(e, part.clip, command)?;
        moved.push(json!({"clip": part.clip.0, "indices": move_notes(seq, &part.indices, dt, ds, expressive)}));
    }
    Ok(json!({"parts": moved}))
}

fn clip_note_delta(seq: &Sequence, indices: &[usize], ticks: i64) -> i64 {
    let earliest = indices.iter().filter_map(|i| seq.notes.get(*i)).map(|note| note.start).min();
    earliest.map_or(ticks, |start| ticks.max(0i64.saturating_sub(start).min(0)))
}

fn move_notes(seq: &mut Sequence, idx: &[usize], dt: i64, ds: i64, expressive: bool) -> Vec<usize> {
    let selected: HashSet<_> = idx.iter().copied().collect();
    let moved = |mut note: Note| {
        note.start = note.start.saturating_add(dt).max(0);
        if ds != 0 {
            note.pitch = i64::from(note.pitch).saturating_add(ds).clamp(0, 127) as u8;
        }
        note
    };
    if expressive && !selected.is_empty() && (dt != 0 || ds != 0) {
        expression::edit(
            seq,
            |index, note| {
                if selected.contains(&index) { expression::Edit::Move(moved(note)) } else { expression::Edit::Unchanged }
            },
        );
    }
    for (i, n) in seq.notes.iter_mut().enumerate() {
        if selected.contains(&i) {
            *n = moved(*n);
        }
    }
    sort_and_follow_notes(seq, &selected)
}

type NoteValues = (i64, i64, u8, u8, u8, u8);

fn note_occurrences(notes: &[Note]) -> impl Iterator<Item = (NoteValues, usize)> {
    let mut earlier = HashMap::new();
    notes.iter().map(move |note| {
        let value = (note.start, note.length, note.pitch, note.channel, note.velocity, note.release_velocity);
        let count = earlier.entry(value).or_insert(0);
        let occurrence = *count;
        *count += 1;
        (value, occurrence)
    })
}

/// Sequence sorting is stable, so an exact duplicate keeps its order among identical notes.
pub(super) fn sort_and_follow_notes(seq: &mut Sequence, selected: &HashSet<usize>) -> Vec<usize> {
    let moved: HashSet<_> = note_occurrences(&seq.notes).enumerate().filter_map(|(i, key)| selected.contains(&i).then_some(key)).collect();
    seq.sort();
    note_occurrences(&seq.notes).enumerate().filter_map(|(i, key)| moved.contains(&key).then_some(i)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use soundcraft_model::{ChannelFormat, TrackKind};

    #[test]
    fn moving_and_deleting_an_expressive_note_keeps_other_members_and_restores_the_take_on_undo() {
        use crate::io::{MidiTakeEvent, add_midi_recording};
        use soundcraft_time::Range;

        let mut e = Engine::default();
        let track = e.session_mut().add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Expressive fixture"));
        e.session_mut().track_mut(track).unwrap().mixer.record_arm = true;
        e.execute("track.midi_expression", &json!({"track": track.0, "enabled": true})).unwrap();
        let tick_at = |tick| e.session().tempo.tick_to_samples(tick, e.session().sample_rate);
        // Original channel messages: two overlapping performances of the same pitch,
        // with member expression, one ordinary channel controller, and master bend.
        let events = [
            (96, 0x91, 64, 101),
            (144, 0x92, 64, 80),
            (168, 0xE1, 0, 78),
            (202, 0xD2, 92, 0),
            (216, 0xB1, 74, 82),
            (240, 0xA1, 64, 56),
            (244, 0xE0, 0, 66),
            (264, 0xB1, 7, 105),
            (320, 0x81, 64, 31),
            (410, 0x82, 64, 60),
        ]
        .map(|(tick, status, data1, data2)| MidiTakeEvent { at: tick_at(tick), device: 0, status, data1, data2 });
        let end = tick_at(1500);
        let take = add_midi_recording(&mut e, Range::new(0, end), &events, &["Generated keys".into()], false);
        let clip = take.clips[0];
        let sequence = |e: &Engine| {
            let ClipContent::Midi { sequence } = &e.session().find_clip(clip).unwrap().1.content else { panic!("expected recorded MIDI") };
            sequence.clone()
        };
        let original = sequence(&e);
        assert_eq!(original.notes.len(), 2);
        let moved = e.execute("midi.notes_move", &json!({"parts": [{"clip": clip.0, "indices": [0]}], "ticks": 96, "semitones": 3})).unwrap();
        let edit_index = moved["parts"][0]["indices"][0].as_u64().unwrap();
        let after_move = sequence(&e);
        assert_eq!(after_move.notes[0], original.notes[1]);
        assert_eq!((after_move.notes[1].pitch, after_move.notes[1].start), (67, 192));
        let affected = |event: &CtrlEvent| event.channel == 1 && !matches!(event.kind, CtrlKind::Cc(7));
        let mut want = original.ctrls.clone();
        for event in want.iter_mut().filter(|event| affected(event)) {
            event.tick += 96;
            if matches!(event.kind, CtrlKind::PolyPressure(_)) {
                event.kind = CtrlKind::PolyPressure(67);
            }
        }
        want.sort_by_key(|event| event.tick);
        assert_eq!(after_move.ctrls, want);

        e.execute("midi.note_delete", &json!({"parts": [{"clip": clip.0, "indices": [edit_index]}]})).unwrap();
        let after_delete = sequence(&e);
        assert_eq!(after_delete.notes, [original.notes[1]]);
        assert_eq!(after_delete.ctrls, original.ctrls.iter().copied().filter(|event| !affected(event)).collect::<Vec<_>>());
        e.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(sequence(&e), after_move);
        e.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(sequence(&e), original);
    }

    #[test]
    fn velocity_ramp_uses_timeline_positions_across_selected_midi_parts() {
        let mut e = Engine::default();
        let first_track = e.session_mut().add_track(TrackKind::Midi, ChannelFormat::Mono, Some("First"));
        let second_track = e.session_mut().add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Second"));
        let offset = e.session().tempo.tick_to_samples(480, e.session().sample_rate);
        let first = e.execute("midi.new_clip", &json!({"track": first_track.0, "start": 0, "end": 96000})).unwrap()["clip"].clone();
        let second = e.execute("midi.new_clip", &json!({"track": second_track.0, "start": offset, "end": 96000})).unwrap()["clip"].clone();
        for (clip, start) in [(&first, 0), (&first, 240), (&first, 720), (&second, 0)] {
            e.execute("midi.note_add", &json!({"clip": clip, "pitch": 60, "start_ticks": start, "velocity": 77})).unwrap();
        }
        e.execute("edit.select", &json!({"clips": [first, second]})).unwrap();
        let args = json!({"ramp":{"from":30,"to":90},"parts":[{"clip":first,"indices":[1,2]},{"clip":second,"indices":[0]}]});
        assert_eq!(e.execute("event.change_velocity", &args).unwrap()["notes"], 3);
        for (clip, expected) in [(first, vec![77, 30, 90]), (second, vec![60])] {
            let result = e.execute("midi.notes", &json!({"clip": clip})).unwrap();
            let velocities: Vec<_> = result["notes"].as_array().unwrap().iter().map(|note| note["velocity"].as_u64().unwrap()).collect();
            assert_eq!(velocities, expected);
        }
    }

    #[test]
    fn create_clip_add_edit_move_delete() {
        let mut e = Engine::default();
        let t = e.session_mut().add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Keys"));
        let r = e.execute("midi.new_clip", &json!({"track": t.0})).unwrap();
        let clip = r["clip"].as_u64().unwrap();
        e.execute("midi.note_add", &json!({"clip": clip, "pitch": 60, "start_ticks": 0})).unwrap();
        e.execute("midi.note_add", &json!({"clip": clip, "pitch": 64, "start_ticks": 480})).unwrap();
        e.execute("midi.note_edit", &json!({"clip": clip, "index": 0, "velocity": 30})).unwrap();
        e.execute("midi.notes_move", &json!({"clip": clip, "indices": [1], "semitones": 3})).unwrap();
        let n = e.execute("midi.notes", &json!({"clip": clip})).unwrap();
        assert_eq!(n["notes"][0]["velocity"], 30);
        assert_eq!(n["notes"][1]["pitch"], 67);
        e.execute("midi.note_delete", &json!({"clip": clip, "indices": [0]})).unwrap();
        assert_eq!(e.execute("midi.notes", &json!({"clip": clip})).unwrap()["notes"].as_array().map(Vec::len), Some(1));
        assert!(e.execute("midi.note_edit", &json!({"clip": clip, "index": 99})).is_err());
    }

    #[test]
    fn notes_move_left_past_zero_keeps_spacing() {
        let mut e = Engine::default();
        let t = e.session_mut().add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Keys"));
        let r = e.execute("midi.new_clip", &json!({"track": t.0})).unwrap();
        let clip = r["clip"].as_u64().unwrap();
        for s in [100, 200, 300] {
            e.execute("midi.note_add", &json!({"clip": clip, "pitch": 60, "start_ticks": s})).unwrap();
        }
        e.execute("midi.notes_move", &json!({"clip": clip, "indices": [0, 1], "ticks": -150})).unwrap();
        let n = e.execute("midi.notes", &json!({"clip": clip})).unwrap();
        let starts: Vec<i64> = n["notes"].as_array().unwrap().iter().map(|x| x["start"].as_i64().unwrap()).collect();
        assert_eq!(starts, [0, 100, 300]);
    }

    #[test]
    fn notes_move_without_left_overflow_does_not_shift_selection() {
        let mut e = Engine::default();
        let t = e.session_mut().add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Keys"));
        let clip = e.execute("midi.new_clip", &json!({"track": t.0})).unwrap()["clip"].as_u64().unwrap();
        for s in [0, 100] {
            e.execute("midi.note_add", &json!({"clip": clip, "pitch": 60, "start_ticks": s})).unwrap();
        }
        seq_mut(&mut e, ClipId(clip), "test").unwrap().notes[0].start = -50;
        e.execute("midi.notes_move", &json!({"clip": clip, "indices": [0, 1], "ticks": 0})).unwrap();
        let n = e.execute("midi.notes", &json!({"clip": clip})).unwrap();
        let starts: Vec<i64> = n["notes"].as_array().unwrap().iter().map(|x| x["start"].as_i64().unwrap()).collect();
        assert_eq!(starts, [0, 100]);
    }

    #[test]
    fn notes_move_huge_params_do_not_overflow() {
        let mut e = Engine::default();
        let t = e.session_mut().add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Keys"));
        let r = e.execute("midi.new_clip", &json!({"track": t.0})).unwrap();
        let clip = r["clip"].as_u64().unwrap();
        e.execute("midi.note_add", &json!({"clip": clip, "pitch": 60, "start_ticks": 480})).unwrap();
        e.execute("midi.notes_move", &json!({"clip": clip, "indices": [0], "ticks": i64::MAX})).unwrap();
        let n = e.execute("midi.notes", &json!({"clip": clip})).unwrap();
        assert_eq!(n["notes"][0]["start"], i64::MAX);
        e.execute("midi.notes_move", &json!({"clip": clip, "indices": [0], "semitones": i64::MAX})).unwrap();
        let n = e.execute("midi.notes", &json!({"clip": clip})).unwrap();
        assert_eq!(n["notes"][0]["pitch"], 127);
    }

    #[test]
    fn notes_move_reports_where_the_moved_notes_went() {
        let mut e = Engine::default();
        let t = e.session_mut().add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Keys"));
        let clip = e.execute("midi.new_clip", &json!({"track": t.0})).unwrap()["clip"].as_u64().unwrap();
        for start in [0, 480, 960] {
            e.execute("midi.note_add", &json!({"clip": clip, "pitch": 60, "start_ticks": start})).unwrap();
        }
        let r = e.execute("midi.notes_move", &json!({"clip": clip, "indices": [0], "ticks": 720})).unwrap();
        assert_eq!(r["indices"], json!([1]));
        let notes = e.execute("midi.notes", &json!({"clip": clip})).unwrap();
        assert_eq!(notes["notes"][1]["start"], 720);
    }

    #[test]
    fn rejects_audio_tracks() {
        let mut e = Engine::default();
        let t = e.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, None);
        assert!(e.execute("midi.new_clip", &json!({"track": t.0})).is_err());
    }
}

#[cfg(test)]
mod note_identity_tests {
    use super::*;

    #[test]
    fn moving_into_an_identical_note_keeps_the_moved_occurrence_selected() {
        let note = Note { start: 0, length: 120, pitch: 60, channel: 0, velocity: 100, release_velocity: 64, muted: false };
        let mut seq = Sequence { notes: vec![note, Note { pitch: 61, ..note }], ..Default::default() };
        let selected = move_notes(&mut seq, &[1], 0, -1, false);
        assert_eq!(selected, vec![1]);
        assert_eq!(seq.notes, vec![note, note]);
    }
}
