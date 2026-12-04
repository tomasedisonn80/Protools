//! Event menu: time/tempo operations, MIDI operations, markers.
use super::{
    CommandSpec, always, bad, bool_or, clip_ids_param, f32_or, f64_or, has_selection, has_tracks, i64_or, position_param, range_param, str_param,
    track_param,
};

use crate::{Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_midi::ops::{DEFAULT_SEED, DiatonicKey, DurationCurve, DurationOp, QuantizeOptions, VelocityOp, VelocityTransform};
use soundcraft_model::{
    BeatUnit, ClipContent, ClipId, MarkerId, MarkerKind, MeterClick, Session, SessionPosition, TempoNotation, TrackId, TrackPitch, ZoomToggle,
};
use soundcraft_time::{GridValue, MeterEvent, NoteValue, Samples, TICKS_PER_QUARTER, TempoEvent, TempoMap};
use std::collections::{BTreeMap, BTreeSet};

fn marker_zoom_key(id: MarkerId) -> String {
    format!("markers.zoom.{}=", id.0)
}

fn marker_zoom_layout(s: &Session, id: MarkerId) -> Option<&str> {
    let key = marker_zoom_key(id);
    s.edit.flags.range(key.clone()..).next()?.strip_prefix(&key)
}

pub fn marker_has_zoom_layout(s: &Session, id: MarkerId) -> bool {
    marker_zoom_layout(s, id).is_some()
}

#[derive(serde::Serialize, serde::Deserialize)]
struct MarkerTrackRecall {
    tracks: Vec<TrackId>,
    enabled: bool,
}

fn marker_track_recall_key(id: MarkerId) -> String {
    format!("markers.track_recall.{}=", id.0)
}

fn marker_track_recall(s: &Session, id: MarkerId) -> Option<MarkerTrackRecall> {
    let key = marker_track_recall_key(id);
    serde_json::from_str(s.edit.flags.range(key.clone()..).next()?.strip_prefix(&key)?).ok()
}

pub fn marker_recall_tracks_enabled(s: &Session, id: MarkerId) -> Option<bool> {
    marker_track_recall(s, id).map(|saved| saved.enabled)
}

fn requested_track_recall(p: &Value, command: &str) -> Result<Option<bool>> {
    p.get("recall_tracks").map(|v| v.as_bool().ok_or_else(|| bad(command, "`recall_tracks` must be true or false"))).transpose()
}

fn clear_marker_track_recall(s: &mut Session, id: MarkerId) {
    let key = marker_track_recall_key(id);
    s.edit.flags.retain(|f| !f.starts_with(&key));
}

fn store_marker_track_recall(s: &mut Session, id: MarkerId, saved: MarkerTrackRecall, command: &str) -> Result<()> {
    let data = serde_json::to_string(&saved).map_err(|err| bad(command, format!("could not store track recall: {err}")))?;
    clear_marker_track_recall(s, id);
    s.edit.flags.insert(format!("{}{data}", marker_track_recall_key(id)));
    Ok(())
}

const MUSICAL_MARKER: &str = "markers.musical.";

fn marker_rgb(value: &Value, command: &str) -> Result<[u8; 3]> {
    let rgb = value.as_array().filter(|a| a.len() == 3).ok_or_else(|| bad(command, "a color must be [r,g,b]"))?;
    let component =
        |i: usize| rgb[i].as_u64().and_then(|v| u8::try_from(v).ok()).ok_or_else(|| bad(command, "color components must be integers 0..=255"));
    Ok([component(0)?, component(1)?, component(2)?])
}

fn marker_color(p: &Value, command: &str) -> Result<Option<Option<[u8; 3]>>> {
    p.get("color").map(|value| if value.is_null() { Ok(None) } else { marker_rgb(value, command).map(Some) }).transpose()
}

fn new_marker_color(p: &Value, marker_id: u64, kind: MarkerKind) -> Result<Option<[u8; 3]>> {
    let command = "markers.add";
    let auto = p.get("auto_color").map_or(Some(false), Value::as_bool).ok_or_else(|| bad(command, "`auto_color` must be true or false"))?;
    if let Some(explicit) = marker_color(p, command)? {
        return Ok(explicit);
    }
    if !auto || kind == MarkerKind::None {
        return Ok(None);
    }
    let explicit_palette = p
        .get("palette")
        .map(|value| {
            let colors = value.as_array().filter(|a| !a.is_empty()).ok_or_else(|| bad(command, "`palette` must contain at least one color"))?;
            colors.iter().map(|color| marker_rgb(color, command)).collect::<Result<Vec<_>>>()
        })
        .transpose()?;
    let palette = explicit_palette.as_deref().unwrap_or(&soundcraft_model::TRACK_COLORS);
    // Stable per marker so recovering the command journal picks the same swatch.
    let mixed = marker_id.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let index = ((mixed >> 32) % palette.len() as u64) as usize;
    Ok(Some(palette[index]))
}

fn musical_marker_key(id: MarkerId) -> String {
    format!("{MUSICAL_MARKER}{}=", id.0)
}

fn marker_ticks(s: &Session, id: MarkerId) -> Option<(i64, i64)> {
    let key = musical_marker_key(id);
    let (start, end) = s.edit.flags.range(key.clone()..).next()?.strip_prefix(&key)?.split_once(':')?;
    Some((start.parse().ok()?, end.parse().ok()?))
}

pub fn marker_is_musical(s: &Session, id: MarkerId) -> bool {
    marker_ticks(s, id).is_some()
}

fn marker_reference(p: &Value, command: &str) -> Result<Option<bool>> {
    match p.get("reference") {
        None => Ok(None),
        Some(v) => match v.as_str() {
            Some("musical") => Ok(Some(true)),
            Some("absolute") => Ok(Some(false)),
            _ => Err(bad(command, "`reference` must be musical or absolute")),
        },
    }
}

fn clear_marker_ticks(s: &mut Session, id: MarkerId) {
    let key = musical_marker_key(id);
    if let Some(flag) = s.edit.flags.range(key.clone()..).next().filter(|f| f.starts_with(&key)).cloned() {
        s.edit.flags.remove(&flag);
    }
}

pub(crate) fn set_marker_ticks(s: &mut Session, id: MarkerId) {
    if let Some(m) = s.marker(id) {
        let start = s.tempo.samples_to_ticks(m.start, s.sample_rate);
        let end = s.tempo.samples_to_ticks(m.end, s.sample_rate);
        clear_marker_ticks(s, id);
        s.edit.flags.insert(format!("{}{start}:{end}", musical_marker_key(id)));
    }
}

pub(crate) fn project_musical_markers(e: &mut Engine) {
    let s = e.session();
    if !s.edit.flags.range(MUSICAL_MARKER.to_string()..).next().is_some_and(|f| f.starts_with(MUSICAL_MARKER)) {
        return;
    }
    let positions: BTreeMap<_, _> = s
        .markers
        .iter()
        .filter_map(|m| {
            let (start, end) = marker_ticks(s, m.id)?;
            let project = |tick: i64| s.tempo.tick_to_samples(tick.max(0), s.sample_rate).clamp(0, super::MAX_POSITION);
            let start = project(start);
            let end = project(end).max(start);
            ((start, end) != (m.start, m.end)).then_some((m.id, (start, end)))
        })
        .collect();
    if !positions.is_empty() {
        let s = e.session_mut();
        for m in &mut s.markers {
            if let Some(&(start, end)) = positions.get(&m.id) {
                (m.start, m.end) = (start, end);
            }
        }
        s.markers.sort_by_key(|m| m.start);
    }
}
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "event.tempo",
            "Tempo Change",
            [],
            None,
            "{bpm, beat_unit?: 1/4|1/4.|1/8t|etc. (default BPM in quarter notes), at?: position (default session start)}",
            always,
            tempo
        ),
        cmd!("event.tempo_remove", "Remove Tempo Change", [], None, "{at}", always, |e, p| {
            let at = position_param(e, "event.tempo_remove", p, "at")?.unwrap_or(0);
            let s = e.session_mut();
            let tick = s.tempo.samples_to_ticks(at, s.sample_rate);
            let removed = s.tempo.remove_tempo(tick);
            if removed {
                s.set_tempo_unit(tick, BeatUnit::QUARTER);
            }
            Ok(json!({"removed": removed}))
        }),
        cmd!(
            "event.tempo_tap",
            "Tap Tempo",
            [],
            None,
            "{taps: [4–9 increasing timestamps in seconds], at?: position (default playhead)}",
            always,
            tap_tempo
        ),
        cmd!("event.tempo_move", "Move Tempo Point", [], None, "{tick, to_tick?: integer, bpm?: quarter-note BPM}", always, tempo_move),
        cmd!(noundo "event.tempo_copy", "Copy Tempo Events", [], None, "{ticks: [tempo event tick]}", always, tempo_copy),
        cmd!("event.tempo_paste", "Paste Tempo Events", [], None, "{at?: position (default selection start)}", always, tempo_paste),
        cmd!(
            "event.meter",
            "Change Meter...",
            ["Event", "Time Operations"],
            None,
            "{numerator, denominator, at?: position, exact?: bool, click_unit?: meter_beat|1/4.|1/8|etc.}",
            always,
            meter
        ),
        cmd!(
            "event.tempo_scale",
            "Scale...",
            ["Event", "Tempo Operations"],
            None,
            "{factor, ticks?: [tempo event tick] (default whole map)}",
            always,
            tempo_scale
        ),
        cmd!(
            "event.tempo_nudge",
            "Nudge Tempo Events",
            [],
            None,
            "{ticks: [tempo event tick], direction?: 1|-1, step_ticks?: positive integer (default Nudge value)}",
            always,
            tempo_nudge
        ),
        cmd!(
            "event.tempo_draw",
            "Apply Drawn Tempo Curve",
            [],
            None,
            "{points: [{tick, bpm}], interval_ticks: positive integer}",
            always,
            tempo_draw
        ),
        cmd!("event.tempo_constant", "Constant...", ["Event", "Tempo Operations"], None, "{bpm, start?, end?}", always, tempo_constant),
        cmd!("event.insert_time", "Insert Time...", ["Event", "Time Operations"], None, "{start?, length | end}", has_tracks, insert_time),
        cmd!("event.cut_time", "Cut Time...", ["Event", "Time Operations"], None, "{start?, end?}", has_tracks, cut_time),
        cmd!(
            "event.quantize",
            "Quantize...",
            ["Event", "MIDI Operations"],
            Some("Alt+0"),
            "{grid?: 1/16 | ticks, strength?: 100, swing?: 0, target?: starts|releases, origin_ticks?: signed offset, include_within?: percent of half grid (default 100), exclude_within?: percent of half grid (default 0), random?: percent of half grid (default 0), seed?: u64, include_audio?: bool (session grid, attacks only), clips?, parts?}",
            has_selection,
            quantize
        ),
        cmd!(
            "event.transpose",
            "Transpose...",
            ["Event", "MIDI Operations"],
            Some("Alt+T"),
            "{semitones, clips?} | {degrees, clips? | parts?} (uses the session key at each attack)",
            has_selection,
            transpose
        ),
        cmd!(
            "event.change_velocity",
            "Change Velocity...",
            ["Event", "MIDI Operations"],
            None,
            "{set?|add?|scale?|min?,max?|release_add?: signed note-off offset, clips?} | {scale?, add?, humanize: 0..127, min?, max?, seed?, clips? | parts?} | {ramp: {from, to}, clips? | parts?}",
            has_selection,
            velocity
        ),
        cmd!(
            "event.change_duration",
            "Change Duration...",
            ["Event", "MIDI Operations"],
            Some("Alt+P"),
            "{set?|add?|scale?|legato?: signed gap in ticks (negative overlaps)|remove_overlap?: gap in ticks|ramp?: {from, to, curve?: linear|ease_in|ease_out}|sustain?: {remove_processed?: bool}, clips?}",
            has_selection,
            duration
        ),
        cmd!("event.remove_duplicate_notes", "Remove Duplicate Notes", ["Event"], None, "{clips?}", has_selection, |e, p| {
            let ids = clip_ids_param(e, p);
            let s = e.session_mut();
            let mut n = 0;
            for id in ids {
                if let Some(c) = s.find_clip_mut(id)
                    && let ClipContent::Midi { sequence } = &mut c.content
                {
                    n += sequence.remove_duplicates()
                }
            }
            Ok(json!({"removed": n}))
        }),
        cmd!(
            "event.add_key_change",
            "Add Key Change...",
            ["Event"],
            None,
            "{key?: 'C major', at?: position, constrain?: bool | transpose?: bool (default neither), end?: position (up to the next key change)}",
            always,
            add_key_change
        ),
        cmd!(
            "event.renumber_bars",
            "Renumber Bars...",
            ["Event"],
            None,
            "{bar: integer, at?: position (default selection start)}",
            always,
            renumber_bars
        ),
        cmd!("event.all_notes_off", "All MIDI Notes Off", ["Event"], Some("Cmd+Shift+."), "{}", always, |e, _| {
            e.transport_requests.push(crate::TransportRequest::AllNotesOff);
            Ok(json!({}))
        }),
        cmd!("event.midi_note", "Add MIDI Note", [], None, "{clip, pitch, start_ticks, length_ticks, velocity?: 100}", has_selection, add_note),
        cmd!(
            "markers.add",
            "New Memory Location",
            [],
            Some("Enter"),
            "{name?, at?, start?, end?, kind?: marker|selection|none, ruler?: 1..5, track?: id|name, reference?: absolute|musical, recall_tracks?: bool, name_from_position?: bool, color?: [r,g,b]|null, auto_color?: bool, palette?: [[r,g,b],...]}",
            always,
            add_marker
        ),
        cmd!("markers.delete", "Delete Memory Location", [], None, "{number | id}", always, delete_marker),
        cmd!(
            "markers.edit",
            "Edit Memory Location",
            [],
            None,
            "{number | id, name?, comments?, at?, color?: [r,g,b] | null, reference?: absolute|musical, recall_tracks?: bool}",
            always,
            edit_marker
        ),
        cmd!(
            "markers.rename_batch",
            "Number Marker Names",
            [],
            None,
            "{ids: [marker IDs], prefix?, start_number?: 1, digits?: 2}",
            always,
            super::marker_batch::rename
        ),
        cmd!(noundo "markers.recall", "Recall Memory Location", [], Some("Period + n + Period"), "{number | id | name, extend?: bool}", always, recall_marker),
        cmd!(noundo "markers.next", "Go to Next Marker", [], None, "{}", always, |e, _| step_marker(e, 1)),
        cmd!(noundo "markers.previous", "Go to Previous Marker", [], None, "{}", always, |e, _| step_marker(e, -1)),
    ]
}

