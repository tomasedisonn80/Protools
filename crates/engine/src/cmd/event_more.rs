//! More Event menu commands: the operations windows, Move Song Start, tempo curves, MIDI
//! operations (split notes, input quantize, step input, restore/flatten performance), MIDI track
//! offsets and real-time properties, chord extraction, Beat Detective, Identify Beat and
//! Retrospective Record.
use super::{
    CommandSpec, always, bad, bool_or, clip_ids_param, f32_or, f64_or, has_range, has_selection, has_tracks, i64_or, position_param, range_param,
    str_param, track_param, tracks_param, tracks_required,
};

use super::more_util::{store_value, track_key, values_with_prefix};
use crate::{Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_midi::Note;
use soundcraft_midi::ops::QuantizeOptions;
use soundcraft_model::{BeatAnchors, BeatUnit, MeterClick, TempoNotation};
use soundcraft_model::{ChannelFormat, Clip, ClipContent, ClipId, MarkerKind, Session, Track, TrackId, TrackKind};
use soundcraft_time::{MAX_POSITION, Range, Samples, TICKS_PER_QUARTER, TempoMap};

mod source_meter;
mod trigger_collections;
pub use trigger_collections::{BeatTrigger, BeatTriggerCollection, beat_trigger_collection_names};
mod trigger_gap_fill;
mod trigger_map;
mod trigger_separation;

/// Most tempo events one curve may write.
const MAX_TEMPO_EVENTS: i64 = 10_000;

#[derive(Clone, Copy)]
enum Curve {
    Linear,
    Parabolic,
    Sigmoid,
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "event.time_ops_window", "Time Operations Window", ["Event", "Time Operations"], None, "{} — tempo/meter map, song start and selection for the Time Operations window", always, |e, _| Ok(time_state(e.session()))),
        cmd!(query "event.tempo_ops_window", "Tempo Operations Window", ["Event", "Tempo Operations"], None, "{}", always, |e, _| Ok(time_state(e.session()))),
        cmd!(query "event.midi_ops_window", "MIDI Operations Window", ["Event", "MIDI Operations"], None, "{} — input quantize and stored performances", always, |e, _| {
            let s = e.session();
            Ok(json!({"input_quantize": input_quantize_state(s), "performances": s.midi_originals.len(), "rtp": values_with_prefix(&s.edit, "rtp.")}))
        }),
        cmd!(
            "event.move_song_start",
            "Move Song Start...",
            ["Event", "Time Operations"],
            None,
            "{to: position} — moves the song start; tick-based clips and later tempo/meter events move with it",
            always,
            move_song_start
        ),
        cmd!(
            "event.tempo_linear",
            "Linear...",
            ["Event", "Tempo Operations"],
            None,
            "{start?, end?, start_bpm?, end_bpm, resolution?: '1/8'|ticks}",
            always,
            |e, p| tempo_curve(e, p, Curve::Linear, "event.tempo_linear")
        ),
        cmd!(
            "event.tempo_parabolic",
            "Parabolic...",
            ["Event", "Tempo Operations"],
            None,
            "{start?, end?, start_bpm?, end_bpm, curvature?: -1..1 (0.5), resolution?}",
            always,
            |e, p| tempo_curve(e, p, Curve::Parabolic, "event.tempo_parabolic")
        ),
        cmd!(
            "event.tempo_s_curve",
            "S-Curve...",
            ["Event", "Tempo Operations"],
            None,
            "{start?, end?, start_bpm?, end_bpm, resolution?}",
            always,
            |e, p| tempo_curve(e, p, Curve::Sigmoid, "event.tempo_s_curve")
        ),
        cmd!(
            "event.tempo_stretch",
            "Stretch...",
            ["Event", "Tempo Operations"],
            None,
            "{ticks?: [tempo event tick], start?, end?, factor? | length?: new sample length} — with ticks resizes event spacing at original BPM; otherwise scales BPM in the selection",
            always,
            tempo_stretch
        ),
        cmd!(
            "event.select_split_notes",
            "Select/Split Notes...",
            ["Event", "MIDI Operations"],
            None,
            "{clips?, pitch_from?: 0, pitch_to?: 127, action?: select|split} — split moves the matching notes to a new MIDI track",
            has_selection,
            select_split
        ),
        cmd!(noundo "event.input_quantize", "Input Quantize...", ["Event", "MIDI Operations"], None, "{enabled?: bool, grid?: '1/16'|ticks, strength?: 0..100, swing?: 0..100}", always, input_quantize),
        cmd!(
            "event.step_input",
            "Step Input...",
            ["Event", "MIDI Operations"],
            None,
            "{track?, pitch?: 60 | pitches?: [..] | notes?: [{pitch, velocity}], duration?: '1/8'|ticks, tuplet?: {notes, in_time_of}, gate_percent?: 1..100, velocity?: 100, rest?: bool, advance?: true}",
            has_tracks,
            step_input
        ),
        cmd!(
            "event.restore_performance",
            "Restore Performance...",
            ["Event", "MIDI Operations"],
            None,
            "{attributes?: [timing|pitch|duration|velocity|channel|mute|controllers], clips?} — returns only the chosen attributes of a MIDI clip's stored original performance; omit to restore everything",
            has_selection,
            |e, p| performance(e, p, false)
        ),
        cmd!(
            "event.flatten_performance",
            "Flatten Performance...",
            ["Event", "MIDI Operations"],
            None,
            "{clips?} — makes the current notes the performance that Restore returns to",
            has_selection,
            |e, p| performance(e, p, true)
        ),
        cmd!(noundo "event.midi_track_offsets", "MIDI Track Offsets", ["Event"], None, "{track?, offset?: samples|{seconds}} — sets (or lists) per-track MIDI playback offsets", always, midi_offsets),
        cmd!(
            "event.midi_clip_rtp",
            "MIDI Clip Real-Time Properties",
            [],
            None,
            "{clip? | clips?, velocity?: ±127, transpose?: ±127, duration?: percent, clear?: bool}",
            always,
            midi_clip_rtp
        ),
        cmd!(noundo "event.midi_rtp", "MIDI Real-Time Properties", ["Event"], None, "{tracks?, velocity?: ±127, transpose?: ±127, duration?: % (100), delay?: ticks | delay_ms?: milliseconds, quantize?: bool, quantize_grid?: note value | ticks, clear?: bool}", always, midi_rtp),
        cmd!(
            "event.extract_chords",
            "Extract Chords from Selection",
            ["Event"],
            None,
            "{tracks?, start?, end?} — names the chord in each bar and adds it as a marker on Markers 2",
            has_range,
            extract_chords
        ),
        cmd!(
            "event.beat_detective",
            "Beat Analysis",
            ["Event"],
            None,
            "{tracks?, start?, end?, sensitivity?: 0.5, midi_chord_trigger?: first_note|loudest_note, frequency_band?: full|low|high, source_meter?: {numerator, denominator, bars}, separate?: false, pre_hit_ms?: 0..1000, set_tempo?: false}",
            has_range,
            beat_detective
        ),
        cmd!(
            "event.trigger_collection",
            "Beat Trigger Collection",
            [],
            None,
            "{action?: list|load|append, name?, start?, end?, duplicate_ms?: 15, triggers?: [{sample, bar, beat, tracks}]}",
            always,
            trigger_collections::command
        ),
        cmd!(
            "event.tempo_map_from_triggers",
            "Generate Tempo Map from Triggers",
            [],
            None,
            "{start?, end?, triggers: [{sample, bar, beat}], preserve_samples?: bool, clips?} — fits approved triggers while keeping the surrounding tempo map",
            has_range,
            trigger_map::apply
        ),
        cmd!(
            "event.identify_beat",
            "Identify Beat...",
            ["Event"],
            Some("Cmd+I"),
            "{at, bar, beat?: 1, tick?: 0} anchors a beat to a sample; {start?, end?, bars?: 1, beats?: 0} sets tempo across the selection",
            always,
            identify_beat
        ),
        cmd!(
            "event.beat_fill_gaps",
            "Fill Beat Gaps",
            [],
            None,
            "{tracks?, start?, end?, transition_ms?: 0..1000} — fills internal gaps from available source handles",
            has_range,
            trigger_gap_fill::apply
        ),
        cmd!(
            "event.beat_anchor_move",
            "Move Beat Anchor",
            [],
            None,
            "{tick: absolute musical tick, at: audio position}",
            always,
            super::beat_anchors::move_anchor
        ),
        cmd!("event.beat_anchor_remove", "Remove Beat Anchor", [], None, "{tick: absolute musical tick}", always, super::beat_anchors::remove),
        cmd!(
            "event.retrospective_record",
            "Retrospective Record",
            ["Event"],
            None,
            "{track?, notes?: [{pitch, start?: position | start_ticks?, length_ticks?: 240, velocity?: 100}]} — turns captured MIDI into a clip (input quantize applies)",
            always,
            retro_record
        ),
    ]
}

