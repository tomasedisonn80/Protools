//! Extract and reuse the timing of a recorded or edited MIDI performance.

use super::{CommandSpec, always, bad, clip_ids_param, event::grid_ticks, f64_or, midi::apply_to_selected_notes, str_param};
use crate::{Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_midi::Note;
use soundcraft_model::{ClipContent, Session};
use soundcraft_time::TICKS_PER_QUARTER;
use std::collections::BTreeMap;

const GROOVES_KEY: &str = "midi.grooves=";
const MAX_STEPS: usize = 4096;
const MAX_GROOVES: usize = 64;

#[derive(serde::Serialize, serde::Deserialize)]
struct Groove {
    step: i64,
    offsets: Vec<Option<i64>>,
}

impl Groove {
    fn extract(notes: &[Note], clip_ticks: i64, step: i64) -> Option<Self> {
        let count = usize::try_from(clip_ticks.saturating_add(step - 1) / step).ok()?;
        if !(1..=MAX_STEPS).contains(&count) {
            return None;
        }
        let mut takes = vec![Vec::new(); count];
        for note in notes.iter().filter(|note| (0..clip_ticks).contains(&note.start)) {
            let (index, offset) = groove_step(note.start, step, count);
            takes[index].push(offset);
        }
        let offsets: Vec<_> = takes
            .into_iter()
            .map(|mut samples| {
                let midpoint = samples.len() / 2;
                (!samples.is_empty()).then(|| *samples.select_nth_unstable(midpoint).1)
            })
            .collect();
        offsets.iter().any(Option::is_some).then_some(Self { step, offsets })
    }

    fn apply(&self, notes: &mut [Note], strength: f64) {
        for note in notes.iter_mut().filter(|note| note.start >= 0) {
            let (index, offset) = groove_step(note.start, self.step, self.offsets.len());
            if let Some(target) = self.offsets[index] {
                let shift = ((target - offset) as f64 * strength).round() as i64;
                note.start = note.start.saturating_add(shift).max(0);
            }
        }
    }

    fn valid(&self) -> bool {
        (1..=16 * TICKS_PER_QUARTER).contains(&self.step)
            && (1..=MAX_STEPS).contains(&self.offsets.len())
            && self.offsets.iter().flatten().all(|offset| offset.unsigned_abs() <= (self.step / 2) as u64)
    }
}

/// Use the nearest nominal step. A hit just before the end can lead into the next repeat.
fn groove_step(tick: i64, step: i64, cycle: usize) -> (usize, i64) {
    let phase = tick % step;
    let rounds_up = phase >= step - step / 2;
    let index = (tick / step + i64::from(rounds_up)).rem_euclid(cycle as i64) as usize;
    let offset = if rounds_up { phase - step } else { phase };
    (index, offset)
}

fn saved_grooves(s: &Session) -> BTreeMap<String, Groove> {
    let data = s.edit.flags.range(GROOVES_KEY.to_owned()..).next().and_then(|flag| flag.strip_prefix(GROOVES_KEY));
    let mut grooves: BTreeMap<String, Groove> = data.and_then(|data| serde_json::from_str(data).ok()).unwrap_or_default();
    grooves.retain(|_, groove| groove.valid());
    grooves
}

pub fn groove_names(s: &Session) -> Vec<String> {
    saved_grooves(s).into_keys().collect()
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!("event.groove_extract", "Save MIDI Groove", [], None, "{name, grid?: note value | ticks, clip?}", always, extract_groove),
        cmd!("event.groove_quantize", "Apply MIDI Groove", [], None, "{name, strength?: percent, clips? | parts?}", always, apply_groove),
    ]
}