fn tempo(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "event.tempo";
    let bpm = f64_or(p, "bpm", f64::NAN);
    let unit = p
        .get("beat_unit")
        .map(|unit| unit.as_str().and_then(BeatUnit::by_id).ok_or_else(|| bad(id, "give a note value such as 1/4 or dotted 1/4.")))
        .transpose()?;
    let quarter_bpm = unit.map_or(bpm, |unit| bpm * unit.quarter_ratio());
    let at = position_param(e, id, p, "at")?.or(position_param(e, id, p, "start")?).unwrap_or(0);
    let s = e.session_mut();
    let tick = s.tempo.samples_to_ticks(at, s.sample_rate).max(0);
    s.tempo.set_tempo(tick, quarter_bpm).map_err(|err| bad(id, err.to_string()))?;
    if let Some(unit) = unit {
        s.set_tempo_unit(tick, unit);
    }
    let unit = s.tempo_unit(tick);
    Ok(json!({"tick": tick, "bpm": quarter_bpm, "beat_unit": unit.id(), "authored_bpm": quarter_bpm / unit.quarter_ratio()}))
}

fn tap_tempo(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "event.tempo_tap";
    let timestamps = p
        .get("taps")
        .and_then(Value::as_array)
        .filter(|taps| taps.len() <= crate::tap_tempo::MAX_TAPS)
        .ok_or_else(|| bad(id, "give four to nine tap timestamps in seconds"))?;
    let taps: Vec<_> =
        timestamps.iter().map(|stamp| stamp.as_f64().ok_or_else(|| bad(id, "tap timestamps must be numbers"))).collect::<Result<_>>()?;
    let bpm = crate::tap_tempo::estimate(&taps).map_err(|error| bad(id, error))?;
    let explicit = position_param(e, id, p, "at")?;
    let s = e.session();
    let at = explicit.unwrap_or(if e.transport.playing { e.transport.position } else { s.edit.playhead });
    let tick = s.tempo.samples_to_ticks(at, s.sample_rate);
    let events = s.tempo.tempos();
    let index = events.partition_point(|event| event.tick <= tick).saturating_sub(1);
    let event = events.get(index).ok_or_else(|| bad(id, "the session has no tempo event"))?;
    let tick = event.tick;
    if event.bpm != bpm {
        e.session_mut().tempo.set_tempo(tick, bpm).map_err(|error| bad(id, error.to_string()))?;
    }
    Ok(json!({"tick": tick, "bpm": bpm}))
}

fn tempo_move(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "event.tempo_move";
    let tick = p.get("tick").and_then(Value::as_i64).ok_or_else(|| bad(id, "give the original tempo event tick"))?;
    let s = e.session();
    let events = s.tempo.tempos();
    let pos = events.binary_search_by_key(&tick, |event| event.tick).map_err(|_| bad(id, "no tempo event at that tick"))?;
    let to = p
        .get("to_tick")
        .map_or(Some(tick), Value::as_i64)
        .filter(|tick| (0..=super::MAX_POSITION).contains(tick))
        .ok_or_else(|| bad(id, "the destination must be a tick inside the session"))?;
    let bpm = p
        .get("bpm")
        .map_or(Some(events[pos].bpm), Value::as_f64)
        .filter(|bpm| (5.0..=1000.0).contains(bpm))
        .ok_or_else(|| bad(id, "the tempo must be between 5 and 1000 BPM"))?;
    if tick == 0 && to != tick {
        return Err(bad(id, "the initial tempo must stay at the start of the session"));
    }
    if to != tick && events.binary_search_by_key(&to, |event| event.tick).is_ok() {
        return Err(bad(id, "the destination already contains a tempo event"));
    }
    if to != tick || bpm != events[pos].bpm {
        let mut tempos = events.to_vec();
        tempos[pos] = TempoEvent { tick: to, bpm };
        tempos.sort_unstable_by_key(|event| event.tick);
        let map = conductor_map(id, &tempos, s.tempo.meters())?;
        let s = e.session_mut();
        s.tempo = map;
        if to != tick {
            s.relocate_tempo_units(&[(tick, to)]);
        }
    }
    Ok(json!({"ticks": [to], "bpm": bpm}))
}

/// Compose an edited map through the shared session format so its derived tempo index is built once.
pub(super) fn conductor_map(id: &str, tempos: &[TempoEvent], meters: &[MeterEvent]) -> Result<TempoMap> {
    serde_json::from_value(json!({"tempos": tempos, "meters": meters})).map_err(|err| bad(id, err.to_string()))
}

fn selected_tempo_ticks(p: &Value, id: &str, map: &TempoMap) -> Result<BTreeSet<i64>> {
    let ticks = p
        .get("ticks")
        .and_then(Value::as_array)
        .filter(|ticks| !ticks.is_empty())
        .ok_or_else(|| bad(id, "give a non-empty array of tempo event ticks"))?;
    ticks
        .iter()
        .map(|tick| {
            tick.as_i64()
                .filter(|tick| map.tempos().binary_search_by_key(tick, |ev| ev.tick).is_ok())
                .ok_or_else(|| bad(id, "each tick must identify an existing tempo event"))
        })
        .collect()
}

fn tempo_copy(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "event.tempo_copy";
    let s = e.session();
    let selected = selected_tempo_ticks(p, id, &s.tempo)?;
    let first = selected.first().copied().ok_or_else(|| bad(id, "select tempo events to copy"))?;
    let tempos = s
        .tempo
        .tempos()
        .iter()
        .filter(|event| selected.contains(&event.tick))
        .map(|event| crate::CopiedTempo { offset: event.tick - first, bpm: event.bpm, unit: s.tempo_unit(event.tick) })
        .collect();
    e.clipboard = crate::Clipboard { tempos, ..Default::default() };
    Ok(json!({"copied": selected.len()}))
}

fn tempo_paste(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "event.tempo_paste";
    if e.clipboard.tempos.is_empty() {
        return Err(bad(id, "copy tempo events first"));
    }
    let requested = position_param(e, id, p, "at")?;
    let s = e.session();
    let at = requested.unwrap_or(s.edit.selection.start);
    let start = s.tempo.samples_to_ticks(at, s.sample_rate);
    let mut tempos = s.tempo.tempos().to_vec();
    let mut pasted = Vec::with_capacity(e.clipboard.tempos.len());
    for event in &e.clipboard.tempos {
        let tick = start.saturating_add(event.offset);
        if event.offset < 0 || !(0..=super::MAX_POSITION).contains(&tick) || !(5.0..=1000.0).contains(&event.bpm) {
            return Err(bad(id, "the pasted tempo pattern must fit inside the session"));
        }
        tempos.push(TempoEvent { tick, bpm: event.bpm });
        pasted.push((tick, event.unit));
    }
    tempos.sort_unstable_by_key(|event| event.tick);
    if tempos.windows(2).any(|pair| pair[0].tick == pair[1].tick) {
        return Err(bad(id, "the destination already contains a tempo event"));
    }
    let map = conductor_map(id, &tempos, s.tempo.meters())?;
    let s = e.session_mut();
    s.tempo = map;
    for &(tick, unit) in &pasted {
        s.set_tempo_unit(tick, unit);
    }
    Ok(json!({"ticks": pasted.iter().map(|(tick, _)| tick).collect::<Vec<_>>()}))
}

fn tempo_scale(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "event.tempo_scale";
    let factor = p
        .get("factor")
        .map_or(Some(1.0), Value::as_f64)
        .filter(|factor| factor.is_finite() && *factor > 0.0)
        .ok_or_else(|| bad(id, "factor must be positive"))?;
    if p.get("ticks").is_none() {
        e.session_mut().tempo.scale_tempos(factor).map_err(|err| bad(id, err.to_string()))?;
        return Ok(json!({}));
    }
    let map = &e.session().tempo;
    let selected = selected_tempo_ticks(p, id, map)?;
    if factor != 1.0 {
        let mut tempos = map.tempos().to_vec();
        for ev in tempos.iter_mut().filter(|ev| selected.contains(&ev.tick)) {
            ev.bpm *= factor;
            if !(5.0..=1000.0).contains(&ev.bpm) {
                return Err(bad(id, "scaled tempos must be between 5 and 1000 BPM"));
            }
        }
        e.session_mut().tempo = conductor_map(id, &tempos, map.meters())?;
    }
    Ok(json!({"scaled": selected.len()}))
}

fn tempo_nudge(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "event.tempo_nudge";
    let s = e.session();
    let map = &s.tempo;
    let selected = selected_tempo_ticks(p, id, map)?;
    let first = *selected.first().ok_or_else(|| bad(id, "select tempo events to nudge"))?;
    if first == 0 {
        return Err(bad(id, "the initial tempo must stay at the start of the session"));
    }
    let direction =
        p.get("direction").map_or(Some(1), Value::as_i64).filter(|dir| matches!(dir, -1 | 1)).ok_or_else(|| bad(id, "direction must be 1 or -1"))?;
    let step = if let Some(step) = p.get("step_ticks") {
        step.as_i64().filter(|n| (1..=super::MAX_POSITION).contains(n)).ok_or_else(|| bad(id, "step_ticks must be positive"))?
    } else if let GridValue::Note { value, dotted, triplet } = s.edit.nudge {
        let base = if value == NoteValue::Bar { map.meter_at_tick(first).ticks_per_bar() } else { value.ticks() };
        let dotted = if dotted { base * 3 / 2 } else { base };
        if triplet { (dotted * 2 / 3).max(1) } else { dotted }
    } else {
        let at = map.tick_to_samples(first, s.sample_rate);
        let step = s.edit.nudge.step_samples(at, s.sample_rate, map, s.frame_rate);
        map.samples_to_ticks(at.saturating_add(step), s.sample_rate).saturating_sub(first).max(1)
    };
    let offset = step * direction;
    let mut tempos = map.tempos().to_vec();
    let mut moved = Vec::with_capacity(selected.len());
    for ev in tempos.iter_mut().filter(|ev| selected.contains(&ev.tick)) {
        ev.tick = ev.tick.saturating_add(offset);
        if !(1..=super::MAX_POSITION).contains(&ev.tick) {
            return Err(bad(id, "the selected tempos would move outside the session"));
        }
        moved.push(ev.tick);
    }
    tempos.sort_unstable_by_key(|ev| ev.tick);
    if tempos.windows(2).any(|pair| pair[0].tick == pair[1].tick) {
        return Err(bad(id, "the destination already contains a tempo event"));
    }
    let new_map = conductor_map(id, &tempos, map.meters())?;
    let moves: Vec<_> = selected.into_iter().zip(moved.iter().copied()).collect();
    let s = e.session_mut();
    s.tempo = new_map;
    s.relocate_tempo_units(&moves);
    Ok(json!({"ticks": moved, "by_ticks": offset}))
}