fn time_state(s: &Session) -> Value {
    json!({
        "tempos": s.tempo.tempos().iter().map(|event| {
            let unit = s.tempo_unit(event.tick);
            json!({"tick": event.tick, "bpm": event.bpm, "beat_unit": unit.id(), "authored_bpm": event.bpm / unit.quarter_ratio()})
        }).collect::<Vec<_>>(),
        "meters": s.tempo.meters().iter().map(|event| {
            let unit = s.meter_click_unit(event.tick).map_or_else(|| "meter_beat".into(), BeatUnit::id);
            json!({"tick": event.tick, "numerator": event.numerator, "denominator": event.denominator, "click_unit": unit})
        }).collect::<Vec<_>>(),
        "beat_anchors": s.beat_anchors().iter().map(|anchor| json!({"tick": anchor.tick, "sample": anchor.sample})).collect::<Vec<_>>(),
        "song_start": s.edit.value("song.start", 0.0),
        "selection": s.edit.selection,
        "sample_rate": s.sample_rate.hz(),
    })
}

/// Duration in ticks from a note-value string or a number of ticks.
fn note_ticks(v: Option<&Value>, default: i64) -> i64 {
    match v {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(default).clamp(1, TICKS_PER_QUARTER * 64),
        Some(Value::String(s)) => match s.trim() {
            "1/1" | "1" | "bar" => TICKS_PER_QUARTER * 4,
            "1/2" => TICKS_PER_QUARTER * 2,
            "1/4" => TICKS_PER_QUARTER,
            "1/4t" => TICKS_PER_QUARTER * 2 / 3,
            "1/8" => TICKS_PER_QUARTER / 2,
            "1/8t" => TICKS_PER_QUARTER / 3,
            "1/16" => TICKS_PER_QUARTER / 4,
            "1/16t" => TICKS_PER_QUARTER / 6,
            "1/32" => TICKS_PER_QUARTER / 8,
            "1/64" => TICKS_PER_QUARTER / 16,
            _ => default,
        },
        _ => default,
    }
}

fn move_song_start(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "event.move_song_start";
    let to = position_param(e, id, p, "to")?.ok_or_else(|| bad(id, "`to` required"))?.max(0);
    let s = e.session_mut();
    let from = s.edit.value("song.start", 0.0).max(0.0) as Samples;
    let delta = to - from;
    if delta == 0 {
        return Ok(json!({"song_start": to, "moved": 0}));
    }
    let bpm0 = s.tempo.tempo_at_tick(0);
    let dticks = (delta as f64 * bpm0 * TICKS_PER_QUARTER as f64 / (60.0 * s.sample_rate.as_f64())).round() as i64;
    // Tempo and meter events after the start move with the song.
    let old = s.tempo.clone();
    let mut map = TempoMap::new(old.tempo_at_tick(0), old.meter_at_tick(0).numerator, old.meter_at_tick(0).denominator)
        .map_err(|err| bad(id, err.to_string()))?;
    for t in old.tempos().iter().filter(|t| t.tick > 0) {
        map.set_tempo((t.tick + dticks).max(1), t.bpm).map_err(|err| bad(id, err.to_string()))?;
    }
    for m in old.meters().iter().filter(|m| m.tick > 0) {
        map.set_meter((m.tick + dticks).max(1), m.numerator, m.denominator).map_err(|err| bad(id, err.to_string()))?;
    }
    let tempo_moves: Vec<_> = old.tempos().iter().filter(|event| event.tick > 0).map(|event| (event.tick, (event.tick + dticks).max(1))).collect();
    let meter_moves: Vec<_> = old
        .meters()
        .iter()
        .skip(1)
        .zip(map.meters().iter().skip(1))
        .filter_map(|(from, to)| (from.tick != to.tick).then_some((from.tick, to.tick)))
        .collect();
    s.tempo = map;
    s.relocate_tempo_units(&tempo_moves);
    s.relocate_meter_click_units(&meter_moves);
    let mut moved = 0;
    for tr in s.tracks.iter_mut().filter(|t| t.ticks_timebase && t.kind.has_playlist()) {
        if let Some(pl) = tr.playlist_mut() {
            for c in &mut pl.clips {
                c.start = c.start.saturating_add(delta).max(0);
                moved += 1;
            }
            pl.sort();
        }
    }
    s.edit.values.insert("song.start".into(), to as f64);
    Ok(json!({"song_start": to, "moved": moved}))
}

fn selection_ticks(e: &Engine, p: &Value, id: &str) -> Result<(Range, i64, i64)> {
    let r = range_param(e, id, p)?;
    if r.is_empty() {
        return Err(bad(id, "select a range on the timeline"));
    }
    let s = e.session();
    let t0 = s.tempo.samples_to_ticks(r.start, s.sample_rate);
    let t1 = s.tempo.samples_to_ticks(r.end, s.sample_rate);
    if t1 <= t0 {
        return Err(bad(id, "the selection is too short"));
    }
    Ok((r, t0, t1))
}

fn tempo_curve(e: &mut Engine, p: &Value, curve: Curve, id: &str) -> Result<Value> {
    let (_, t0, t1) = selection_ticks(e, p, id)?;
    let res = note_ticks(p.get("resolution"), TICKS_PER_QUARTER / 2);
    if (t1 - t0) / res > MAX_TEMPO_EVENTS {
        return Err(bad(id, "too many tempo events: use a coarser resolution"));
    }
    let s = e.session_mut();
    let a = f64_or(p, "start_bpm", s.tempo.tempo_at_tick(t0));
    let b = p.get("end_bpm").and_then(Value::as_f64).filter(|v| v.is_finite()).ok_or_else(|| bad(id, "`end_bpm` required"))?;
    let curvature = f64_or(p, "curvature", 0.5).clamp(-1.0, 1.0);
    let after = s.tempo.tempo_at_tick(t1);
    let had_end = s.tempo.tempos().iter().any(|x| x.tick == t1);
    let inside: Vec<i64> = s.tempo.tempos().iter().map(|x| x.tick).filter(|t| *t > t0 && *t < t1).collect();
    for t in inside {
        s.tempo.remove_tempo(t);
        s.set_tempo_unit(t, BeatUnit::QUARTER);
    }
    let mut n = 0;
    let mut tick = t0;
    while tick < t1 {
        let f = (tick - t0) as f64 / (t1 - t0) as f64;
        let g = match curve {
            Curve::Linear => f,
            Curve::Parabolic => f.powf(2f64.powf(curvature * 2.0)),
            Curve::Sigmoid => 0.5 - 0.5 * (f * std::f64::consts::PI).cos(),
        };
        s.tempo.set_tempo(tick, a + (b - a) * g).map_err(|err| bad(id, err.to_string()))?;
        n += 1;
        tick += res;
    }
    if !had_end {
        s.tempo.set_tempo(t1, after).map_err(|err| bad(id, err.to_string()))?;
    }
    Ok(json!({"events": n, "start_tick": t0, "end_tick": t1}))
}

fn tempo_stretch(e: &mut Engine, p: &Value) -> Result<Value> {
    if p.get("ticks").is_some() {
        return super::event::stretch_tempo_events(e, p);
    }
    let id = "event.tempo_stretch";
    // Here `length` is the new length of the selection, not part of the range.
    let mut range_params = p.clone();
    if let Some(m) = range_params.as_object_mut() {
        m.remove("length");
    }
    let (r, t0, t1) = selection_ticks(e, &range_params, id)?;
    let factor = match position_param(e, id, p, "length")? {
        Some(l) if l > 0 => l as f64 / r.len() as f64,
        _ => f64_or(p, "factor", f64::NAN),
    };
    if !factor.is_finite() || !(0.05..=20.0).contains(&factor) {
        return Err(bad(id, "give `factor` (0.05..20) or a new `length`"));
    }
    let s = e.session_mut();
    let after = s.tempo.tempo_at_tick(t1);
    let had_end = s.tempo.tempos().iter().any(|x| x.tick == t1);
    let mut events: Vec<(i64, f64)> = s.tempo.tempos().iter().filter(|x| x.tick > t0 && x.tick < t1).map(|x| (x.tick, x.bpm)).collect();
    events.push((t0, s.tempo.tempo_at_tick(t0)));
    for (tick, bpm) in &events {
        s.tempo.set_tempo(*tick, bpm / factor).map_err(|err| bad(id, err.to_string()))?;
    }
    if !had_end {
        s.tempo.set_tempo(t1, after).map_err(|err| bad(id, err.to_string()))?;
    }
    Ok(json!({"factor": factor, "events": events.len()}))
}