fn extract_groove(e: &mut Engine, p: &Value) -> Result<Value> {
    let command = "event.groove_extract";
    let name = str_param(p, "name")
        .map(str::trim)
        .filter(|name| !name.is_empty() && name.chars().count() <= 80 && !name.chars().any(char::is_control))
        .ok_or_else(|| bad(command, "enter a groove name of 1 to 80 characters"))?;
    let ids = clip_ids_param(e, p);
    let [id] = ids.as_slice() else { return Err(bad(command, "select one source MIDI clip")) };
    let session = e.session();
    let (_, clip) = session.find_clip(*id).ok_or_else(|| bad(command, "no such source clip"))?;
    let ClipContent::Midi { sequence } = &clip.content else { return Err(bad(command, "select one source MIDI clip")) };
    let clip_ticks = session
        .tempo
        .samples_to_ticks(clip.end(), session.sample_rate)
        .saturating_sub(session.tempo.samples_to_ticks(clip.start, session.sample_rate));
    let groove = Groove::extract(&sequence.notes, clip_ticks, grid_ticks(p))
        .ok_or_else(|| bad(command, "the source must contain visible notes and span at most 4096 grid steps"))?;
    let mut grooves = saved_grooves(session);
    if grooves.contains_key(name) {
        return Err(bad(command, "a groove with this name already exists"));
    }
    if grooves.len() >= MAX_GROOVES {
        return Err(bad(command, "the session already holds 64 grooves"));
    }
    let steps = groove.offsets.len();
    grooves.insert(name.to_owned(), groove);
    let encoded = serde_json::to_string(&grooves).map_err(|error| bad(command, error.to_string()))?;
    let flags = &mut e.session_mut().edit.flags;
    flags.retain(|flag| !flag.starts_with(GROOVES_KEY));
    flags.insert(format!("{GROOVES_KEY}{encoded}"));
    Ok(json!({"name": name, "steps": steps}))
}

fn apply_groove(e: &mut Engine, p: &Value) -> Result<Value> {
    let command = "event.groove_quantize";
    let name = str_param(p, "name").ok_or_else(|| bad(command, "choose a saved groove"))?;
    let groove = saved_grooves(e.session()).remove(name).ok_or_else(|| bad(command, "saved groove not found"))?;
    let strength = (f64_or(p, "strength", 100.0) / 100.0).clamp(0.0, 1.0);
    apply_to_selected_notes(e, p, command, false, |notes| groove.apply(notes, strength))
}

#[cfg(test)]
mod tests {
    use super::*;
    use soundcraft_model::{ChannelFormat, TrackKind};

    #[test]
    fn saved_performance_offsets_apply_to_selected_notes_after_document_reload() {
        let mut engine = Engine::default();
        let track = engine.session_mut().add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Groove test"));
        let source = engine.execute("midi.new_clip", &json!({"track": track.0, "start": 0, "end": 24_000})).unwrap()["clip"].clone();
        let target = engine.execute("midi.new_clip", &json!({"track": track.0, "start": 48_000, "end": 96_000})).unwrap()["clip"].clone();
        for (clip, starts) in [(&source, &[12, 217, 503][..]), (&target, &[5, 226, 238, 728, 1447][..])] {
            for (i, tick) in starts.iter().enumerate() {
                engine
                    .execute(
                        "midi.note_add",
                        &json!({
                            "clip": clip, "start_ticks": tick, "length_ticks": 90, "pitch": 60+i, "velocity": 80+i, "channel": 2,
                        }),
                    )
                    .unwrap();
            }
        }
        let source_notes = engine.execute("midi.notes", &json!({"clip": source})).unwrap();
        let original = engine.execute("midi.notes", &json!({"clip": target})).unwrap();
        let name = "Studio take";
        let saved = engine.execute("event.groove_extract", &json!({"clip": source, "grid": "1/16", "name": name})).unwrap();
        assert_eq!(saved["steps"], 4);
        let json = engine.session().to_json().unwrap();
        let mut reopened = Engine::new(Session::from_json(&json).unwrap());
        assert_eq!(groove_names(reopened.session()), [name]);

        let applied = reopened
            .execute(
                "event.groove_quantize",
                &json!({
                    "name": name, "parts": [{"clip": target, "indices": [0, 2, 3, 4]}],
                }),
            )
            .unwrap();
        assert_eq!(applied["parts"], json!([{"clip": target, "indices": [0, 1, 3, 4]}]));
        let mut expected = original["notes"].as_array().unwrap().clone();
        expected[0]["start"] = json!(12);
        expected[2]["start"] = json!(217);
        expected[4]["start"] = json!(1463);
        expected.swap(1, 2);
        assert_eq!(reopened.execute("midi.notes", &json!({"clip": target})).unwrap()["notes"], json!(expected));
        assert_eq!(reopened.execute("midi.notes", &json!({"clip": source})).unwrap(), source_notes);
        assert!(reopened.undo());
        assert_eq!(reopened.execute("midi.notes", &json!({"clip": target})).unwrap(), original);
    }
}