/// Stretch selected steps in sample time while leaving their piecewise rates intact. The first
/// selected tick anchors the pattern. Integrate the rebuilt map in event order because converting
/// each destination through the original map would use the wrong preceding tempo after a move.
pub(super) fn stretch_tempo_events(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "event.tempo_stretch";
    let s = e.session();
    let map = &s.tempo;
    let selected = selected_tempo_ticks(p, id, map)?;
    let first = selected.first().copied().ok_or_else(|| bad(id, "select tempo events to stretch"))?;
    let last = selected.last().copied().filter(|last| *last > first).ok_or_else(|| bad(id, "select at least two tempo events"))?;
    let events = map.tempos();
    let start = events.partition_point(|event| event.tick < first);
    let end = events.partition_point(|event| event.tick <= last);
    let region = &events[start..end];
    let samples_per_minute = s.sample_rate.as_f64() * 60.0 / TICKS_PER_QUARTER as f64;
    let intervals: Vec<_> = region
        .windows(2)
        .map(|pair| {
            let samples_per_tick = samples_per_minute / pair[0].bpm;
            ((pair[1].tick - pair[0].tick) as f64 * samples_per_tick, samples_per_tick)
        })
        .collect();
    let original_span = intervals.iter().map(|(length, _)| length).sum::<f64>();
    let factor = match position_param(e, id, p, "length")? {
        Some(length) if length > 0 => length as f64 / original_span,
        Some(_) => return Err(bad(id, "give a positive pattern length")),
        None => f64_or(p, "factor", f64::NAN),
    };
    if !factor.is_finite() || factor <= 0.0 {
        return Err(bad(id, "give a positive factor or a new pattern length"));
    }
    if map.tick_to_samples(first, s.sample_rate) as f64 + original_span * factor > super::MAX_POSITION as f64 {
        return Err(bad(id, "the stretched pattern would extend beyond the session"));
    }

    let mut other = events[start + 1..].iter().filter(|event| !selected.contains(&event.tick)).peekable();
    let mut moves = Vec::new();
    let mut new_ticks = vec![first];
    let mut tempos = events.to_vec();
    let (mut src, mut dst, mut previous) = (0.0, 0.0, first);
    for (event, (duration, samples_per_tick)) in tempos[start + 1..end].iter_mut().zip(intervals) {
        src += duration;
        let tick = event.tick;
        let destination = if selected.contains(&tick) {
            let step = soundcraft_time::to_samples((src * factor - dst) / samples_per_tick);
            let next = previous.saturating_add(step);
            if next <= previous || other.peek().is_some_and(|event| next >= event.tick) {
                return Err(bad(id, "stretched events would collide or cross another tempo change"));
            }
            if next > super::MAX_POSITION {
                return Err(bad(id, "the stretched pattern would extend beyond the session"));
            }
            if next != tick {
                moves.push((tick, next));
            }
            new_ticks.push(next);
            next
        } else {
            other.next();
            tick
        };
        event.tick = destination;
        dst += (destination - previous) as f64 * samples_per_tick;
        previous = destination;
    }
    if !moves.is_empty() {
        let new_map = conductor_map(id, &tempos, map.meters())?;
        let s = e.session_mut();
        s.tempo = new_map;
        s.relocate_tempo_units(&moves);
    }
    Ok(json!({"ticks": new_ticks, "factor": factor, "length": soundcraft_time::to_samples(dst)}))
}

fn tempo_draw(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "event.tempo_draw";
    let raw = p
        .get("points")
        .and_then(Value::as_array)
        .filter(|points| points.len() <= crate::tempo_draw::MAX_TRACE_POINTS)
        .ok_or_else(|| bad(id, "give an array of up to 4096 tempo points"))?;
    let points: Vec<TempoEvent> = raw
        .iter()
        .map(|point| {
            let tick = point.get("tick").and_then(Value::as_i64).ok_or_else(|| bad(id, "every tempo point needs an integer tick"))?;
            let bpm = point.get("bpm").and_then(Value::as_f64).ok_or_else(|| bad(id, "every tempo point needs a BPM value"))?;
            Ok(TempoEvent { tick, bpm })
        })
        .collect::<Result<_>>()?;
    let interval = p.get("interval_ticks").and_then(Value::as_i64).ok_or_else(|| bad(id, "give interval_ticks in musical ticks"))?;
    let curve = crate::tempo_draw::sample(&points, interval).map_err(|err| bad(id, err))?;
    let s = e.session();
    let start = curve[0].tick;
    let end = curve[curve.len() - 1].tick;
    let events = s.tempo.tempos();
    let before = events.partition_point(|event| event.tick < start);
    let after = events.partition_point(|event| event.tick <= end);
    let resume = end + 1;
    let mut tempos = Vec::with_capacity(before + curve.len() + 1 + events.len() - after);
    tempos.extend_from_slice(&events[..before]);
    tempos.extend_from_slice(&curve);
    if events.get(after).is_none_or(|event| event.tick != resume) {
        tempos.push(TempoEvent { tick: resume, bpm: s.tempo.tempo_at_tick(resume) });
    }
    tempos.extend_from_slice(&events[after..]);
    let replaced: Vec<_> = events[before..after].iter().map(|event| event.tick).collect();
    let new_map = conductor_map(id, &tempos, s.tempo.meters())?;
    let s = e.session_mut();
    s.tempo = new_map;
    for tick in replaced {
        s.set_tempo_unit(tick, BeatUnit::QUARTER);
    }
    Ok(json!({"start_tick": start, "end_tick": end, "points": curve.len()}))
}

fn tempo_constant(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "event.tempo_constant";
    let r = range_param(e, id, p)?;
    let s = e.session();
    let (t0, t1) = (s.tempo.samples_to_ticks(r.start, s.sample_rate), s.tempo.samples_to_ticks(r.end, s.sample_rate));
    let bpm = f64_or(p, "bpm", f64::NAN);
    let s = e.session_mut();
    if t1 <= t0 {
        // An empty range sets the tempo at its start, which may come from the selection.
        s.tempo.set_tempo(t0, bpm).map_err(|err| bad(id, err.to_string()))?;
        return Ok(json!({"tick": t0, "bpm": bpm}));
    }
    // Read before the edit: the end is a musical position, and the new tempo moves it in samples.
    let after = s.tempo.tempo_at_tick(t1);
    let had_end = s.tempo.tempos().iter().any(|x| x.tick == t1);
    s.tempo.set_tempo(t0, bpm).map_err(|err| bad(id, err.to_string()))?;
    let inside: Vec<i64> = s.tempo.tempos().iter().map(|x| x.tick).filter(|t| *t > t0 && *t < t1).collect();
    for t in inside {
        s.tempo.remove_tempo(t);
        s.set_tempo_unit(t, BeatUnit::QUARTER);
    }
    if !had_end {
        s.tempo.set_tempo(t1, after).map_err(|err| bad(id, err.to_string()))?;
    }
    Ok(json!({"tick": t0, "end_tick": t1, "bpm": bpm}))
}

fn meter(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "event.meter";
    let num = i64_or(p, "numerator", 4).clamp(1, 64) as u32;
    let den = i64_or(p, "denominator", 4).clamp(1, 64) as u32;
    let unit = match p.get("click_unit").map(Value::as_str) {
        None => None,
        Some(Some("meter_beat")) => Some(None),
        Some(Some(unit)) => Some(Some(BeatUnit::by_id(unit).ok_or_else(|| bad(id, "invalid click note value"))?)),
        Some(None) => return Err(bad(id, "click_unit must be a note value or meter_beat")),
    };
    let at = position_param(e, id, p, "at")?.unwrap_or(0);
    let s = e.session();
    let map = &s.tempo;
    let raw_tick = map.samples_to_ticks(at, s.sample_rate).clamp(0, super::MAX_POSITION);
    let exact = super::bool_or(p, "exact", false);
    let tick = if exact { raw_tick } else { map.bar_start_tick(map.bar_beat_at_tick(raw_tick).bar) };
    let event = MeterEvent { tick, numerator: num, denominator: den };
    let mut new_map = None;
    let mut moves = Vec::new();
    if map.meter_at_tick(tick) != event {
        if exact {
            // An exact change keeps other events at their ticks and can shorten its preceding bar.
            TempoMap::new(120.0, num, den).map_err(|err| bad(id, err.to_string()))?;
            let mut meters = map.meters().to_vec();
            match meters.binary_search_by_key(&tick, |ev| ev.tick) {
                Ok(i) => meters[i] = event,
                Err(i) => meters.insert(i, event),
            }
            new_map = Some(conductor_map(id, map.tempos(), &meters)?);
        } else {
            // The regular operation may reflow later changes to new ticks at their original bars.
            let mut rebuilt = map.clone();
            rebuilt.set_meter(tick, num, den).map_err(|err| bad(id, err.to_string()))?;
            moves = map
                .meters()
                .iter()
                .filter(|meter| meter.tick > tick)
                .zip(rebuilt.meters().iter().filter(|meter| meter.tick > tick))
                .filter_map(|(before, after)| (before.tick != after.tick).then_some((before.tick, after.tick)))
                .collect();
            new_map = Some(rebuilt);
        }
    }
    if let Some(map) = new_map {
        let s = e.session_mut();
        s.tempo = map;
        if !moves.is_empty() {
            s.relocate_meter_click_units(&moves);
        }
    }
    if let Some(unit) = unit
        && unit != e.session().meter_click_unit(tick)
    {
        e.session_mut().set_meter_click_unit(tick, unit);
    }
    let click_unit = e.session().meter_click_unit(tick).map_or_else(|| "meter_beat".into(), BeatUnit::id);
    Ok(json!({"meter": format!("{num}/{den}"), "tick": tick, "click_unit": click_unit}))
}

fn renumber_bars(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "event.renumber_bars";
    let number = p
        .get("bar")
        .and_then(Value::as_i64)
        .filter(|n| (-super::MAX_POSITION..=super::MAX_POSITION).contains(n))
        .ok_or_else(|| bad(id, "give an integer bar number"))?;
    let s = e.session();
    let at = position_param(e, id, p, "at")?.unwrap_or(s.edit.selection.start).max(0);
    let bar = s.tempo.bar_beat_at(at, s.sample_rate).bar;
    let start = s.tempo.tick_to_samples(s.tempo.bar_start_tick(bar), s.sample_rate);
    let offset = number - bar;
    if offset != s.bar_number_offset() {
        e.session_mut().set_bar_number_offset(offset);
    }
    Ok(json!({"at": start, "bar": number}))
}

fn add_key_change(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "event.add_key_change";
    let key = str_param(p, "key").unwrap_or("C major");
    let at = position_param(e, id, p, "at")?.unwrap_or(0);
    let transpose = super::bool_or(p, "transpose", false);
    let constrain = super::bool_or(p, "constrain", false);
    if transpose && constrain {
        return Err(bad(id, "choose either diatonic transposition or constraining existing notes"));
    }
    let pitches: Option<[u8; 128]> = if transpose || constrain {
        let target = KeyScale::parse(key).ok_or_else(|| bad(id, "give a major or minor key such as D minor"))?;
        if transpose {
            let source = e
                .session()
                .key_signatures
                .iter()
                .filter(|(start, _)| *start <= at)
                .max_by_key(|(start, _)| *start)
                .map_or("C major", |(_, key)| key.as_str());
            let source = KeyScale::parse(source).ok_or_else(|| bad(id, "the current key must be major or minor to transpose notes"))?;
            Some(std::array::from_fn(|pitch| source.transpose(pitch as i16, target)))
        } else {
            Some(std::array::from_fn(|pitch| target.constrain(pitch as i16)))
        }
    } else {
        None
    };
    let requested_end = if pitches.is_some() { position_param(e, id, p, "end")? } else { None };
    if requested_end.is_some_and(|end| end <= at) {
        return Err(bad(id, "the end of the passage must follow the key change"));
    }
    let s = e.session_mut();
    let mut changed = 0;
    if let Some(pitches) = pitches {
        let map = &s.tempo;
        let sr = s.sample_rate;
        let next_key = s.key_signatures.iter().map(|(at, _)| *at).filter(|&marker| marker > at).min().unwrap_or(i64::MAX);
        let end = requested_end.map_or(next_key, |end| end.min(next_key));
        for track in s.tracks.iter_mut().filter(|track| track.kind.is_midi() && !s.edit.track_unpitched(track.id)) {
            let Some(playlist) = track.playlist_mut() else { continue };
            for clip in playlist.clips.iter_mut().filter(|clip| !clip.edit_locked && clip.start < end && clip.end() > at) {
                let begin_tick = map.samples_to_ticks(clip.start, sr);
                let clip_end = clip.end().min(end);
                let ClipContent::Midi { sequence } = &mut clip.content else { continue };
                let mut modified = false;
                for note in &mut sequence.notes {
                    let on = map.tick_to_samples(begin_tick.saturating_add(note.start), sr);
                    if (at..clip_end).contains(&on)
                        && let Some(&pitch) = pitches.get(usize::from(note.pitch))
                        && pitch != note.pitch
                    {
                        note.pitch = pitch;
                        modified = true;
                        changed += 1;
                    }
                }
                if modified {
                    sequence.sort();
                }
            }
        }
    }
    s.key_signatures.retain(|(t, _)| *t != at);
    s.key_signatures.push((at, key.to_string()));
    s.key_signatures.sort_by_key(|k| k.0);
    Ok(json!({"notes_changed": changed}))
}

#[derive(Clone, Copy)]
struct KeyScale {
    tonic: i16,
    degrees: [i16; 7],
}

impl KeyScale {
    fn parse(key: &str) -> Option<Self> {
        let (root, mode) = key.trim().split_once(char::is_whitespace)?;
        let mut letters = root.chars();
        let base = match letters.next()?.to_ascii_uppercase() {
            'C' => 0i16,
            'D' => 2,
            'E' => 4,
            'F' => 5,
            'G' => 7,
            'A' => 9,
            'B' => 11,
            _ => return None,
        };
        let accidental = match letters.as_str() {
            "" => 0,
            "#" | "♯" => 1,
            "b" | "♭" => -1,
            _ => return None,
        };
        let tonic = base + accidental;
        let degrees = match mode.trim().to_ascii_lowercase().as_str() {
            "major" | "maj" => [0, 2, 4, 5, 7, 9, 11],
            "minor" | "min" => [0, 2, 3, 5, 7, 8, 10],
            _ => return None,
        };
        Some(Self { tonic, degrees })
    }