fn midi_clip_ids(e: &Engine, p: &Value) -> Vec<(TrackId, ClipId)> {
    let s = e.session();
    clip_ids_param(e, p)
        .into_iter()
        .filter_map(|id| s.find_clip(id).filter(|(_, c)| matches!(c.content, ClipContent::Midi { .. })).map(|(t, _)| (t, id)))
        .collect()
}

fn select_split(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "event.select_split_notes";
    let from = i64_or(p, "pitch_from", 0).clamp(0, 127) as u8;
    let to = i64_or(p, "pitch_to", 127).clamp(0, 127) as u8;
    let split = match str_param(p, "action") {
        None | Some("select") => false,
        Some("split") => true,
        Some(a) => return Err(bad(id, format!("unknown action `{a}`"))),
    };
    let clips = midi_clip_ids(e, p);
    if clips.is_empty() {
        return Err(bad(id, "select MIDI clips"));
    }
    let s = e.session_mut();
    let mut matched = 0;
    let mut new_tracks: std::collections::BTreeMap<u64, TrackId> = Default::default();
    for (t, cid) in clips {
        let Some(c) = s.find_clip(cid).map(|(_, c)| c.clone()) else { continue };
        let ClipContent::Midi { sequence } = &c.content else { continue };
        let (hit, rest) = soundcraft_midi::ops::split_notes(&sequence.notes, from, to);
        matched += hit.len();
        if !split || hit.is_empty() {
            continue;
        }
        if let Some(cl) = s.find_clip_mut(cid)
            && let ClipContent::Midi { sequence } = &mut cl.content
        {
            sequence.notes = rest;
        }
        let nt = match new_tracks.get(&t.0) {
            Some(x) => *x,
            None => {
                let name = s.track(t).map_or_else(|| "MIDI".to_string(), |x| format!("{} Split", x.name));
                let nt = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some(&name));
                new_tracks.insert(t.0, nt);
                nt
            }
        };
        let mut nc = c.clone();
        nc.id = s.new_clip_id();
        // Note-split copies only the matching notes, not controllers or SysEx: packets stay on the
        // source clip. (Split, trim, Merge MIDI and consolidate re-anchor packets to the new clip
        // start.)
        nc.content = ClipContent::Midi { sequence: soundcraft_midi::Sequence { notes: hit, ctrls: Vec::new(), sysex: Vec::new() } };
        crate::edit::place_clip(s, nt, nc);
    }
    Ok(json!({"matched": matched, "split": split, "tracks": new_tracks.values().collect::<Vec<_>>()}))
}

fn input_quantize_state(s: &Session) -> Value {
    json!({
        "enabled": s.edit.flag("midi.input_quantize"),
        "grid_ticks": s.edit.value("midi.input_quantize.grid_ticks", (TICKS_PER_QUARTER / 4) as f64),
        "strength": s.edit.value("midi.input_quantize.strength", 100.0),
        "swing": s.edit.value("midi.input_quantize.swing", 0.0),
    })
}

fn input_quantize(e: &mut Engine, p: &Value) -> Result<Value> {
    let s = e.session_mut();
    if let Some(on) = p.get("enabled").and_then(Value::as_bool) {
        s.edit.set_flag("midi.input_quantize", on);
    }
    if p.get("grid").is_some() {
        let g = note_ticks(p.get("grid"), TICKS_PER_QUARTER / 4);
        s.edit.values.insert("midi.input_quantize.grid_ticks".into(), g as f64);
    }
    store_value(&mut s.edit, p, "strength", "midi.input_quantize.strength", 0.0, 100.0);
    store_value(&mut s.edit, p, "swing", "midi.input_quantize.swing", 0.0, 100.0);
    Ok(input_quantize_state(s))
}

/// The stored Input Quantize settings shared by capture and its dialog.
pub fn input_quantize_options(s: &Session) -> QuantizeOptions {
    QuantizeOptions {
        grid_ticks: (s.edit.value("midi.input_quantize.grid_ticks", (TICKS_PER_QUARTER / 4) as f64) as i64).clamp(1, TICKS_PER_QUARTER * 16),
        strength: (s.edit.value("midi.input_quantize.strength", 100.0) / 100.0).clamp(0.0, 1.0) as f32,
        swing: (s.edit.value("midi.input_quantize.swing", 0.0) / 100.0).clamp(0.0, 1.0) as f32,
        ..QuantizeOptions::default()
    }
}

fn midi_target(e: &Engine, p: &Value, id: &str) -> Result<TrackId> {
    if let Some(t) = track_param(e, id, p, "track")? {
        return if e.session().track(t).is_some_and(|x| x.kind.is_midi()) {
            Ok(t)
        } else {
            Err(bad(id, "`track` is not a MIDI or instrument track"))
        };
    }
    let s = e.session();
    s.edit
        .selected_tracks
        .iter()
        .copied()
        .find(|t| s.track(*t).is_some_and(|x| x.kind.is_midi()))
        .ok_or_else(|| bad(id, "select a MIDI or instrument track"))
}

/// Return separate cursor advance and note length in musical ticks.
fn step_lengths(p: &Value) -> Result<(i64, i64)> {
    let id = "event.step_input";
    let base = note_ticks(p.get("duration"), TICKS_PER_QUARTER / 2);
    let step = if let Some(tuplet) = p.get("tuplet") {
        let member = |key| {
            tuplet
                .get(key)
                .and_then(Value::as_i64)
                .filter(|value| (1..=16).contains(value))
                .ok_or_else(|| bad(id, format!("`tuplet.{key}` must be an integer from 1 to 16")))
        };
        let notes = member("notes")?;
        let ticks = base * member("in_time_of")?;
        if ticks % notes != 0 {
            return Err(bad(id, "the tuplet step must be a whole number of ticks"));
        }
        ticks / notes
    } else {
        base
    };
    let gate = match p.get("gate_percent") {
        None => 100,
        Some(value) => {
            value.as_i64().filter(|percent| (1..=100).contains(percent)).ok_or_else(|| bad(id, "`gate_percent` must be an integer from 1 to 100"))?
        }
    };
    Ok((step, ((step * gate + 50) / 100).max(1)))
}

#[derive(serde::Deserialize)]
struct StepNote {
    pitch: u8,
    velocity: u8,
}

fn step_notes(p: &Value) -> Result<Vec<StepNote>> {
    if let Some(value) = p.get("notes") {
        let id = "event.step_input";
        let notes: Vec<StepNote> = serde_json::from_value(value.clone()).map_err(|_| bad(id, "notes must contain pitch and velocity"))?;
        if notes.is_empty() || notes.len() > 16 || notes.iter().any(|note| note.pitch > 127 || !(1..=127).contains(&note.velocity)) {
            return Err(bad(id, "supply 1–16 notes with pitches from 0 to 127 and velocities from 1 to 127"));
        }
        return Ok(notes);
    }
    let velocity = i64_or(p, "velocity", 100).clamp(1, 127) as u8;
    Ok(match p.get("pitches").and_then(Value::as_array) {
        Some(pitches) => {
            pitches.iter().filter_map(Value::as_i64).map(|pitch| StepNote { pitch: pitch.clamp(0, 127) as u8, velocity }).take(16).collect()
        }
        None => vec![StepNote { pitch: i64_or(p, "pitch", 60).clamp(0, 127) as u8, velocity }],
    })
}