    /// The nearest degree and its pitch, choosing the lower one for a tie. For transposition this
    /// also gives chromatic pitches a consistent degree when no spelling is available in MIDI.
    fn nearest(self, pitch: i16, midi_only: bool) -> (usize, i16) {
        [0, -1, 1, -2, 2]
            .into_iter()
            .map(|delta| pitch + delta)
            .filter(|candidate| !midi_only || (0..128).contains(candidate))
            .find_map(|candidate| {
                let relative = (candidate - self.tonic).rem_euclid(12);
                self.degrees.iter().position(|&degree| degree == relative).map(|degree| (degree, candidate))
            })
            .unwrap_or((0, pitch))
    }

    fn constrain(self, pitch: i16) -> u8 {
        self.nearest(pitch, true).1 as u8
    }

    fn transpose(self, pitch: i16, target: Self) -> u8 {
        let (degree, diatonic) = self.nearest(pitch, false);
        let alteration = pitch - diatonic;
        let octave = (diatonic - self.tonic).div_euclid(12);
        // Use the closest register of the target tonic, preferring up for a tritone.
        let tonic_shift = (target.tonic - self.tonic + 5).rem_euclid(12) - 5;
        let transposed = self.tonic + tonic_shift + octave * 12 + target.degrees[degree] + alteration;
        // Keep the intended pitch class if the closest register falls outside MIDI.
        match transposed {
            p if p < 0 => (p + 12) as u8,
            p if p > 127 => (p - 12) as u8,
            p => p as u8,
        }
    }
}

fn insert_time(e: &mut Engine, p: &Value) -> Result<Value> {
    let r = range_param(e, "event.insert_time", p)?;
    if r.is_empty() {
        return Err(bad("event.insert_time", "give `start` and `length` or `end`"));
    }
    let s = e.session_mut();
    let ids: Vec<_> = s.tracks.iter().map(|t| t.id).collect();
    for t in ids {
        crate::edit::separate_all_at(s, t, r.start);
        crate::edit::insert_silence(s, t, r);
        if let Some(tr) = s.track_mut(t) {
            for l in &mut tr.automation {
                l.shift_from(r.start, r.len());
            }
        }
    }
    let mut moved = Vec::new();
    for m in &mut s.markers {
        if m.start >= r.start {
            m.start += r.len();
            m.end += r.len();
            moved.push(m.id);
        } else if m.end > r.start {
            m.end += r.len();
            moved.push(m.id);
        }
    }
    for id in moved {
        if marker_is_musical(s, id) {
            set_marker_ticks(s, id);
        }
    }
    for (at, _) in &mut s.key_signatures {
        if *at >= r.start {
            *at = at.saturating_add(r.len());
        }
    }
    Ok(json!({"inserted": r.len()}))
}

fn cut_time(e: &mut Engine, p: &Value) -> Result<Value> {
    let r = range_param(e, "event.cut_time", p)?;
    if r.is_empty() {
        return Err(bad("event.cut_time", "selection is empty"));
    }
    let s = e.session_mut();
    let ids: Vec<_> = s.tracks.iter().map(|t| t.id).collect();
    for t in ids {
        crate::edit::clear_all_range(s, t, r, false);
        crate::edit::shift_from(s, t, r.end, -r.len());
        if let Some(tr) = s.track_mut(t) {
            for l in &mut tr.automation {
                l.clear_range(r.start, r.end);
                l.shift_from(r.end, -r.len());
            }
        }
    }
    let removed: Vec<_> = s.markers.iter().filter(|m| r.contains(m.start)).map(|m| m.id).collect();
    s.markers.retain(|m| !r.contains(m.start));
    for id in removed {
        clear_marker_ticks(s, id);
        clear_marker_track_recall(s, id);
    }
    let mut moved = Vec::new();
    for m in &mut s.markers {
        if m.start >= r.end {
            m.start -= r.len();
            m.end -= r.len();
            moved.push(m.id);
        } else if m.end >= r.end {
            m.end -= r.len();
            moved.push(m.id);
        } else if m.end > r.start {
            m.end = r.start;
            moved.push(m.id);
        }
    }
    for id in moved {
        if marker_is_musical(s, id) {
            set_marker_ticks(s, id);
        }
    }
    s.key_signatures.retain(|(at, _)| !r.contains(*at));
    for (at, _) in &mut s.key_signatures {
        if *at >= r.end {
            *at -= r.len();
        }
    }
    Ok(json!({"removed": r.len()}))
}

fn midi_op(e: &mut Engine, p: &Value, f: impl Fn(&mut [soundcraft_midi::Note])) -> Result<Value> {
    let ids = clip_ids_param(e, p);
    let s = e.session_mut();
    let mut n = 0;
    for id in ids {
        if let Some(c) = s.find_clip_mut(id)
            && let ClipContent::Midi { sequence } = &mut c.content
        {
            f(&mut sequence.notes);
            sequence.sort();
            n += sequence.notes.len();
        }
    }
    Ok(json!({"notes": n}))
}

pub(super) fn grid_ticks(p: &Value) -> i64 {
    match p.get("grid") {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(240).clamp(1, TICKS_PER_QUARTER * 16),
        Some(Value::String(s)) => match s.trim() {
            "1/1" | "1" | "bar" => TICKS_PER_QUARTER * 4,
            "1/2" => TICKS_PER_QUARTER * 2,
            "1/4" => TICKS_PER_QUARTER,
            "1/4t" => TICKS_PER_QUARTER * 2 / 3,
            "1/8" => TICKS_PER_QUARTER / 2,
            "1/8t" => TICKS_PER_QUARTER / 3,
            "1/16t" => TICKS_PER_QUARTER / 6,
            "1/32" => TICKS_PER_QUARTER / 8,
            "1/64" => TICKS_PER_QUARTER / 16,
            _ => TICKS_PER_QUARTER / 4,
        },
        _ => TICKS_PER_QUARTER / 4,
    }
}

fn quantize(e: &mut Engine, p: &Value) -> Result<Value> {
    let releases = match p.get("target") {
        None => false,
        Some(value) if value.as_str() == Some("starts") => false,
        Some(value) if value.as_str() == Some("releases") => true,
        Some(_) => return Err(bad("event.quantize", "`target` must be starts or releases")),
    };
    let opts = QuantizeOptions {
        grid_ticks: grid_ticks(p),
        origin_ticks: i64_or(p, "origin_ticks", 0),
        quantize_starts: !releases,
        quantize_ends: releases,
        strength: (f32_or(p, "strength", 100.0) / 100.0).clamp(0.0, 1.0),
        swing: (f32_or(p, "swing", 0.0) / 100.0).clamp(0.0, 1.0),
        include_within: (f32_or(p, "include_within", 100.0) / 100.0).clamp(0.0, 1.0),
        exclude_within: (f32_or(p, "exclude_within", 0.0) / 100.0).clamp(0.0, 1.0),
        random: (f32_or(p, "random", 0.0) / 100.0).clamp(0.0, 1.0),
        ..QuantizeOptions::default()
    };
    let seed = match p.get("seed") {
        None => DEFAULT_SEED,
        Some(value) => value.as_u64().ok_or_else(|| bad("event.quantize", "`seed` must be an unsigned integer"))?,
    };
    if bool_or(p, "include_audio", false) {
        if releases {
            return Err(bad("event.quantize", "mixed quantization moves note attacks and audio clip starts"));
        }
        return quantize_mixed(e, p, opts, seed);
    }
    midi_op(e, p, move |n| soundcraft_midi::ops::quantize_with_seed(n, &opts, seed))
}

fn audio_grid_position(session: &Session, start: Samples, options: &QuantizeOptions) -> Option<Samples> {
    let tempo = &session.tempo;
    let rate = session.sample_rate;
    let at_tick = tempo.samples_to_ticks_f(start, rate);
    let rounded = at_tick.round() as i64;
    let grid = options.grid_ticks;
    // Recheck the neighboring lines with the fractional audio position. Rounding to a
    // MIDI tick first can switch the nearer line or move a clip across a timing threshold.
    let line = [-grid, 0, grid]
        .into_iter()
        .filter_map(|offset| options.nearest_grid_line(rounded.saturating_add(offset)))
        .min_by(|&a, &b| (a as f64 - at_tick).abs().total_cmp(&(b as f64 - at_tick).abs()))?;
    let distance = (line as f64 - at_tick).abs();
    let half = grid as f64 / 2.0;
    if options.include_within < 1.0 && distance > f64::from(options.include_within) * half || distance < f64::from(options.exclude_within) * half {
        return None;
    }
    let target = tempo.tick_to_samples(line, rate);
    let delta = target.saturating_sub(start);
    Some(start.saturating_add((delta as f64 * f64::from(options.strength)).round() as i64))
}

fn mixed_audio_starts(session: &Session, ids: &[ClipId], options: &QuantizeOptions, seed: u64) -> Vec<(TrackId, ClipId, i64)> {
    let tempo = &session.tempo;
    let rate = session.sample_rate;
    let mut placements: Vec<_> = ids
        .iter()
        .filter_map(|id| {
            let (track, clip) = session.find_clip(*id)?;
            if !clip.is_audio() || crate::edit::locked(clip) {
                return None;
            }
            Some((track, clip, audio_grid_position(session, clip.start, options)?))
        })
        .collect();
    if options.random > 0.0 {
        // Reuse the deterministic MIDI jitter, then add only its displacement in samples.
        let mut jitter: Vec<_> = placements
            .iter()
            .map(|(_, _, at)| soundcraft_midi::Note {
                start: tempo.samples_to_ticks(*at, rate),
                length: 1,
                pitch: 0,
                velocity: 1,
                release_velocity: 0,
                muted: false,
                channel: 0,
            })
            .collect();
        let random_only = QuantizeOptions { strength: 0.0, include_within: 1.0, exclude_within: 0.0, ..*options };
        soundcraft_midi::ops::quantize_with_seed(&mut jitter, &random_only, seed);
        for ((_, _, at), note) in placements.iter_mut().zip(jitter) {
            let base = tempo.samples_to_ticks(*at, rate);
            let shift = tempo.tick_to_samples(note.start, rate).saturating_sub(tempo.tick_to_samples(base, rate));
            *at = at.saturating_add(shift);
        }
    }
    placements
        .into_iter()
        .filter_map(|(track, clip, at)| {
            (at != clip.start && (0..=soundcraft_time::MAX_POSITION.saturating_sub(clip.length)).contains(&at)).then_some((track, clip.id, at))
        })
        .collect()
}

fn quantize_mixed(e: &mut Engine, p: &Value, options: QuantizeOptions, seed: u64) -> Result<Value> {
    use super::midi::{NotePart, note_parts, sort_and_follow_notes};
    use std::collections::HashSet;

    let command = "event.quantize";
    let ids = clip_ids_param(e, p);
    let audio = mixed_audio_starts(e.session(), &ids, &options, seed);
    let mut parts = note_parts(p, command)?.unwrap_or_else(|| {
        ids.iter()
            .filter_map(|id| {
                let (_, clip) = e.session().find_clip(*id)?;
                let ClipContent::Midi { sequence } = &clip.content else { return None };
                Some(NotePart { clip: *id, indices: (0..sequence.notes.len()).collect() })
            })
            .collect()
    });
    let mut changed = 0;
    let mut outside = 0;
    let mut followed = Vec::with_capacity(parts.len());
    for part in &mut parts {
        part.indices.sort_unstable();
        part.indices.dedup();
        let session = e.session();
        let (_, clip) = session.find_clip(part.clip).ok_or_else(|| bad(command, "no such MIDI clip"))?;
        let ClipContent::Midi { sequence } = &clip.content else { return Err(bad(command, "not a MIDI clip")) };
        let mut notes = part
            .indices
            .iter()
            .map(|&index| sequence.notes.get(index).copied().ok_or_else(|| bad(command, "note index out of range")))
            .collect::<Result<Vec<_>>>()?;
        let mut indices = part.indices.clone();
        if !crate::edit::locked(clip) && !notes.is_empty() {
            let base = session.tempo.samples_to_ticks(clip.start, session.sample_rate);
            let end = session.tempo.samples_to_ticks(clip.end(), session.sample_rate).saturating_sub(base);
            let local_grid = QuantizeOptions { origin_ticks: options.origin_ticks.saturating_sub(base), ..options };
            soundcraft_midi::ops::quantize_with_seed(&mut notes, &local_grid, seed);
            let mut moves = Vec::new();
            for (&index, target) in part.indices.iter().zip(notes) {
                let original = sequence.notes[index].start;
                if original != target.start && (0..end).contains(&original) {
                    if (0..end).contains(&target.start) {
                        moves.push((index, target.start));
                    } else {
                        outside += 1;
                    }
                }
            }
            if !moves.is_empty()
                && let Some(clip) = e.session_mut().find_clip_mut(part.clip)
                && let ClipContent::Midi { sequence } = &mut clip.content
            {
                changed += moves.len();
                for (index, start) in moves {
                    sequence.notes[index].start = start;
                }
                indices = sort_and_follow_notes(sequence, &indices.into_iter().collect());
            }
        }
        followed.push(json!({"clip": part.clip.0, "indices": indices}));
    }

    let audio_count = audio.len();
    if !audio.is_empty() {
        let session = e.session_mut();
        let mut tracks = HashSet::new();
        for (track, id, at) in audio {
            if let Some(clip) = session.find_clip_mut(id) {
                clip.start = at;
                tracks.insert(track);
            }
        }
        for track in tracks {
            if let Some(playlist) = session.track_mut(track).and_then(|track| track.playlist_mut()) {
                playlist.sort();
            }
        }
    }
    Ok(json!({"notes": changed, "audio_clips": audio_count, "notes_outside_clip": outside, "parts": followed}))
}

fn transpose(e: &mut Engine, p: &Value) -> Result<Value> {
    let command = "event.transpose";
    let Some(value) = p.get("degrees") else {
        let semitones = i64_or(p, "semitones", 0).clamp(-127, 127) as i32;
        return midi_op(e, p, move |notes| soundcraft_midi::ops::transpose(notes, semitones));
    };
    let degrees = value.as_i64().ok_or_else(|| bad(command, "`degrees` must be a signed integer"))?.clamp(-127, 127) as i32;
    let s = e.session();
    let mut keys: Vec<_> = s
        .key_signatures
        .iter()
        .filter_map(|(at, name)| {
            let key = DiatonicKey::parse(name)?;
            Some((s.tempo.samples_to_ticks(*at, s.sample_rate), key))
        })
        .collect();
    keys.sort_by_key(|&(tick, _)| tick);
    super::midi::apply_to_selected_notes(e, p, command, true, |notes| {
        for note in notes {
            let key_at_attack = keys.partition_point(|(tick, _)| *tick <= note.start);
            let key = key_at_attack.checked_sub(1).and_then(|index| keys.get(index)).map_or(DiatonicKey::default(), |(_, key)| *key);
            note.pitch = key.transpose(note.pitch, degrees);
        }
    })
}

fn velocity(e: &mut Engine, p: &Value) -> Result<Value> {
    if let Some(ramp) = p.get("ramp") {
        let command = "event.change_velocity";
        let endpoint = |key| {
            ramp.get(key)
                .and_then(Value::as_u64)
                .filter(|v| (1..=127).contains(v))
                .map(|v| v as u8)
                .ok_or_else(|| bad(command, format!("`ramp.{key}` must be an integer from 1 to 127")))
        };
        let op = VelocityOp::Ramp { from: endpoint("from")?, to: endpoint("to")? };
        return super::midi::apply_to_selected_notes(e, p, command, true, |notes| soundcraft_midi::ops::change_velocity(notes, op));
    }
    if let Some(value) = p.get("release_add") {
        let offset = value.as_i64().ok_or_else(|| bad("event.change_velocity", "`release_add` must be an integer"))?;
        let offset = offset.clamp(-127, 127) as i32;
        return midi_op(e, p, move |notes| soundcraft_midi::ops::offset_release_velocity(notes, offset));
    }
    if let Some(value) = p.get("humanize") {
        let amount =
            value.as_u64().filter(|amount| *amount <= 127).ok_or_else(|| bad("event.change_velocity", "`humanize` must be between 0 and 127"))?;
        let settings = VelocityTransform {
            scale: f32_or(p, "scale", 1.0).clamp(0.0, 10.0),
            offset: i64_or(p, "add", 0).clamp(-127, 127) as i32,
            random: amount as u8,
            min: i64_or(p, "min", 1).clamp(1, 127) as u8,
            max: i64_or(p, "max", 127).clamp(1, 127) as u8,
        };
        let seed = p.get("seed").and_then(Value::as_u64).unwrap_or(DEFAULT_SEED);
        let apply = |notes: &mut [soundcraft_midi::Note]| soundcraft_midi::ops::transform_velocity(notes, settings, seed);
        if p.get("parts").is_some() {
            return super::midi::apply_to_selected_notes(e, p, "event.change_velocity", false, apply);
        }
        return midi_op(e, p, apply);
    }
    let op = if let Some(v) = p.get("set").and_then(Value::as_u64) {
        VelocityOp::Set(v.min(127) as u8)
    } else if let Some(v) = p.get("add").and_then(Value::as_i64) {
        VelocityOp::Add(v.clamp(-127, 127) as i32)
    } else if let Some(v) = p.get("scale").and_then(Value::as_f64) {
        VelocityOp::Scale((v as f32).clamp(0.0, 10.0))
    } else {
        VelocityOp::Limit { min: i64_or(p, "min", 1).clamp(1, 127) as u8, max: i64_or(p, "max", 127).clamp(1, 127) as u8 }
    };
    midi_op(e, p, move |n| soundcraft_midi::ops::change_velocity(n, op))
}

fn duration(e: &mut Engine, p: &Value) -> Result<Value> {
    if let Some(options) = p.get("sustain") {
        let options = options.as_object().ok_or_else(|| bad("event.change_duration", "`sustain` must be an object"))?;
        let remove_processed = match options.get("remove_processed") {
            None => false,
            Some(value) => value.as_bool().ok_or_else(|| bad("event.change_duration", "`sustain.remove_processed` must be true or false"))?,
        };
        let ids = clip_ids_param(e, p);
        let session = e.session_mut();
        let mut notes = 0;
        let mut controllers = 0;
        for id in ids {
            let Some((_, clip)) = session.find_clip(id) else { continue };
            let start = session.tempo.samples_to_ticks(clip.start, session.sample_rate);
            let end = session.tempo.samples_to_ticks(clip.end(), session.sample_rate);
            if let Some(clip) = session.find_clip_mut(id)
                && let ClipContent::Midi { sequence } = &mut clip.content
            {
                let (extended, removed) = soundcraft_midi::ops::bake_sustain(sequence, end.saturating_sub(start), remove_processed);
                if extended > 0 {
                    sequence.sort();
                }
                notes += extended;
                controllers += removed;
            }
        }
        return Ok(json!({"notes": notes, "controllers_removed": controllers}));
    }
    let op = if let Some(v) = p.get("set").and_then(Value::as_i64) {
        DurationOp::Set(v.max(1))
    } else if let Some(v) = p.get("add").and_then(Value::as_i64) {
        DurationOp::Add(v)
    } else if let Some(v) = p.get("scale").and_then(Value::as_f64) {
        DurationOp::Scale((v as f32).clamp(0.01, 100.0))
    } else if let Some(ramp) = p.get("ramp") {
        let length = |key: &str| {
            ramp.get(key)
                .and_then(Value::as_i64)
                .filter(|v| *v > 0)
                .ok_or_else(|| bad("event.change_duration", format!("`ramp.{key}` must be a positive duration in ticks")))
        };
        let curve = match ramp.get("curve") {
            None => DurationCurve::Linear,
            Some(value) => DurationCurve::ALL
                .into_iter()
                .find(|curve| value.as_str() == Some(curve.id()))
                .ok_or_else(|| bad("event.change_duration", "`ramp.curve` must be linear, ease_in, or ease_out"))?,
        };
        DurationOp::Ramp { from: length("from")?, to: length("to")?, curve }
    } else if let Some(value) = p.get("remove_overlap") {
        let gap = value
            .as_i64()
            .filter(|gap| *gap >= 0)
            .ok_or_else(|| bad("event.change_duration", "`remove_overlap` must be a nonnegative gap in ticks"))?;
        DurationOp::RemoveOverlapWithGap { gap }
    } else {
        DurationOp::Legato { gap: i64_or(p, "legato", 0) }
    };
    midi_op(e, p, move |n| soundcraft_midi::ops::change_duration(n, op))
}

fn add_note(e: &mut Engine, p: &Value) -> Result<Value> {
    let ids = clip_ids_param(e, p);
    let id = *ids.first().ok_or_else(|| bad("event.midi_note", "`clip` required"))?;
    let note = soundcraft_midi::Note {
        pitch: i64_or(p, "pitch", 60).clamp(0, 127) as u8,
        velocity: i64_or(p, "velocity", 100).clamp(1, 127) as u8,
        release_velocity: 64,
        muted: false,
        channel: i64_or(p, "channel", 0).clamp(0, 15) as u8,
        start: i64_or(p, "start_ticks", 0).max(0),
        length: i64_or(p, "length_ticks", TICKS_PER_QUARTER).max(1),
    };
    let s = e.session_mut();
    match s.find_clip_mut(id).map(|c| &mut c.content) {
        Some(ClipContent::Midi { sequence }) => {
            sequence.notes.push(note);
            sequence.sort();
            Ok(json!({"notes": sequence.notes.len()}))
        }
        _ => Err(bad("event.midi_note", "not a MIDI clip")),
    }
}

fn add_marker(e: &mut Engine, p: &Value) -> Result<Value> {
    let sel = e.session().edit.selection;
    let at = position_param(e, "markers.add", p, "at")?;
    let st = position_param(e, "markers.add", p, "start")?;
    let en = position_param(e, "markers.add", p, "end")?;
    let kind = match p.get("kind") {
        None | Some(Value::Null) => MarkerKind::Marker,
        Some(v) => match v.as_str() {
            Some("marker") => MarkerKind::Marker,
            Some("selection") => MarkerKind::Selection,
            Some("none") => MarkerKind::None,
            Some(other) => return Err(bad("markers.add", format!("unknown kind `{other}`"))),
            // A present non-string is neither a documented kind nor an omitted one.
            None => return Err(bad("markers.add", "kind must be a string")),
        },
    };
    let musical = marker_reference(p, "markers.add")?.unwrap_or(false);
    let track = track_param(e, "markers.add", p, "track")?;
    let recall_tracks = requested_track_recall(p, "markers.add")?.unwrap_or(false);
    let saved_tracks =
        if kind == MarkerKind::Selection { track.map_or_else(|| e.session().edit.selected_tracks.clone(), |id| vec![id]) } else { Vec::new() };
    if recall_tracks && saved_tracks.is_empty() {
        return Err(bad("markers.add", "track recall requires a selection with at least one track"));
    }
    if kind == MarkerKind::None && (musical || track.is_some()) {
        return Err(bad("markers.add", "a view-only location has no time reference or track"));
    }
    let (a, b) = match (at, st, en) {
        (Some(a), _, _) => (a, a),
        (None, Some(a), Some(b)) => (a, b),
        (None, Some(p), None) | (None, None, Some(p)) => (p, p),
        _ if kind == MarkerKind::Selection => (sel.start, sel.end),
        _ => {
            let point = if e.transport.playing { e.transport.position } else { sel.start };
            (point, point)
        }
    };
    let color = new_marker_color(p, e.session().next_id.max(1), kind)?;
    let s = e.session_mut();
    if track.is_some() && s.markers.iter().all(|marker| marker.track.is_none()) {
        s.edit.set_flag(super::view_more::TRACK_MARKER_LANE_FLAG, true);
    }
    let n = s.markers.len() + 1;
    let name = match str_param(p, "name") {
        Some(name) => name.to_string(),
        None if kind != MarkerKind::None && bool_or(p, "name_from_position", false) => s.format_timeline_position(a.max(0), s.edit.main_counter),
        None => format!("Marker {n}"),
    };
    let id = s.add_marker(&name, kind, a.max(0), b.max(a).max(0));
    if let Some(m) = s.markers.iter_mut().find(|m| m.id == id) {
        m.ruler = i64_or(p, "ruler", 1).clamp(1, 5) as u8;
        m.track = track;
        m.color = color;
    }
    if kind == MarkerKind::None {
        let layout = ZoomToggle {
            samples_per_px: s.edit.zoom.samples_per_px,
            scroll: s.edit.zoom.scroll,
            heights: s.tracks.iter().map(|t| (t.id, t.height)).collect(),
        };
        let encoded = serde_json::to_string(&layout).map_err(|err| bad("markers.add", format!("could not store zoom layout: {err}")))?;
        s.edit.flags.insert(format!("{}{encoded}", marker_zoom_key(id)));
    } else if musical {
        set_marker_ticks(s, id);
    }
    if !saved_tracks.is_empty() {
        store_marker_track_recall(s, id, MarkerTrackRecall { tracks: saved_tracks, enabled: recall_tracks }, "markers.add")?;
    }
    let number = s.marker(id).map_or(0, |m| m.number);
    Ok(json!({"id": id, "number": number}))
}

fn marker_index(e: &Engine, p: &Value, cmd: &str) -> Result<usize> {
    let s = e.session();
    let idx = if let Some(n) = p.get("number").and_then(Value::as_u64) {
        s.markers.iter().position(|m| u64::from(m.number) == n)
    } else if let Some(n) = p.get("id").and_then(Value::as_u64) {
        s.markers.iter().position(|m| m.id.0 == n)
    } else if let Some(name) = str_param(p, "name") {
        s.markers.iter().position(|m| m.name == name)
    } else {
        None
    };
    idx.ok_or_else(|| bad(cmd, "unknown memory location (give `number`, `id` or `name`)"))
}

fn delete_marker(e: &mut Engine, p: &Value) -> Result<Value> {
    let i = marker_index(e, p, "markers.delete")?;
    let s = e.session_mut();
    let marker = s.markers.remove(i);
    clear_marker_ticks(s, marker.id);
    clear_marker_track_recall(s, marker.id);
    if marker.kind == MarkerKind::None {
        let key = marker_zoom_key(marker.id);
        s.edit.flags.retain(|f| !f.starts_with(&key));
    }
    Ok(json!({}))
}