fn step_input(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "event.step_input";
    let t = midi_target(e, p, id)?;
    let (step, note_length) = step_lengths(p)?;
    let rest = bool_or(p, "rest", false);
    let notes = step_notes(p)?;
    let s = e.session_mut();
    let sr = s.sample_rate;
    let at = s.edit.selection.start.max(0);
    let tick = s.tempo.samples_to_ticks(at, sr);
    let end_tick = tick.saturating_add(step);
    let end = s.tempo.tick_to_samples(end_tick, sr);
    // Continue the clip under (or ending at) the insertion point, else start a new one.
    let host = s.track(t).and_then(|tr| {
        let mut midi = tr.clips().iter().filter(|c| matches!(c.content, ClipContent::Midi { .. }));
        // A clip starting at `at` wins over one that merely ends there.
        midi.clone().find(|c| c.range().contains(at)).or_else(|| midi.find(|c| c.end() == at)).map(|c| c.id)
    });
    let host = match host {
        Some(h) => h,
        None => {
            let cid = s.new_clip_id();
            let name = s.track(t).map(|x| x.name.clone()).unwrap_or_default();
            crate::edit::place_clip(s, t, Clip::midi(cid, name, at, (end - at).max(1), soundcraft_midi::Sequence::default()));
            cid
        }
    };
    let next_start = s.track(t).and_then(|tr| tr.clips().iter().filter(|c| c.start > at && c.id != host).map(|c| c.start).min());
    let tempo = s.tempo.clone();
    let mut added = 0;
    if let Some(c) = s.find_clip_mut(host) {
        let base = tempo.samples_to_ticks(c.start, sr);
        if let ClipContent::Midi { sequence } = &mut c.content {
            if !rest {
                for note in &notes {
                    sequence.notes.push(Note {
                        pitch: note.pitch,
                        velocity: note.velocity,
                        release_velocity: 64,
                        muted: false,
                        channel: 0,
                        start: tick - base,
                        length: note_length,
                    });
                    added += 1;
                }
            }
            sequence.sort();
        }
        if end > c.end() {
            c.trim_end_to(end.min(next_start.unwrap_or(Samples::MAX)));
        }
    }
    if bool_or(p, "advance", true) {
        s.edit.selection = Range::point(end);
    }
    Ok(json!({"clip": host, "notes": added, "next": end}))
}

fn performance(e: &mut Engine, p: &Value, flatten: bool) -> Result<Value> {
    const TIMING: u8 = 1 << 0;
    const PITCH: u8 = 1 << 1;
    const DURATION: u8 = 1 << 2;
    const VELOCITY: u8 = 1 << 3;
    const CHANNEL: u8 = 1 << 4;
    const MUTE: u8 = 1 << 5;
    const CONTROLLERS: u8 = 1 << 6;
    const ALL: u8 = TIMING | PITCH | DURATION | VELOCITY | CHANNEL | MUTE | CONTROLLERS;
    let attributes = match p.get("attributes") {
        None => ALL,
        Some(value) => {
            let names = value.as_array().ok_or_else(|| bad("event.restore_performance", "`attributes` must be an array"))?;
            let mut flags = 0;
            for name in names {
                flags |= match name.as_str() {
                    Some("timing") => TIMING,
                    Some("pitch") => PITCH,
                    Some("duration") => DURATION,
                    Some("velocity") => VELOCITY,
                    Some("channel") => CHANNEL,
                    Some("mute") => MUTE,
                    Some("controllers") => CONTROLLERS,
                    _ => return Err(bad("event.restore_performance", "choose timing, pitch, duration, velocity, channel, mute or controllers")),
                };
            }
            if flags == 0 {
                return Err(bad("event.restore_performance", "choose at least one performance attribute"));
            }
            flags
        }
    };
    let clips = midi_clip_ids(e, p);
    let s = e.session_mut();
    let mut n = 0;
    for (_, cid) in clips {
        if flatten {
            if let Some(ClipContent::Midi { sequence }) = s.find_clip(cid).map(|(_, c)| c.content.clone()) {
                s.midi_originals.insert(cid.0, sequence);
                n += 1;
            }
        } else if let Some(orig) = s.midi_originals.get(&cid.0).cloned()
            && let Some(c) = s.find_clip_mut(cid)
            && let ClipContent::Midi { sequence } = &mut c.content
        {
            if sequence.notes.len() != orig.notes.len() {
                return Err(bad(
                    "event.restore_performance",
                    "the edited clip has a different number of notes; restore performance needs matching notes",
                ));
            }
            let before = sequence.clone();
            for (note, original) in sequence.notes.iter_mut().zip(&orig.notes) {
                if attributes & TIMING != 0 {
                    note.start = original.start;
                }
                if attributes & PITCH != 0 {
                    note.pitch = original.pitch;
                }
                if attributes & DURATION != 0 {
                    note.length = original.length;
                }
                if attributes & VELOCITY != 0 {
                    note.velocity = original.velocity;
                    note.release_velocity = original.release_velocity;
                }
                if attributes & CHANNEL != 0 {
                    note.channel = original.channel;
                }
                if attributes & MUTE != 0 {
                    note.muted = original.muted;
                }
            }
            if attributes & CONTROLLERS != 0 {
                sequence.ctrls.clone_from(&orig.ctrls);
                sequence.sysex.clone_from(&orig.sysex);
            }
            sequence.sort();
            if *sequence != before {
                n += 1;
            }
        }
    }
    Ok(json!({"clips": n}))
}

fn midi_offsets(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "event.midi_track_offsets";
    let t = track_param(e, id, p, "track")?;
    let off = position_param(e, id, p, "offset")?;
    let s = e.session_mut();
    if let (Some(t), Some(o)) = (t, off) {
        let lim = s.sample_rate.samples(10.0);
        s.edit.values.insert(format!("midi.offset.{}", t.0), o.clamp(-lim, lim) as f64);
    }
    let all: Vec<Value> = s
        .tracks
        .iter()
        .filter(|tr| tr.kind.is_midi())
        .map(|tr| json!({"track": tr.id, "name": tr.name, "offset": s.edit.value(&format!("midi.offset.{}", tr.id.0), 0.0)}))
        .collect();
    Ok(json!({"offsets": all}))
}

fn midi_rtp(e: &mut Engine, p: &Value) -> Result<Value> {
    let tracks = tracks_param(e, "event.midi_rtp", p)?;
    let clear = bool_or(p, "clear", false);
    let ticks = p.get("delay").and_then(Value::as_f64).filter(|value| value.is_finite());
    let ms = p
        .get("delay_ms")
        .map(|value| value.as_f64().filter(|value| value.is_finite()).ok_or_else(|| bad("event.midi_rtp", "`delay_ms` must be a finite number")))
        .transpose()?;
    if !clear && ticks.is_some() && ms.is_some() {
        return Err(bad("event.midi_rtp", "choose either tick delay or millisecond delay"));
    }
    let s = e.session_mut();
    for t in &tracks {
        if clear {
            let pre = format!("rtp.{}.", t.0);
            s.edit.values.retain(|k, _| !k.starts_with(&pre));
            continue;
        }
        store_value(&mut s.edit, p, "velocity", &track_key("rtp", *t, "velocity"), -127.0, 127.0);
        store_value(&mut s.edit, p, "transpose", &track_key("rtp", *t, "transpose"), -127.0, 127.0);
        store_value(&mut s.edit, p, "duration", &track_key("rtp", *t, "duration"), 1.0, 1000.0);
        if let Some(enabled) = p.get("quantize").and_then(Value::as_bool) {
            s.edit.values.insert(track_key("rtp", *t, "quantize"), f64::from(u8::from(enabled)));
        }
        if let Some(grid) = p.get("quantize_grid") {
            let ticks = note_ticks(Some(grid), TICKS_PER_QUARTER / 4).min(TICKS_PER_QUARTER * 16);
            s.edit.values.insert(track_key("rtp", *t, "quantize_grid_ticks"), ticks as f64);
        }
        if let Some(ms) = ms {
            let limit = soundcraft_mix::MIDI_RTP_MAX_DELAY_MS;
            s.edit.values.remove(&track_key("rtp", *t, "delay"));
            s.edit.values.insert(track_key("rtp", *t, "delay_ms"), ms.clamp(-limit, limit));
        } else if let Some(ticks) = ticks {
            s.edit.values.remove(&track_key("rtp", *t, "delay_ms"));
            s.edit.values.insert(track_key("rtp", *t, "delay"), ticks.clamp(-1e7, 1e7));
        }
    }
    Ok(json!({"rtp": values_with_prefix(&s.edit, "rtp.")}))
}

fn midi_clip_rtp(e: &mut Engine, p: &Value) -> Result<Value> {
    use soundcraft_mix::MIDI_CLIP_RTP_PREFIX;

    let command = "event.midi_clip_rtp";
    let session = e.session();
    let clips: Vec<_> = super::clip_ids_param(e, p)
        .into_iter()
        .filter(|&id| session.find_clip(id).is_some_and(|(_, clip)| matches!(clip.content, ClipContent::Midi { .. })))
        .collect();
    if clips.is_empty() {
        return Err(bad(command, "select at least one MIDI clip"));
    }
    let clear = bool_or(p, "clear", false);
    for clip in &clips {
        let prefix = format!("{MIDI_CLIP_RTP_PREFIX}{}.", clip.0);
        if clear {
            if e.session().edit.values.range(prefix.clone()..).next().is_some_and(|(key, _)| key.starts_with(&prefix)) {
                e.session_mut().edit.values.retain(|key, _| !key.starts_with(&prefix));
            }
            continue;
        }
        for (name, min, max) in [("velocity", -127.0, 127.0), ("transpose", -127.0, 127.0), ("duration", 1.0, 1000.0)] {
            if let Some(value) = p.get(name).and_then(Value::as_f64).filter(|value| value.is_finite()) {
                let key = format!("{prefix}{name}");
                let value = value.clamp(min, max);
                if e.session().edit.values.get(&key).copied() != Some(value) {
                    e.session_mut().edit.values.insert(key, value);
                }
            }
        }
    }
    Ok(json!({"clips": clips}))
}