fn edit_marker(e: &mut Engine, p: &Value) -> Result<Value> {
    let i = marker_index(e, p, "markers.edit")?;
    let at = position_param(e, "markers.edit", p, "at")?;
    let reference = marker_reference(p, "markers.edit")?;
    let recall_tracks = requested_track_recall(p, "markers.edit")?;
    let marker = &e.session().markers[i];
    if reference == Some(true) && marker.kind == MarkerKind::None {
        return Err(bad("markers.edit", "a view-only location has no time reference"));
    }
    let marker_id = marker.id;
    let was_musical = marker_is_musical(e.session(), marker_id);
    let saved = recall_tracks.and_then(|_| marker_track_recall(e.session(), marker_id));
    if recall_tracks == Some(true) && saved.is_none() {
        return Err(bad("markers.edit", "this location has no saved tracks"));
    }
    let color = marker_color(p, "markers.edit")?;
    let s = e.session_mut();
    let Some(m) = s.markers.get_mut(i) else { return Err(bad("markers.edit", "gone")) };
    if let Some(c) = color {
        m.color = c;
    }
    // `name` is the documented new name; when it was the selector it already matches, so this is a no-op.
    if let Some(n) = str_param(p, "rename").or_else(|| str_param(p, "name")) {
        m.name = n.to_string();
    }
    if let Some(c) = str_param(p, "comments") {
        m.comments = c.to_string();
    }
    if let Some(a) = at {
        let len = m.end - m.start;
        m.start = a.max(0);
        m.end = m.start + len;
    }
    s.markers.sort_by_key(|m| m.start);
    match reference {
        Some(false) if was_musical => clear_marker_ticks(s, marker_id),
        Some(true) if !was_musical => set_marker_ticks(s, marker_id),
        _ if at.is_some() && was_musical && reference != Some(false) => set_marker_ticks(s, marker_id),
        _ => {}
    }
    if let (Some(enabled), Some(mut saved)) = (recall_tracks, saved)
        && saved.enabled != enabled
    {
        saved.enabled = enabled;
        store_marker_track_recall(s, marker_id, saved, "markers.edit")?;
    }
    Ok(json!({}))
}

fn recall_marker(e: &mut Engine, p: &Value) -> Result<Value> {
    let i = marker_index(e, p, "markers.recall")?;
    let s = e.session();
    let Some(m) = s.markers.get(i).cloned() else { return Err(bad("markers.recall", "gone")) };
    if m.kind == MarkerKind::None
        && let Some(encoded) = marker_zoom_layout(s, m.id)
    {
        let layout: ZoomToggle = serde_json::from_str(encoded).map_err(|err| bad("markers.recall", format!("could not read zoom layout: {err}")))?;
        return recall_zoom_layout(e, layout);
    }
    if bool_or(p, "extend", false) {
        let end = match m.kind {
            MarkerKind::Marker => m.start,
            MarkerKind::Selection => m.end,
            MarkerKind::None => return Err(bad("markers.recall", "this memory location has no time range")),
        };
        let current = s.edit.selection;
        let result = super::edit::select(e, &json!({"start": current.start.min(m.start), "end": current.end.max(end)}))?;
        return Ok(json!({"at": m.start, "selection": result["selection"]}));
    }
    let tracks: Vec<_> = marker_track_recall(s, m.id)
        .filter(|saved| saved.enabled)
        .into_iter()
        .flat_map(|saved| saved.tracks)
        .filter(|id| s.track(*id).is_some())
        .collect();
    let s = e.session_mut();
    match m.kind {
        MarkerKind::Marker => s.edit.selection = soundcraft_time::Range::point(m.start),
        MarkerKind::Selection => s.edit.selection = soundcraft_time::Range::new(m.start, m.end),
        MarkerKind::None => {}
    }
    if !tracks.is_empty() {
        s.edit.selected_tracks = tracks;
        s.edit.selected_clips.clear();
        if s.edit.link_timeline_edit {
            s.edit.timeline_selection = s.edit.selection;
        }
    }
    s.edit.playhead = m.start;
    e.transport_requests.push(crate::TransportRequest::Locate(m.start));
    Ok(json!({"at": m.start}))
}

fn recall_zoom_layout(e: &mut Engine, layout: ZoomToggle) -> Result<Value> {
    let s = e.session();
    let heights: BTreeMap<_, _> = layout.heights.into_iter().collect();
    let changed = s.edit.zoom.samples_per_px != layout.samples_per_px
        || s.edit.zoom.scroll != layout.scroll
        || s.tracks.iter().any(|t| heights.get(&t.id).is_some_and(|height| *height != t.height));
    if changed {
        let s = e.session_mut();
        s.edit.zoom.samples_per_px = layout.samples_per_px;
        s.edit.zoom.scroll = layout.scroll;
        for track in &mut s.tracks {
            if let Some(height) = heights.get(&track.id) {
                track.height = *height;
            }
        }
    }
    Ok(json!({"view_only": true}))
}

fn step_marker(e: &mut Engine, dir: i64) -> Result<Value> {
    let cur = e.session().edit.selection.start;
    let s = e.session();
    let markers = s.markers.iter().filter(|m| m.kind != MarkerKind::None || !marker_has_zoom_layout(s, m.id)).map(|m| m.start);
    let target = if dir > 0 { markers.filter(|t| *t > cur).min() } else { markers.filter(|t| *t < cur).max() };
    let Some(t) = target else { return Ok(json!({"moved": false})) };
    let s = e.session_mut();
    s.edit.selection = soundcraft_time::Range::point(t);
    s.edit.playhead = t;
    e.transport_requests.push(crate::TransportRequest::Locate(t));
    Ok(json!({"at": t}))
}

#[cfg(test)]
mod tests {
    use crate::demo::demo_engine;
    use serde_json::json;
    use soundcraft_model::{BeatUnit, MeterClick, SessionPosition, TempoNotation};
    use soundcraft_time::TICKS_PER_QUARTER;

    #[test]
    fn recalling_with_extend_keeps_tracks_and_obeys_timeline_link() {
        use soundcraft_time::Range;

        let mut e = demo_engine();
        let tracks = e.session().tracks.iter().take(2).map(|t| t.id).collect::<Vec<_>>();
        let early = e.execute("markers.add", &json!({"at": 24_000})).unwrap()["number"].clone();
        let late = e.execute("markers.add", &json!({"kind": "selection", "start": 72_000, "end": 96_000})).unwrap()["number"].clone();
        let insertion = 48_000;
        for link in [false, true] {
            e.execute("options.link_timeline_edit", &json!({"value": link})).unwrap();
            for (number, expected) in [(&early, Range::new(24_000, insertion)), (&late, Range::new(insertion, 96_000))] {
                e.execute("edit.select", &json!({"tracks": tracks, "start": insertion, "exact": true})).unwrap();
                let before = e.session().edit.clone();
                let pending = e.transport_requests.len();
                e.execute("markers.recall", &json!({"number": number, "extend": true})).unwrap();
                let edit = &e.session().edit;
                assert_eq!(edit.selection, expected);
                assert_eq!(edit.selected_tracks, before.selected_tracks);
                assert_eq!(edit.timeline_selection, if link { expected } else { before.timeline_selection });
                assert_eq!(edit.playhead, before.playhead);
                assert_eq!(e.transport_requests.len(), pending);
            }
        }
    }

    #[test]
    fn grid_ticks_accepts_the_quarter_triplet() {
        use super::grid_ticks;
        assert_eq!(grid_ticks(&json!({"grid": "1/4t"})), TICKS_PER_QUARTER * 2 / 3);
    }

    #[test]
    fn tempo_constant_with_an_empty_range_sets_the_tempo_at_its_start() {
        use soundcraft_time::Range;
        let mut e = demo_engine();
        e.session_mut().edit.selection = Range::point(96_000);
        let r = e.execute("event.tempo_constant", &json!({"bpm": 90.0, "end": 96_000})).unwrap();
        let s = e.session();
        let tick = s.tempo.samples_to_ticks(96_000, s.sample_rate);
        assert_eq!(r["tick"], tick);
        assert_eq!(s.tempo.tempo_at_tick(tick), 90.0);
    }

    /// `start` is optional for insert/cut time: it defaults to the selection start, then `end`/`length` apply.
    #[test]
    fn insert_and_cut_time_without_start_use_selection_start() {
        use soundcraft_time::Range;
        let mut e = demo_engine();
        let a = e.session().edit.selection.start;
        let run = |e: &mut crate::Engine, sel: Range, id: &str, params: serde_json::Value| {
            e.session_mut().edit.selection = sel;
            e.execute(id, &params).unwrap()
        };
        // Point selection.
        assert_eq!(run(&mut e, Range::point(a), "event.insert_time", json!({"length": 48000}))["inserted"], 48000);
        assert_eq!(run(&mut e, Range::point(a), "event.cut_time", json!({"end": a + 5000}))["removed"], 5000);
        assert_eq!(run(&mut e, Range::point(a), "event.cut_time", json!({"length": 700}))["removed"], 700);
        // A non-empty selection must not override the given `end`/`length`.
        let sel = Range::new(a, a + 100);
        assert_eq!(run(&mut e, sel, "event.insert_time", json!({"length": 48000}))["inserted"], 48000);
        assert_eq!(run(&mut e, sel, "event.insert_time", json!({"end": a + 2000}))["inserted"], 2000);
        assert_eq!(run(&mut e, sel, "event.cut_time", json!({"end": a + 5000}))["removed"], 5000);
        // A null `start` takes the same path.
        assert_eq!(run(&mut e, sel, "event.cut_time", json!({"start": null, "end": a + 3000}))["removed"], 3000);
        assert_eq!(run(&mut e, sel, "event.insert_time", json!({"start": null, "length": 900}))["inserted"], 900);
        // An explicit `start` still wins over the selection.
        let r = run(&mut e, sel, "event.cut_time", json!({"start": a + 1000, "end": a + 3000}));
        assert_eq!(r["removed"], 2000);
        assert_eq!(run(&mut e, sel, "event.insert_time", json!({"start": a + 1000, "length": 500}))["inserted"], 500);
    }

    /// The tempo-ruler dialog runs `event.tempo` with `bpm` and `at`; the change must land at that position.
    #[test]
    fn tempo_change_at_position_is_applied() {
        let mut e = demo_engine();
        let sr = e.session().sample_rate;
        let at = sr.samples(4.0);
        e.execute("event.tempo", &json!({"bpm": 133.5, "at": at})).unwrap();
        let s = e.session();
        let tick = s.tempo.samples_to_ticks(at, s.sample_rate);
        assert!((s.tempo.tempo_at_tick(tick) - 133.5).abs() < 1e-9);
    }

    /// Changing the initial meter keeps a later meter change at its bar (issue #250).
    #[test]
    fn earlier_meter_change_keeps_later_meter_on_its_bar() {
        use soundcraft_time::BarBeat;
        let mut e = crate::Engine::default();
        assert_eq!(e.session().sample_rate.hz(), 48_000);
        e.execute("event.meter", &json!({"numerator": 3, "denominator": 4, "at": 192_000})).unwrap();
        e.execute("event.meter", &json!({"numerator": 6, "denominator": 4, "at": 0})).unwrap();
        let map = &e.session().tempo;
        let later = map.meters().get(1).copied().unwrap();
        assert_eq!((later.numerator, later.denominator), (3, 4));
        assert_eq!(map.bar_beat_at_tick(later.tick), BarBeat { bar: 3, beat: 1, tick: 0 });
        let bar2_beat3 = BarBeat { bar: 2, beat: 3, tick: 0 };
        assert_eq!(map.bar_beat_at_tick(map.tick_at_bar_beat(bar2_beat3)), bar2_beat3);
    }

    #[test]
    fn dotted_tempo_round_trips_its_authored_unit_and_uses_quarter_timing() {
        let mut e = crate::Engine::default();
        e.execute("event.meter", &json!({"numerator": 6, "denominator": 8})).unwrap();
        e.execute("event.tempo", &json!({"at": "bars_beats:2|1|0", "bpm": 80, "beat_unit": "1/4."})).unwrap();
        let session = e.session();
        let tick = session.tempo.bar_start_tick(2);
        let samples = |t| session.tempo.tick_to_samples(t, session.sample_rate);
        assert_eq!(samples(tick + TICKS_PER_QUARTER) - samples(tick), session.sample_rate.samples(0.5));
        assert_eq!(session.tempo.tempo_at_tick(tick), 120.0);
        let json = session.to_json().unwrap();
        let reopened = soundcraft_model::Session::from_json(&json).unwrap();
        let dotted = BeatUnit::by_id("1/4.").unwrap();
        assert_eq!(reopened.tempo_unit(tick), dotted);
        assert_eq!(reopened.tempo.tempo_at_tick(tick) / dotted.quarter_ratio(), 80.0);
        assert_eq!(reopened.tempo_unit(0), BeatUnit::QUARTER);
        let moved = e.execute("event.tempo_nudge", &json!({"ticks": [tick], "step_ticks": 240})).unwrap();
        assert_eq!(e.session().tempo_unit(moved["ticks"][0].as_i64().unwrap()), dotted);
        assert_eq!(e.session().tempo_unit(tick), BeatUnit::QUARTER);
    }

    #[test]
    fn meter_click_unit_changes_independently_and_follows_the_event_when_an_earlier_meter_reflows() {
        let mut e = crate::Engine::default();
        let at = "bars_beats:3|1|0";
        e.execute("event.meter", &json!({"at": at, "numerator": 6, "denominator": 8, "click_unit": "1/4."})).unwrap();
        let before = e.session().tempo.clone();
        let tick = before.bar_start_tick(3);
        e.execute("event.meter", &json!({"at": at, "numerator": 6, "denominator": 8, "click_unit": "1/8"})).unwrap();
        assert_eq!(e.session().tempo, before);
        assert_eq!(e.session().meter_click_unit(tick), BeatUnit::by_id("1/8"));
        e.execute("event.meter", &json!({"numerator": 5, "denominator": 4})).unwrap();
        let new_tick = e.session().tempo.bar_start_tick(3);
        assert_ne!(new_tick, tick);
        assert_eq!(e.session().meter_click_unit(tick), None);
        let saved = e.session().to_json().unwrap();
        let reopened = soundcraft_model::Session::from_json(&saved).unwrap();
        assert_eq!(reopened.meter_click_unit(new_tick), BeatUnit::by_id("1/8"));
        assert_eq!(reopened.meter_click_unit(0), None);
    }

    fn tempo_fixture() -> (crate::Engine, Vec<soundcraft_time::TempoEvent>) {
        let mut e = crate::Engine::default();
        for (tick, bpm) in [(960, 80.0), (1920, 90.0), (2880, 100.0), (3840, 140.0)] {
            let s = e.session();
            let at = s.tempo.tick_to_samples(tick, s.sample_rate);
            e.execute("event.tempo", &json!({"at": at, "bpm": bpm})).unwrap();
        }
        let map = e.session().tempo.tempos().to_vec();
        (e, map)
    }

    #[test]
    fn drawn_tempo_density_changes_spacing_and_keeps_end_rate_and_exterior_intact() {
        let mut e = crate::Engine::default();
        e.session_mut().tempo.set_tempo(960, 112.0).unwrap();
        e.session_mut().tempo.set_tempo(1800, 130.0).unwrap();
        let prior = e.session().tempo.clone();
        let points = json!([{"tick": 240, "bpm": 95.0}, {"tick": 720, "bpm": 150.0}, {"tick": 1400, "bpm": 105.0}]);

        let mut counts = Vec::new();
        for interval in [240, 120] {
            let result = e.execute("event.tempo_draw", &json!({"points": points, "interval_ticks": interval})).unwrap();
            counts.push(result["points"].as_u64().unwrap());
            let map = &e.session().tempo;
            assert_eq!(map.tempo_at_tick(240), 95.0);
            assert_eq!(map.tempo_at_tick(720), 150.0);
            assert_eq!(map.tempo_at_tick(1400), 105.0);
            assert_eq!(map.tempo_at_tick(1401), prior.tempo_at_tick(1401));
            assert_eq!(map.tempos().first(), prior.tempos().first());
            assert_eq!(map.tempos().last(), prior.tempos().last());
            assert_eq!(map.tempos()[2].tick - map.tempos()[1].tick, interval);
            assert!(e.undo());
            assert_eq!(e.session().tempo, prior);
        }
        assert!(counts[1] > counts[0]);
    }

    #[test]
    fn tapped_tempo_ignores_one_stray_interval_and_updates_only_the_active_step() {
        let (mut e, _) = tempo_fixture();
        e.execute("event.tempo", &json!({"at": "bars_beats:1|2|0", "bpm": 96, "beat_unit": "1/4."})).unwrap();
        let before = e.session_arc();
        let result = e.execute("event.tempo_tap", &json!({"at": "bars_beats:1|2|120", "taps": [0.0, 0.6, 1.2, 3.4]})).unwrap();
        assert_eq!(result["bpm"], 100.0);
        let s = e.session();
        let old = before.tempo.tempos();
        let new = s.tempo.tempos();
        assert_eq!((&new[..1], &new[2..]), (&old[..1], &old[2..]));
        assert_eq!(new[1].tick, old[1].tick);
        assert_eq!(new[1].bpm, 100.0);
        assert_eq!(s.tempo_unit(new[1].tick), before.tempo_unit(old[1].tick));
        let measured = s.tempo.clone();
        assert!(e.execute("event.tempo_tap", &json!({"taps": [0.0, 0.01, 0.02, 0.03]})).is_err());
        assert_eq!(e.session().tempo, measured);
        assert!(e.undo());
        assert_eq!(e.session().tempo, before.tempo);
    }

    #[test]
    fn moving_a_tempo_point_keeps_its_beat_unit_and_rejects_collisions_atomically() {
        let mut e = crate::Engine::default();
        e.execute("event.tempo", &json!({"at": "bars_beats:1|2|0", "bpm": 80, "beat_unit": "1/4."})).unwrap();
        e.execute("event.tempo", &json!({"at": "bars_beats:1|3|0", "bpm": 95})).unwrap();
        let before = e.session_arc();
        assert!(e.execute("event.tempo_move", &json!({"tick": 960, "to_tick": 1920, "bpm": 133})).is_err());
        assert_eq!(e.session().tempo, before.tempo);
        e.execute("event.tempo_move", &json!({"tick": 960, "to_tick": 1440, "bpm": 133})).unwrap();
        let s = e.session();
        let events = s.tempo.tempos();
        assert_eq!((events[0], events[2]), (before.tempo.tempos()[0], before.tempo.tempos()[2]));
        assert_eq!((events[1].tick, events[1].bpm), (1440, 133.0));
        assert_eq!(s.tempo_unit(1440), before.tempo_unit(960));
        assert_eq!(s.tempo_unit(960), BeatUnit::QUARTER);
        assert!(e.undo());
        assert_eq!(e.session().tempo, before.tempo);
        assert_eq!(e.session().tempo_unit(960), before.tempo_unit(960));
    }

    #[test]
    fn copied_tempo_changes_paste_at_relative_beats_and_preserve_source_and_beat_units() {
        let (mut e, _) = tempo_fixture();
        e.execute("event.tempo", &json!({"at": "bars_beats:1|2|0", "bpm": 80, "beat_unit": "1/4."})).unwrap();
        let prior = e.session_arc();
        let undo = e.undo_history();
        let source = prior.tempo.tempos().get(1..4).unwrap();
        let ticks: Vec<_> = source.iter().map(|event| event.tick).collect();
        e.execute("event.tempo_copy", &json!({"ticks": ticks})).unwrap();
        assert_eq!(e.undo_history(), undo);
        assert_eq!(e.session().tempo, prior.tempo);
        let start = prior.tempo.bar_start_tick(3);
        let result = e.execute("event.tempo_paste", &json!({"at": "bars_beats:3|1|0"})).unwrap();
        let pasted = result["ticks"].as_array().unwrap();
        let s = e.session();
        assert_eq!(pasted.len(), source.len());
        assert_eq!(&s.tempo.tempos()[..prior.tempo.tempos().len()], prior.tempo.tempos());
        for (event, original) in s.tempo.tempos()[prior.tempo.tempos().len()..].iter().zip(source) {
            assert_eq!(event.tick - start, original.tick - source[0].tick);
            assert_eq!(event.bpm, original.bpm);
            assert_eq!(s.tempo_unit(event.tick), prior.tempo_unit(original.tick));
        }
        assert!(e.execute("event.tempo_paste", &json!({"at": "bars_beats:3|1|0"})).is_err());
        assert!(e.undo());
        assert_eq!(e.session().tempo, prior.tempo);
    }

    #[test]
    fn selected_tempo_scale_preserves_unselected_events_and_has_single_undo() {
        let (mut e, original) = tempo_fixture();
        let ticks = [960, 1920, 2880];
        e.execute("event.tempo_scale", &json!({"ticks": ticks, "factor": 1.25})).unwrap();
        let edited = e.session().tempo.tempos();
        for (old, new) in original.iter().zip(edited) {
            assert_eq!(old.tick, new.tick);
            let factor = if ticks.contains(&old.tick) { 1.25 } else { 1.0 };
            assert!((new.bpm / old.bpm - factor).abs() < 1e-9);
        }
        let edited = edited.to_vec();
        assert!(e.execute("event.tempo_scale", &json!({"ticks": ticks, "factor": 12.0})).is_err());
        assert_eq!(e.session().tempo.tempos(), edited.as_slice());
        assert!(e.undo());
        assert_eq!(e.session().tempo.tempos(), &original);
    }

    #[test]
    fn stretching_selected_tempo_events_resizes_absolute_intervals_at_the_same_rates() {
        let (mut e, original) = tempo_fixture();
        let snapshot = e.session_arc();
        let ticks = [960, 1920, 2880];
        let samples = |tick| snapshot.tempo.tick_to_samples(tick, snapshot.sample_rate);
        let length = (samples(ticks[2]) - samples(ticks[0])) * 5 / 4;
        let result = e.execute("event.tempo_stretch", &json!({"ticks": ticks, "length": length})).unwrap();
        let s = e.session();
        let map = &s.tempo;
        let stretched = map.tempos();
        let moved = &stretched[1..4];
        assert_eq!(map.tick_to_samples(moved[0].tick, s.sample_rate), samples(ticks[0]));
        for (old, new) in original[1..4].iter().zip(moved) {
            assert_eq!(old.bpm, new.bpm);
            let old_gap = samples(old.tick) - samples(ticks[0]);
            let new_gap = map.tick_to_samples(new.tick, s.sample_rate) - samples(ticks[0]);
            assert_eq!(new_gap, old_gap * 5 / 4);
        }
        assert_eq!((stretched[0], stretched[4]), (original[0], original[4]));
        assert_eq!(result["length"], length);
        assert!(e.undo());
        assert_eq!(e.session().tempo.tempos(), original.as_slice());
    }

    #[test]
    fn stretching_rejects_crossing_an_unselected_tempo_and_leaves_the_map_intact() {
        let (mut e, original) = tempo_fixture();
        for (ticks, factor) in [([960, 1920], 2.0), ([960, 2880], 0.1)] {
            let err = e.execute("event.tempo_stretch", &json!({"ticks": ticks, "factor": factor})).unwrap_err();
            assert!(err.to_string().contains("collide or cross"), "{err}");
            assert_eq!(e.session().tempo.tempos(), original.as_slice());
        }
    }

    #[test]
    fn selected_tempo_nudge_uses_the_musical_increment_and_reverses_without_rate_drift() {
        let (mut e, original) = tempo_fixture();
        let ticks = [960, 1920, 2880];
        e.execute("view.nudge", &json!({"value": "1/16"})).unwrap();
        let moved = e.execute("event.tempo_nudge", &json!({"ticks": ticks, "direction": 1})).unwrap();
        let edited = e.session().tempo.tempos();
        for (old, new) in original.iter().zip(edited) {
            assert_eq!(old.bpm, new.bpm);
            assert_eq!(new.tick - old.tick, if ticks.contains(&old.tick) { TICKS_PER_QUARTER / 4 } else { 0 });
        }
        let edited = edited.to_vec();
        assert!(e.execute("event.tempo_nudge", &json!({"ticks": moved["ticks"], "direction": 1, "step_ticks": 720})).is_err());
        assert_eq!(e.session().tempo.tempos(), edited.as_slice());
        e.execute("event.tempo_nudge", &json!({"ticks": moved["ticks"], "direction": -1})).unwrap();
        assert_eq!(e.session().tempo.tempos(), &original);
    }

    #[test]
    fn renumbering_round_trips_positions_without_moving_conductor_or_clip_events() {
        let mut e = demo_engine();
        let s = e.session();
        let at = s.tempo.tick_to_samples(s.tempo.bar_start_tick(4), s.sample_rate);
        let format = |e: &mut crate::Engine, at: i64, format: &str| e.execute("session.format_time", &json!({"at": at, "format": format})).unwrap();
        let before = e.session_arc();
        let tc = format(&mut e, at, "timecode");
        e.execute("event.renumber_bars", &json!({"at": "bars_beats:4|1|0", "bar": 17})).unwrap();
        assert_eq!(e.session().tempo, before.tempo);
        assert!(e.session().all_clips().eq(before.all_clips()));
        assert_eq!(format(&mut e, at, "timecode"), tc);
        assert_eq!(format(&mut e, at, "bars_beats")["text"], "17| 1| 000");
        let result = e.execute("transport.locate", &json!({"at": "bars_beats:17|1|0"})).unwrap();
        assert_eq!(result["at"], at);
        let saved = e.session().to_json().unwrap();
        let reopened = soundcraft_model::Session::from_json(&saved).unwrap();
        assert_eq!(reopened.format_timeline_position(at, soundcraft_time::TimeFormat::BarsBeats), "17| 1| 000");
        assert!(e.undo());
        assert_eq!(format(&mut e, at, "bars_beats")["text"], "4| 1| 000");
    }