const NOTE_NAMES: [&str; 12] = ["C", "C#", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B"];
const CHORDS: [(&str, &[usize]); 12] = [
    ("", &[0, 4, 7]),
    ("m", &[0, 3, 7]),
    ("dim", &[0, 3, 6]),
    ("aug", &[0, 4, 8]),
    ("sus2", &[0, 2, 7]),
    ("sus4", &[0, 5, 7]),
    ("7", &[0, 4, 7, 10]),
    ("maj7", &[0, 4, 7, 11]),
    ("m7", &[0, 3, 7, 10]),
    ("m7b5", &[0, 3, 6, 10]),
    ("6", &[0, 4, 7, 9]),
    ("m6", &[0, 3, 7, 9]),
];

/// Name the chord formed by duration-weighted pitch classes (`bass` = lowest pitch class).
pub fn chord_name(weights: &[f64; 12], bass: usize) -> Option<String> {
    let present = weights.iter().filter(|w| **w > 0.0).count();
    if present < 3 {
        return None;
    }
    let total: f64 = weights.iter().sum();
    let maxw = weights.iter().copied().fold(0.0, f64::max);
    let mut best: Option<(f64, usize, &str)> = None;
    for root in 0..12 {
        for (suffix, tones) in CHORDS {
            let w = |i: usize| weights.get((root + i) % 12).copied().unwrap_or(0.0);
            let inside: f64 = tones.iter().map(|i| w(*i)).sum();
            let missing = tones.iter().filter(|i| w(**i) <= 0.0).count() as f64;
            let mut score = inside - (total - inside) - missing * 0.6 * maxw - tones.len() as f64 * 0.01 * maxw;
            if root == bass {
                score += 0.1 * maxw;
            }
            if best.is_none_or(|(b, _, _)| score > b) {
                best = Some((score, root, suffix));
            }
        }
    }
    let (_, root, suffix) = best?;
    let mut name = format!("{}{suffix}", NOTE_NAMES.get(root).copied().unwrap_or("C"));
    if bass != root {
        name.push('/');
        name.push_str(NOTE_NAMES.get(bass % 12).copied().unwrap_or("C"));
    }
    Some(name)
}

/// Name only exact matches to a common chord shape, ignoring doubled octaves.
pub fn held_chord_name(held: u128, flats: bool) -> Option<String> {
    let bass = held.trailing_zeros() as u8 % 12;
    let mut classes = 0u16;
    for pitch in 0..128u8 {
        if (held & (1u128 << pitch)) != 0 {
            classes |= 1 << (pitch % 12);
        }
    }
    if classes.count_ones() < 3 {
        return None;
    }
    // Prefer a shape rooted on the bass when two interpretations use the same pitch set.
    for offset in 0..12u8 {
        let root = (bass + offset) % 12;
        for (suffix, tones) in CHORDS {
            let shape = tones.iter().fold(0u16, |shape, tone| shape | 1 << ((usize::from(root) + tone) % 12));
            if shape == classes {
                let mut name = format!("{}{suffix}", soundcraft_midi::pitch_class_name(root, flats));
                if bass != root {
                    name.push('/');
                    name.push_str(soundcraft_midi::pitch_class_name(bass, flats));
                }
                return Some(name);
            }
        }
    }
    None
}

/// The most bars Extract Chords looks at (55 hours of 4/4 at 120 BPM), and notes sounding in them.
const MAX_CHORD_BARS: usize = 100_000;
const MAX_CHORD_NOTES: usize = 10_000_000;

/// Absolute `(start, end, pitch)` tick notes from every MIDI clip on `tracks`, cut to their clip
/// and sorted by start.
fn midi_tick_notes(s: &Session, tracks: &[TrackId]) -> Vec<(i64, i64, u8)> {
    let mut notes: Vec<(i64, i64, u8)> = Vec::new();
    for t in tracks {
        for c in s.track(*t).map(|tr| tr.clips()).unwrap_or(&[]) {
            let ClipContent::Midi { sequence } = &c.content else { continue };
            let base = s.tempo.samples_to_ticks(c.start, s.sample_rate);
            let end = s.tempo.samples_to_ticks(c.end(), s.sample_rate);
            for n in &sequence.notes {
                let a = base.saturating_add(n.start);
                let b = base.saturating_add(n.end()).min(end);
                if b > a {
                    notes.push((a, b, n.pitch));
                }
            }
        }
    }
    notes.sort_unstable_by_key(|n| n.0);
    notes
}

/// Duration-weighted pitch classes of the notes sounding in `a..b`, and the lowest pitch among them.
fn pitch_class_weights(sounding: &[(i64, i64, u8)], a: i64, b: i64) -> ([f64; 12], Option<u8>) {
    let mut w = [0.0f64; 12];
    let mut bass: Option<u8> = None;
    for (na, nb, pitch) in sounding {
        let ov = (*nb).min(b) - (*na).max(a);
        if ov > 0 {
            if let Some(x) = w.get_mut(usize::from(*pitch) % 12) {
                *x += ov as f64;
            }
            bass = Some(bass.map_or(*pitch, |bp| bp.min(*pitch)));
        }
    }
    (w, bass)
}

fn extract_chords(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "event.extract_chords";
    let (_, t0, t1) = selection_ticks(e, p, id)?;
    let s = e.session();
    let picked = tracks_param(e, id, p)?;
    let mut tracks: Vec<TrackId> = picked.into_iter().filter(|t| s.track(*t).is_some_and(|x| x.kind.is_midi())).collect();
    if tracks.is_empty() {
        tracks = s.tracks.iter().filter(|t| t.kind.is_midi()).map(|t| t.id).collect();
    }
    // Absolute (tick) notes from every MIDI clip on those tracks, cut to their clip.
    let notes = midi_tick_notes(s, &tracks);
    let mut bar = s.tempo.bar_beat_at_tick(t0).bar;
    let mut sounding: Vec<(i64, i64, u8)> = Vec::new();
    let (mut next, mut bars, mut heard) = (0, 0, 0);
    let mut chords: Vec<Value> = Vec::new();
    let mut marks: Vec<(Samples, String)> = Vec::new();
    let mut last = String::new();
    while chords.len() < 2000 && bars < MAX_CHORD_BARS && heard < MAX_CHORD_NOTES {
        let a = s.tempo.bar_start_tick(bar).max(t0);
        let b = s.tempo.bar_start_tick(bar + 1).min(t1);
        if a >= t1 {
            break;
        }
        while let Some(&n) = notes.get(next).filter(|n| n.0 < b) {
            sounding.push(n);
            next += 1;
        }
        sounding.retain(|n| n.1 > a);
        if sounding.is_empty() {
            match notes.get(next) {
                Some(n) => bar = (bar + 1).max(s.tempo.bar_beat_at_tick(n.0).bar),
                None => break,
            }
            continue;
        }
        bars += 1;
        heard += sounding.len();
        let (w, bass) = pitch_class_weights(&sounding, a, b);
        if let Some(name) = bass.and_then(|bp| chord_name(&w, usize::from(bp) % 12)) {
            let at = s.tempo.tick_to_samples(a, s.sample_rate);
            chords.push(json!({"bar": bar, "chord": name, "at": at}));
            if name != last {
                marks.push((at, name.clone()));
                last = name;
            }
        }
        bar += 1;
    }
    let s = e.session_mut();
    for (at, name) in &marks {
        let mid = s.add_marker(name, MarkerKind::Marker, *at, *at);
        if let Some(m) = s.markers.iter_mut().find(|m| m.id == mid) {
            m.ruler = 2;
        }
    }
    Ok(json!({"chords": chords, "markers": marks.len()}))
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MidiChordTrigger {
    #[default]
    FirstNote,
    LoudestNote,
}

impl MidiChordTrigger {
    pub const ALL: [Self; 2] = [Self::FirstNote, Self::LoudestNote];

    pub fn label(self) -> &'static str {
        match self {
            Self::FirstNote => "First Note",
            Self::LoudestNote => "Loudest Note",
        }
    }
}

fn midi_trigger_attacks(s: &Session, track: &Track, range: Range, out: &mut Vec<(Samples, u8)>) {
    let sr = s.sample_rate;
    for clip in track.clips().iter().filter(|clip| !clip.muted && clip.range().overlaps(&range)) {
        let ClipContent::Midi { sequence } = &clip.content else { continue };
        let base = s.tempo.samples_to_ticks(clip.start, sr);
        for note in sequence.notes.iter().filter(|note| note.start >= 0) {
            let at = s.tempo.tick_to_samples(base.saturating_add(note.start), sr);
            if range.contains(at) && clip.range().contains(at) {
                out.push((at, note.velocity));
            }
        }
    }
}

fn midi_chord_triggers(mut attacks: Vec<(Samples, u8)>, min_gap: Samples, mode: MidiChordTrigger) -> Vec<Samples> {
    attacks.sort_unstable_by_key(|&(at, _)| at);
    let mut beats = Vec::new();
    let mut group: Option<(Samples, Samples, u8)> = None;
    for (at, velocity) in attacks {
        match &mut group {
            // Anchor the chord window to its first attack. The chosen trigger can move later
            // without pulling the next chord into the same group.
            Some((first, trigger, loudest)) if at.saturating_sub(*first) < min_gap => {
                if mode == MidiChordTrigger::LoudestNote && velocity > *loudest {
                    *trigger = at;
                    *loudest = velocity;
                }
            }
            _ => {
                if let Some((_, trigger, _)) = group.replace((at, at, velocity)) {
                    beats.push(trigger);
                }
            }
        }
    }
    if let Some((_, trigger, _)) = group {
        beats.push(trigger);
    }
    beats
}

fn beat_detective(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "event.beat_detective";
    let tracks = tracks_required(e, id, p)?;
    let r = range_param(e, id, p)?;
    if r.is_empty() {
        return Err(bad(id, "select a range to analyse"));
    }
    if r.len() > e.session().sample_rate.samples(20.0 * 60.0) {
        return Err(bad(id, "analyse at most 20 minutes at a time"));
    }
    let sens = f32_or(p, "sensitivity", 0.5).clamp(0.0, 1.0);
    let s = e.session();
    let sr = s.sample_rate;
    let chord_trigger = match p.get("midi_chord_trigger") {
        None => MidiChordTrigger::default(),
        Some(value) => serde_json::from_value(value.clone()).map_err(|_| bad(id, "midi_chord_trigger must be first_note or loudest_note"))?,
    };
    let source_meter = source_meter::SourceMeter::parse(p)?;
    let padding = trigger_separation::padding(p, s)?;
    let band = match p.get("frequency_band") {
        None => crate::io::TransientBand::default(),
        Some(value) => serde_json::from_value(value.clone()).map_err(|_| bad(id, "frequency_band must be full, low or high"))?,
    };
    let mut hits: Vec<Samples> = Vec::new();
    let mut midi = Vec::new();
    for track in tracks.iter().filter_map(|&track| s.track(track)) {
        if track.kind.is_midi() {
            midi_trigger_attacks(s, track, r, &mut midi);
        } else if track.kind.has_playlist() {
            hits.extend(crate::io::transients_in_band(s, track.id, r, sens, band));
        }
    }
    hits.sort_unstable();
    let min_gap = sr.samples(0.03);
    let mut beats: Vec<Samples> = Vec::new();
    for h in hits {
        if beats.last().is_none_or(|l| h - l >= min_gap) {
            beats.push(h);
        }
    }
    beats.extend(midi_chord_triggers(midi, min_gap, chord_trigger));
    beats.sort_unstable();
    beats.dedup();
    let mut iois: Vec<f64> = beats.windows(2).filter_map(|w| Some((w.get(1)? - w.first()?) as f64)).filter(|d| *d > 0.0).collect();
    iois.sort_by(f64::total_cmp);
    let bpm = iois.get(iois.len() / 2).map(|d| {
        let mut b = 60.0 * sr.as_f64() / d;
        let mut guard = 0;
        while b < 70.0 && guard < 16 {
            b *= 2.0;
            guard += 1;
        }
        while b >= 180.0 && guard < 32 {
            b /= 2.0;
            guard += 1;
        }
        (b * 100.0).round() / 100.0
    });
    let separate = bool_or(p, "separate", false);
    let set_tempo = bool_or(p, "set_tempo", false);
    let separated = if separate && !beats.is_empty() { trigger_separation::separate(e.session_mut(), &tracks, r, &beats, padding) } else { 0 };
    if set_tempo && let Some(b) = bpm {
        let s = e.session_mut();
        let tick = s.tempo.samples_to_ticks(r.start, sr);
        s.tempo.set_tempo(tick, b).map_err(|err| bad(id, err.to_string()))?;
    }
    let shown: Vec<Samples> = beats.iter().take(2000).copied().collect();
    let mut result = json!({"beats": shown, "count": beats.len(), "bpm": bpm, "separated": separated});
    if let Some(meter) = source_meter {
        result["source_meter"] = meter.describe(r, sr, &shown);
    }
    Ok(result)
}

fn identify_beat(e: &mut Engine, p: &Value) -> Result<Value> {
    if p.get("bar").is_some() {
        return super::beat_anchors::add(e, p);
    }
    let id = "event.identify_beat";
    if ["track", "tracks", "clip", "clips", "sources", "start", "end", "at"].iter().all(|key| p.get(key).is_none()) {
        has_range(e).map_err(|err| crate::EngineError::Disabled(id.into(), err))?;
    }
    let (r, t0, _) = selection_ticks(e, p, id)?;
    let s = e.session();
    let m = s.tempo.meter_at_tick(t0);
    let bars = f64_or(p, "bars", 1.0).max(0.0);
    let beats = f64_or(p, "beats", 0.0).max(0.0);
    let total_beats = bars * f64::from(m.numerator.max(1)) + beats;
    if total_beats <= 0.0 {
        return Err(bad(id, "`bars`/`beats` must describe a positive length"));
    }
    let quarters = total_beats * 4.0 / f64::from(m.denominator.max(1));
    let secs = s.sample_rate.seconds(r.len());
    let bpm = quarters * 60.0 / secs;
    let s = e.session_mut();
    s.tempo.set_tempo(t0, bpm).map_err(|err| bad(id, err.to_string()))?;
    Ok(json!({"bpm": bpm, "tick": t0}))
}

fn retro_record(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "event.retrospective_record";
    let Some(list) = p.get("notes").and_then(Value::as_array).filter(|a| !a.is_empty()) else {
        return Ok(json!({"recorded": 0}));
    };
    let t = midi_target(e, p, id)?;
    let s = e.session();
    let sr = s.sample_rate;
    // Latest start tick whose longest note still ends within MAX_POSITION.
    let max_tick = s.tempo.samples_to_ticks(MAX_POSITION, sr).saturating_sub(TICKS_PER_QUARTER * 1024).max(0);
    let mut raw: Vec<(i64, Note)> = Vec::new();
    for v in list.iter().take(100_000) {
        let tick = match (v.get("start_ticks").and_then(Value::as_i64), v.get("start")) {
            (Some(tk), _) => tk.max(0),
            (None, Some(_)) => s.tempo.samples_to_ticks(position_param(e, id, v, "start")?.unwrap_or(0).max(0), sr),
            _ => return Err(bad(id, "each note needs `start` or `start_ticks`")),
        }
        .min(max_tick);
        let note = Note {
            pitch: i64_or(v, "pitch", 60).clamp(0, 127) as u8,
            velocity: i64_or(v, "velocity", 100).clamp(1, 127) as u8,
            release_velocity: 64,
            muted: false,
            channel: i64_or(v, "channel", 0).clamp(0, 15) as u8,
            start: 0,
            length: i64_or(v, "length_ticks", TICKS_PER_QUARTER / 4).clamp(1, TICKS_PER_QUARTER * 1024),
        };
        raw.push((tick, note));
    }
    let first = raw.iter().map(|x| x.0).min().unwrap_or(0);
    // Start the clip on the bar line so the quantize grid lines up with the music.
    let clip_tick = s.tempo.bar_start_tick(s.tempo.bar_beat_at_tick(first).bar).min(first).max(0);
    let end_tick = raw.iter().map(|(tk, n)| tk.saturating_add(n.length)).max().unwrap_or_else(|| first.saturating_add(1));
    let mut seq = soundcraft_midi::Sequence::default();
    for (tk, mut n) in raw {
        n.start = tk - clip_tick;
        seq.notes.push(n);
    }
    seq.sort();
    let performance = seq.clone();
    let quantized = s.edit.flag("midi.input_quantize");
    if quantized {
        soundcraft_midi::ops::quantize(&mut seq.notes, &input_quantize_options(s));
        seq.sort();
    }
    let start = s.tempo.tick_to_samples(clip_tick, sr);
    let end = s.tempo.tick_to_samples(end_tick, sr).min(MAX_POSITION);
    let n = seq.notes.len();
    let s = e.session_mut();
    let cid = s.new_clip_id();
    let name = s.track(t).map(|x| x.name.clone()).unwrap_or_default();
    crate::edit::place_clip(s, t, Clip::midi(cid, name, start, (end - start).max(1), seq));
    s.midi_originals.insert(cid.0, performance);
    Ok(json!({"recorded": n, "clip": cid, "quantized": quantized}))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn midi_engine() -> (Engine, TrackId) {
        let mut e = Engine::default();
        e.execute("track.new", &json!({"kind": "midi"})).unwrap();
        let t = e.session().tracks[0].id;
        (e, t)
    }

    #[test]
    fn chord_names() {
        let mut w = [0.0; 12];
        for pc in [0, 4, 7] {
            w[pc] = 1.0;
        }
        assert_eq!(chord_name(&w, 0).as_deref(), Some("C"));
        let mut w = [0.0; 12];
        for pc in [9, 0, 4] {
            w[pc] = 1.0;
        }
        assert_eq!(chord_name(&w, 9).as_deref(), Some("Am"));
        let mut w = [0.0; 12];
        for pc in [7, 11, 2, 5] {
            w[pc] = 1.0;
        }
        assert_eq!(chord_name(&w, 7).as_deref(), Some("G7"));
        assert_eq!(chord_name(&[0.0; 12], 0), None);
    }

    #[test]
    fn retro_record_quantizes_and_restores() {
        let (mut e, t) = midi_engine();
        e.execute("event.input_quantize", &json!({"enabled": true, "grid": "1/4"})).unwrap();
        let r = e
            .execute(
                "event.retrospective_record",
                &json!({"track": t.0, "notes": [{"pitch": 60, "start_ticks": 1010}, {"pitch": 64, "start_ticks": 1930}]}),
            )
            .unwrap();
        assert_eq!(r["recorded"], 2);
        let cid = ClipId(r["clip"].as_u64().unwrap());
        let notes = |e: &Engine| match &e.session().find_clip(cid).unwrap().1.content {
            ClipContent::Midi { sequence } => sequence.notes.iter().map(|n| n.start).collect::<Vec<_>>(),
            _ => vec![],
        };
        assert_eq!(notes(&e), vec![960, 1920]);
        e.execute("edit.select", &json!({"clips": [cid.0]})).unwrap();
        e.execute("event.restore_performance", &json!({})).unwrap();
        assert_eq!(notes(&e), vec![1010, 1930]);
        assert_eq!(e.execute("event.retrospective_record", &json!({})).unwrap()["recorded"], 0);
    }

    #[test]
    fn restore_performance_can_limit_itself_to_chosen_attributes() {
        let (mut e, t) = midi_engine();
        let recorded = e
            .execute(
                "event.retrospective_record",
                &json!({"track": t.0, "notes": [
                    {"pitch": 60, "start_ticks": 1000, "velocity": 80},
                    {"pitch": 64, "start_ticks": 2000, "velocity": 90}
                ]}),
            )
            .unwrap();
        let clip = recorded["clip"].as_u64().unwrap();
        e.execute("edit.select", &json!({"clips": [clip]})).unwrap();
        e.execute("event.flatten_performance", &json!({})).unwrap();
        e.execute("event.transpose", &json!({"semitones": 2})).unwrap();
        e.execute("event.quantize", &json!({"grid": "1/4"})).unwrap();
        e.execute("event.change_velocity", &json!({"add": 10})).unwrap();
        let notes = |e: &Engine| match &e.session().find_clip(ClipId(clip)).unwrap().1.content {
            ClipContent::Midi { sequence } => sequence.notes.iter().map(|note| (note.pitch, note.start, note.velocity)).collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        assert_eq!(notes(&e), [(62, 960, 90), (66, 1920, 100)]);

        assert_eq!(e.execute("event.restore_performance", &json!({"attributes": ["pitch"]})).unwrap()["clips"], 1);
        assert_eq!(notes(&e), [(60, 960, 90), (64, 1920, 100)], "only pitch is restored");
        e.execute("event.restore_performance", &json!({"attributes": ["timing", "velocity"]})).unwrap();
        assert_eq!(notes(&e), [(60, 1000, 80), (64, 2000, 90)], "the remaining chosen attributes are restored");
        assert!(e.execute("event.restore_performance", &json!({"attributes": ["sideways"]})).is_err());
        assert!(e.execute("event.restore_performance", &json!({"attributes": []})).is_err());
    }

    #[test]
    fn flatten_then_restore() {
        let (mut e, t) = midi_engine();
        let r = e.execute("event.retrospective_record", &json!({"track": t.0, "notes": [{"pitch": 60, "start_ticks": 100}]})).unwrap();
        let cid = r["clip"].as_u64().unwrap();
        e.execute("edit.select", &json!({"clips": [cid]})).unwrap();
        e.execute("event.transpose", &json!({"semitones": 5})).unwrap();
        e.execute("event.flatten_performance", &json!({})).unwrap();
        e.execute("event.transpose", &json!({"semitones": 5})).unwrap();
        e.execute("event.restore_performance", &json!({})).unwrap();
        match &e.session().find_clip(ClipId(cid)).unwrap().1.content {
            ClipContent::Midi { sequence } => assert_eq!(sequence.notes[0].pitch, 65),
            _ => panic!(),
        }
    }

    #[test]
    fn step_input_appends_and_advances() {
        let (mut e, t) = midi_engine();
        e.execute("edit.select", &json!({"tracks": [t.0], "start": 0})).unwrap();
        e.execute("event.step_input", &json!({"pitch": 60, "duration": "1/4"})).unwrap();
        e.execute("event.step_input", &json!({"pitches": [64, 67], "duration": "1/4"})).unwrap();
        e.execute("event.step_input", &json!({"rest": true, "duration": "1/4"})).unwrap();
        let tr = e.session().track(t).unwrap();
        assert_eq!(tr.clips().len(), 1);
        let c = &tr.clips()[0];
        assert_eq!(c.length, 3 * 24_000);
        match &c.content {
            ClipContent::Midi { sequence } => assert_eq!(sequence.notes.iter().map(|n| n.start).collect::<Vec<_>>(), vec![0, 960, 960]),
            _ => panic!(),
        }
        assert_eq!(e.session().edit.selection.start, 3 * 24_000);
    }

    #[test]
    fn step_input_at_clip_boundary_uses_next_clip() {
        let (mut e, t) = midi_engine();
        let sr = 48_000;
        e.execute("midi.new_clip", &json!({"track": t.0, "start": 0, "end": sr})).unwrap();
        let second = e.execute("midi.new_clip", &json!({"track": t.0, "start": sr, "end": 2 * sr})).unwrap()["clip"].as_u64().unwrap();
        e.execute("edit.select", &json!({"tracks": [t.0], "start": sr})).unwrap();
        let r = e.execute("event.step_input", &json!({"track": t.0, "pitch": 60, "duration": "1/4"})).unwrap();
        assert_eq!(r["clip"].as_u64(), Some(second));
        let mut ranges: Vec<(i64, i64)> = e.session().track(t).unwrap().clips().iter().map(|c| (c.start, c.end())).collect();
        ranges.sort();
        assert_eq!(ranges, vec![(0, sr), (sr, 2 * sr)]);
        let c = e.session().find_clip(soundcraft_model::ClipId(second)).map(|(_, c)| c.clone()).unwrap();
        match &c.content {
            ClipContent::Midi { sequence } => assert_eq!(sequence.notes.iter().map(|n| n.start).collect::<Vec<_>>(), vec![0]),
            _ => panic!(),
        }
    }

    /// For `event.tempo_stretch`, `length` is the new length of the selection, so the selection stays the range.
    #[test]
    fn tempo_stretch_length_keeps_selection_range() {
        let mut e = Engine::default();
        e.session_mut().edit.selection = Range::new(0, 96_000);
        e.execute("event.tempo_stretch", &json!({"length": 192_000})).unwrap();
        assert_eq!(e.session().tempo.tempo_at_tick(0), 60.0);
    }

    #[test]
    fn tempo_curves() {
        let mut e = Engine::default();
        e.execute("track.new", &json!({})).unwrap();
        e.execute("event.tempo_linear", &json!({"start": 0, "end": 96_000, "start_bpm": 120.0, "end_bpm": 160.0, "resolution": "1/4"})).unwrap();
        let tempos = e.session().tempo.tempos().to_vec();
        assert_eq!(tempos.first().unwrap().bpm, 120.0);
        assert!(tempos.windows(2).all(|w| w[1].bpm >= w[0].bpm || w[1].tick >= 3840));
        assert_eq!(e.session().tempo.tempo_at_tick(3840), 120.0, "tempo after the selection is kept");
        assert_eq!(tempos.len(), 5);
        let mut e = Engine::default();
        e.execute("event.tempo_stretch", &json!({"start": 0, "end": 96_000, "factor": 2.0})).unwrap();
        assert_eq!(e.session().tempo.tempo_at_tick(0), 60.0);
        assert_eq!(e.session().tempo.tick_to_samples(3840, soundcraft_time::SampleRate::HZ_48000), 192_000);
    }

    #[test]
    fn identify_beat_sets_tempo() {
        let mut e = Engine::default();
        e.execute("event.identify_beat", &json!({"start": 0, "end": 96_000, "bars": 1})).unwrap();
        assert!((e.session().tempo.tempo_at_tick(0) - 120.0).abs() < 1e-9);
        e.execute("event.identify_beat", &json!({"start": 0, "end": 192_000, "bars": 1})).unwrap();
        assert!((e.session().tempo.tempo_at_tick(0) - 60.0).abs() < 1e-9);
    }

    #[test]
    fn split_notes_to_new_track() {
        let (mut e, t) = midi_engine();
        let r = e
            .execute(
                "event.retrospective_record",
                &json!({"track": t.0, "notes": [{"pitch": 36, "start_ticks": 0}, {"pitch": 72, "start_ticks": 0}]}),
            )
            .unwrap();
        let cid = r["clip"].as_u64().unwrap();
        e.execute("edit.select", &json!({"clips": [cid]})).unwrap();
        let r = e.execute("event.select_split_notes", &json!({"pitch_from": 60, "pitch_to": 127, "action": "split"})).unwrap();
        assert_eq!(r["matched"], 1);
        assert_eq!(e.session().tracks.len(), 2);
        let nt = e.session().tracks.iter().find(|x| x.id != t).unwrap();
        match &nt.clips()[0].content {
            ClipContent::Midi { sequence } => assert_eq!(sequence.notes[0].pitch, 72),
            _ => panic!(),
        }
    }

    /// Note-split copies only the notes in the pitch range. SysEx already on the clip stays there;
    /// the new clip's sysex list is empty.
    #[test]
    fn note_split_leaves_sysex_on_the_source_clip() {
        let (mut e, t) = midi_engine();
        let r = e
            .execute(
                "event.retrospective_record",
                &json!({"track": t.0, "notes": [{"pitch": 36, "start_ticks": 0}, {"pitch": 72, "start_ticks": 0}]}),
            )
            .unwrap();
        let cid = r["clip"].as_u64().unwrap();
        let packet = soundcraft_midi::SysExEvent { tick: 0, status: 0xF0, data: vec![0x43, 0x10, 0x4C, 0x00, 0x00, 0x7E, 0x00, 0xF7] };
        if let Some(c) = e.session_mut().find_clip_mut(ClipId(cid))
            && let ClipContent::Midi { sequence } = &mut c.content
        {
            sequence.sysex.push(packet.clone());
        }
        e.execute("edit.select", &json!({"clips": [cid]})).unwrap();
        e.execute("event.select_split_notes", &json!({"pitch_from": 60, "pitch_to": 127, "action": "split"})).unwrap();
        let source = e.session().find_clip(ClipId(cid)).map(|(_, c)| c.clone()).unwrap();
        match &source.content {
            ClipContent::Midi { sequence } => {
                assert_eq!(sequence.notes.iter().map(|n| n.pitch).collect::<Vec<_>>(), vec![36]);
                assert_eq!(sequence.sysex, vec![packet]);
            }
            _ => panic!(),
        }
        let nt = e.session().tracks.iter().find(|x| x.id != t).unwrap();
        match &nt.clips()[0].content {
            ClipContent::Midi { sequence } => {
                assert_eq!(sequence.notes[0].pitch, 72);
                assert!(sequence.sysex.is_empty());
            }
            _ => panic!(),
        }
    }

    #[test]
    fn chords_from_demo_become_markers() {
        let mut e = crate::demo::demo_engine();
        let keys = e.session().track_by_name("Keys").unwrap().clone();
        let c = keys.clips()[0].clone();
        let before = e.session().markers.len();
        e.execute("edit.select", &json!({"tracks": [keys.id.0], "start": c.start, "end": c.end()})).unwrap();
        let r = e.execute("event.extract_chords", &json!({})).unwrap();
        assert!(!r["chords"].as_array().unwrap().is_empty(), "{r}");
        assert!(e.session().markers.len() > before);
        assert!(e.session().markers.iter().any(|m| m.ruler == 2));
    }

    #[test]
    fn chords_far_down_the_timeline_are_found_without_walking_every_bar() {
        let mut e = crate::demo::demo_engine();
        let keys = e.session().track_by_name("Keys").unwrap().id;
        let far = 1i64 << 39;
        if let Some(p) = e.session_mut().track_mut(keys).and_then(soundcraft_model::Track::playlist_mut) {
            p.clips.iter_mut().for_each(|c| c.start += far);
        }
        let r = e.execute("event.extract_chords", &json!({"tracks": [keys.0], "start": 0, "end": far + 48_000 * 600})).unwrap();
        assert!(!r["chords"].as_array().unwrap().is_empty(), "{r}");
    }

    #[test]
    fn beat_detective_finds_demo_tempo() {
        let mut e = crate::demo::demo_engine();
        let kick = e.session().track_by_name("Kick").unwrap().clone();
        let c = kick.clips()[0].clone();
        let r = e.execute("event.beat_detective", &json!({"tracks": [kick.id.0], "start": c.start, "end": c.start + 48_000 * 8})).unwrap();
        assert!(r["count"].as_u64().unwrap() > 4, "{r}");
        assert!(r["bpm"].as_f64().is_some());
    }

    #[test]
    fn extract_chords_survives_huge_note_start() {
        let (mut e, t) = midi_engine();
        let r = e.execute("midi.new_clip", &json!({"track": t.0, "start": 48_000, "end": 96_000})).unwrap();
        let clip = r["clip"].as_u64().unwrap();
        e.execute("midi.note_add", &json!({"clip": clip, "pitch": 60, "start_ticks": i64::MAX, "length_ticks": 480})).unwrap();
        e.execute("edit.select", &json!({"tracks": [t.0], "start": 0, "end": 96_000})).unwrap();
        let r = e.execute("event.extract_chords", &json!({}));
        assert!(r.is_ok(), "{r:?}");
    }

    #[test]
    fn retro_record_huge_start_ticks_stay_in_range() {
        for tk in [i64::MAX, 1_000_000_000_000_000] {
            let (mut e, t) = midi_engine();
            let notes = json!([{"pitch": 60, "start_ticks": tk, "length_ticks": TICKS_PER_QUARTER * 1024}]);
            e.execute("event.retrospective_record", &json!({"track": t.0, "notes": notes})).unwrap();
            let c = e.session().track(t).unwrap().clips()[0].clone();
            assert!(c.start >= 0 && c.length >= 1, "{tk}: {} {}", c.start, c.length);
            assert!(c.start.saturating_add(c.length) <= MAX_POSITION, "{tk}: start {} len {}", c.start, c.length);
        }
    }

    #[test]
    fn move_song_start_moves_tick_material() {
        let (mut e, t) = midi_engine();
        e.execute("event.retrospective_record", &json!({"track": t.0, "notes": [{"pitch": 60, "start_ticks": 0}]})).unwrap();
        e.execute("event.move_song_start", &json!({"to": 48_000})).unwrap();
        assert_eq!(e.session().track(t).unwrap().clips()[0].start, 48_000);
        assert_eq!(e.session().edit.value("song.start", 0.0), 48_000.0);
    }

    #[test]
    fn rtp_and_offsets_are_settings() {
        let (mut e, t) = midi_engine();
        let undo = e.undo_history().len();
        e.execute("event.midi_rtp", &json!({"track": t.0, "transpose": 7})).unwrap();
        assert_eq!(e.session().edit.value(&track_key("rtp", t, "transpose"), 0.0), 7.0);
        let r = e.execute("event.midi_track_offsets", &json!({"track": t.0, "offset": 480})).unwrap();
        assert_eq!(r["offsets"][0]["offset"], 480.0);
        assert_eq!(e.undo_history().len(), undo, "settings are not undo steps");
    }
}