    fn generated_midi_clip(e: &mut crate::Engine, name: &str, notes: &[(i64, u8)]) -> (soundcraft_model::TrackId, soundcraft_model::ClipId) {
        use soundcraft_model::{ChannelFormat, ClipId, TrackKind};
        let track = e.session_mut().add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some(name));
        let result = e.execute("midi.new_clip", &json!({"track": track.0, "start": 0, "end": 72_000})).unwrap();
        let clip = ClipId(result["clip"].as_u64().unwrap());
        for (tick, pitch) in notes {
            e.execute("midi.note_add", &json!({"clip": clip.0, "start_ticks": tick, "pitch": pitch, "length_ticks": 160})).unwrap();
        }
        (track, clip)
    }

    fn clip_notes(s: &soundcraft_model::Session, id: soundcraft_model::ClipId) -> &[soundcraft_midi::Note] {
        let (_, clip) = s.find_clip(id).unwrap();
        let soundcraft_model::ClipContent::Midi { sequence } = &clip.content else { panic!("expected MIDI clip") };
        &sequence.notes
    }

    #[test]
    fn constraining_a_key_changes_only_chromatic_onsets_within_its_passage() {
        let mut e = crate::Engine::default();
        let (_, clip) = generated_midi_clip(&mut e, "Keys", &[(0, 61), (480, 62), (960, 66), (1440, 71), (1920, 66)]);
        e.execute("event.add_key_change", &json!({"at": 48_000, "key": "G major"})).unwrap();
        let before = e.session_arc();
        let mut expected = clip_notes(&before, clip).to_vec();
        expected[2].pitch = 65;
        expected[3].pitch = 70;
        let result = e.execute("event.add_key_change", &json!({"at": 12_000, "key": "D minor", "constrain": true})).unwrap();
        assert_eq!(result["notes_changed"], 2);
        assert_eq!(clip_notes(e.session(), clip), expected);
        assert_eq!(e.session().key_signatures.len(), before.key_signatures.len() + 1);
        assert!(e.undo());
        assert_eq!(clip_notes(e.session(), clip), clip_notes(&before, clip));
        assert_eq!(e.session().key_signatures, before.key_signatures);
    }

    #[test]
    fn diatonic_key_change_preserves_scale_degrees_chromatic_alterations_and_note_timing() {
        let mut e = crate::Engine::default();
        let (_, clip) = generated_midi_clip(&mut e, "Melody", &[(0, 60), (480, 60), (720, 61), (960, 62), (1440, 64), (1920, 64)]);
        e.execute("event.add_key_change", &json!({"at": 0, "key": "C major"})).unwrap();
        e.execute("event.add_key_change", &json!({"at": 48_000, "key": "G major"})).unwrap();
        let before = e.session_arc();
        let mut expected = clip_notes(&before, clip).to_vec();
        for (note, pitch) in expected.iter_mut().zip([60, 62, 63, 64, 65, 64]) {
            note.pitch = pitch;
        }
        let result = e.execute("event.add_key_change", &json!({"at": 12_000, "key": "D minor", "transpose": true})).unwrap();
        assert_eq!(result["notes_changed"], 4);
        assert_eq!(clip_notes(e.session(), clip), expected);
        assert_eq!(e.session().key_signatures[1], (12_000, "D minor".into()));
        assert!(e.undo());
        assert_eq!(clip_notes(e.session(), clip), clip_notes(&before, clip));
        assert_eq!(e.session().key_signatures, before.key_signatures);
    }

    #[test]
    fn unpitched_tracks_keep_every_note_through_both_key_change_edits_after_reopening() {
        let mut e = crate::Engine::default();
        let (_, melody) = generated_midi_clip(&mut e, "Melody", &[(0, 60), (480, 61)]);
        let (drum_track, drums) = generated_midi_clip(&mut e, "Drums", &[(0, 36), (480, 37)]);
        e.execute("track.unpitched", &json!({"track": drum_track.0, "unpitched": true})).unwrap();
        let saved = e.session().to_json().unwrap();
        e.replace_session(soundcraft_model::Session::from_json(&saved).unwrap());
        assert_eq!(e.execute("track.inspect", &json!({"track": "Drums"})).unwrap()["unpitched"], true);
        assert_eq!(e.execute("track.inspect", &json!({"track": "Melody"})).unwrap()["unpitched"], false);
        let original = e.session_arc();
        for edit in ["transpose", "constrain"] {
            let mut params = json!({"key": "D minor", "at": 0});
            params[edit] = json!(true);
            e.execute("event.add_key_change", &params).unwrap();
            assert_eq!(clip_notes(e.session(), drums), clip_notes(&original, drums));
            assert_ne!(clip_notes(e.session(), melody), clip_notes(&original, melody));
            assert!(e.undo());
        }
    }

    fn marker_name(e: &crate::Engine, id: u64) -> String {
        e.session().markers.iter().find(|m| m.id.0 == id).map(|m| m.name.clone()).unwrap_or_default()
    }

    /// `markers.edit` documents `name`: with `id` or `number` selecting the location, it is the new name.
    #[test]
    fn edit_marker_renames_with_documented_name() {
        let mut e = crate::Engine::default();
        let verse = e.execute("markers.add", &json!({"name": "Verse", "at": 1000})).unwrap();
        let outro = e.execute("markers.add", &json!({"name": "Outro", "at": 3000})).unwrap();
        let (verse_id, outro_id) = (verse["id"].as_u64().unwrap(), outro["id"].as_u64().unwrap());

        e.execute("markers.edit", &json!({"id": verse_id, "name": "Chorus"})).unwrap();
        assert_eq!((marker_name(&e, verse_id), marker_name(&e, outro_id)), ("Chorus".into(), "Outro".into()));

        e.execute("markers.edit", &json!({"number": outro["number"], "name": "Bridge"})).unwrap();
        assert_eq!((marker_name(&e, verse_id), marker_name(&e, outro_id)), ("Chorus".into(), "Bridge".into()));

        e.execute("markers.edit", &json!({"name": "Bridge", "comments": "last"})).unwrap();
        let s = e.session();
        let bridge = s.markers.iter().find(|m| m.id.0 == outro_id).unwrap();
        assert_eq!((bridge.name.as_str(), bridge.comments.as_str()), ("Bridge", "last"));
    }

    /// `markers.add` with only `start` or only `end` places the marker there, not at the edit selection.
    #[test]
    fn markers_add_start_or_end_alone_is_used() {
        let mut e = demo_engine();
        assert_ne!(e.session().edit.selection.start, 96_000);
        let a = e.execute("markers.add", &json!({"name": "A", "start": 96_000})).unwrap();
        let b = e.execute("markers.add", &json!({"name": "B", "end": 96_000})).unwrap();
        let c = e.execute("markers.add", &json!({"name": "C", "start": 1000, "end": 2000})).unwrap();
        let find = |r: &serde_json::Value| e.session().markers.iter().find(|m| Some(m.id.0) == r["id"].as_u64()).map(|m| (m.start, m.end));
        assert_eq!(find(&a), Some((96_000, 96_000)));
        assert_eq!(find(&b), Some((96_000, 96_000)));
        assert_eq!(find(&c), Some((1000, 2000)));
    }

    /// A plain marker added during playback is a point at the playhead, whatever the edit selection is.
    #[test]
    fn markers_add_while_playing_is_a_point_at_the_playhead() {
        let mut e = demo_engine();
        e.session_mut().edit.selection.start = 48_000;
        e.session_mut().edit.selection.end = 48_000;
        e.transport.playing = true;
        e.transport.position = 4800;
        let r = e.execute("markers.add", &json!({"name": "M"})).unwrap();
        let m = e.session().markers.iter().find(|m| Some(m.id.0) == r["id"].as_u64()).map(|m| (m.start, m.end));
        assert_eq!(m, Some((4800, 4800)));
    }

    /// `markers.edit` documents `color`: it sets the memory location's RGB colour, undoably; `null` clears it.
    #[test]
    fn edit_marker_sets_documented_color() {
        let mut e = demo_engine();
        let n = e.session().markers.first().unwrap().number;
        let color = |e: &crate::Engine| e.session().markers.iter().find(|m| m.number == n).unwrap().color;
        assert_eq!(color(&e), None);

        e.execute("markers.edit", &json!({"number": n, "color": [255, 0, 0]})).unwrap();
        assert_eq!(color(&e), Some([255, 0, 0]));
        assert!(e.undo());
        assert_eq!(color(&e), None);
        assert!(e.redo());
        assert_eq!(color(&e), Some([255, 0, 0]));

        e.execute("markers.edit", &json!({"number": n, "color": null})).unwrap();
        assert_eq!(color(&e), None);

        for bad in [json!([1, 2]), json!([1, 2, 300]), json!("red"), json!([1, 2, -3])] {
            assert!(e.execute("markers.edit", &json!({"number": n, "color": bad})).is_err());
            assert_eq!(color(&e), None);
        }
    }

    /// `markers.add` rejects an unknown or non-string `kind` instead of silently adding a plain
    /// marker; an absent or null one still means a plain marker.
    #[test]
    fn markers_add_rejects_an_unknown_kind() {
        let mut e = crate::Engine::default();
        let err = e.execute("markers.add", &json!({"name": "x", "kind": "garbage"})).unwrap_err();
        assert!(err.to_string().contains("kind"), "unexpected error: {err}");
        assert!(e.session().markers.is_empty());
        for bad in [json!(123), json!(true), json!(["marker"]), json!({"kind": "marker"}), json!(1.5)] {
            let err = e.execute("markers.add", &json!({"name": "x", "kind": bad})).unwrap_err();
            assert!(err.to_string().contains("kind"), "{bad}: unexpected error: {err}");
            assert!(e.session().markers.is_empty(), "{bad}: a marker was added");
        }
        let plain = e.execute("markers.add", &json!({"name": "Plain", "kind": null, "at": 500})).unwrap();
        assert_eq!(e.session().markers.len(), 1, "null is still an omitted kind");
        let verse = e.execute("markers.add", &json!({"name": "Verse", "kind": "marker", "at": 1000})).unwrap();
        let pre = e.execute("markers.add", &json!({"name": "Pre", "kind": "none", "at": 2000})).unwrap();
        let kind_of =
            |e: &crate::Engine, r: &serde_json::Value| e.session().markers.iter().find(|m| Some(m.id.0) == r["id"].as_u64()).map(|m| m.kind);
        assert_eq!(kind_of(&e, &plain), Some(soundcraft_model::MarkerKind::Marker));
        assert_eq!(kind_of(&e, &verse), Some(soundcraft_model::MarkerKind::Marker));
        assert_eq!(kind_of(&e, &pre), Some(soundcraft_model::MarkerKind::None));
    }

    #[test]
    fn only_musically_referenced_markers_follow_tempo_after_reopening() {
        use super::marker_is_musical;
        use crate::Engine;

        let mut e = Engine::default();
        e.execute("event.tempo", &json!({"at": 0, "bpm": 120.0})).unwrap();
        e.execute("markers.add", &json!({"name": "Beat", "at": 48_000, "reference": "musical"})).unwrap();
        e.execute("markers.add", &json!({"name": "Time", "at": 48_000, "reference": "absolute"})).unwrap();
        e.execute("markers.add", &json!({"name": "Phrase", "kind": "selection", "start": 24_000, "end": 72_000, "reference": "musical"})).unwrap();
        let (bytes, _) = crate::io::session_bundle(e.session()).unwrap();
        let mut e = Engine::default();
        crate::io::open_session_bytes(&mut e, "Marker references.scraftz", &bytes).unwrap();
        let position = |e: &Engine, name: &str| {
            let m = e.session().markers.iter().find(|m| m.name == name).unwrap();
            (m.start, m.end, marker_is_musical(e.session(), m.id))
        };
        assert_eq!(position(&e, "Beat"), (48_000, 48_000, true));
        assert_eq!(position(&e, "Time"), (48_000, 48_000, false));
        e.execute("event.tempo", &json!({"at": 0, "bpm": 60.0})).unwrap();
        assert_eq!(position(&e, "Beat"), (96_000, 96_000, true));
        assert_eq!(position(&e, "Time"), (48_000, 48_000, false));
        assert_eq!(position(&e, "Phrase"), (48_000, 144_000, true));
        assert_eq!(e.undo_history().len(), 1);
        assert!(e.undo());
        assert_eq!(position(&e, "Beat"), (48_000, 48_000, true));
        assert!(e.redo());
        assert_eq!(position(&e, "Beat"), (96_000, 96_000, true));

        e.execute("markers.edit", &json!({"name": "Beat", "reference": "absolute"})).unwrap();
        e.execute("markers.edit", &json!({"name": "Time", "reference": "musical", "at": 72_000})).unwrap();
        e.execute("event.tempo", &json!({"at": 0, "bpm": 120.0})).unwrap();
        assert_eq!(position(&e, "Beat"), (96_000, 96_000, false));
        assert_eq!(position(&e, "Time"), (36_000, 36_000, true));
    }

    /// Constant replaces the tempo over [start, end) only; the tempo at the old end tick carries on after it.
    #[test]
    fn tempo_constant_is_bounded_by_its_range() {
        let mut e = crate::Engine::default();
        e.execute("event.tempo", &json!({"bpm": 100.0, "at": 0})).unwrap();
        e.execute("event.tempo", &json!({"bpm": 140.0, "at": 48_000})).unwrap();
        let s = e.session();
        let (t0, t1) = (s.tempo.samples_to_ticks(24_000, s.sample_rate), s.tempo.samples_to_ticks(96_000, s.sample_rate));
        let mid = s.tempo.samples_to_ticks(72_000, s.sample_rate);
        let after = s.tempo.tempo_at_tick(t1);
        e.execute("event.tempo_constant", &json!({"bpm": 90.0, "start": 24_000, "end": 96_000})).unwrap();
        let tempo = &e.session().tempo;
        assert_eq!(tempo.tempo_at_tick(t0 - 1), 100.0, "before the range");
        assert_eq!(tempo.tempo_at_tick(t0), 90.0);
        assert_eq!(tempo.tempo_at_tick(mid), 90.0, "the interior change is replaced");
        assert_eq!(tempo.tempo_at_tick(t1), after, "the old tempo resumes at the end");
        assert_eq!(after, 140.0);
    }
}
