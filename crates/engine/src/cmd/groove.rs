//! Extract and reuse the timing of a recorded or edited MIDI performance.

use super::{CommandSpec, always, bad, clip_ids_param, event::grid_ticks, f64_or, midi::apply_to_selected_notes, str_param};
use crate::{Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_midi::Note;
use soundcraft_model::{Clip, ClipContent, Session};
use soundcraft_time::{MAX_POSITION, Samples, TICKS_PER_QUARTER};
use std::collections::{BTreeMap, BTreeSet};

const GROOVES_KEY: &str = "midi.grooves=";
const MAX_STEPS: usize = 4096;
const MAX_GROOVES: usize = 64;
pub const MAX_GROOVE_COMMENT: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct GrooveSettings {
    pub strength: f64,
    pub duration_strength: f64,
    pub velocity_strength: f64,
}

impl Default for GrooveSettings {
    fn default() -> Self {
        Self { strength: 100.0, duration_strength: 0.0, velocity_strength: 0.0 }
    }
}

impl GrooveSettings {
    fn from_params(p: &Value) -> Self {
        let slider = |name, default| f64_or(p, name, default).clamp(0.0, 100.0);
        Self {
            strength: slider("strength", 100.0),
            duration_strength: slider("duration_strength", 0.0),
            velocity_strength: slider("velocity_strength", 0.0),
        }
    }

    fn valid(self) -> bool {
        [self.strength, self.duration_strength, self.velocity_strength].into_iter().all(|value| (0.0..=100.0).contains(&value))
    }
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct GrooveInfo {
    pub settings: GrooveSettings,
    pub comment: String,
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
struct GrooveExpression {
    length: i64,
    velocity: u8,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Groove {
    step: i64,
    offsets: Vec<Option<i64>>,
    #[serde(default)]
    expression: Vec<Option<GrooveExpression>>,
    #[serde(default)]
    info: GrooveInfo,
}

impl Groove {
    fn extract(notes: &[Note], clip_ticks: i64, step: i64, info: GrooveInfo) -> Option<Self> {
        let count = usize::try_from(clip_ticks.saturating_add(step - 1) / step).ok()?;
        if !(1..=MAX_STEPS).contains(&count) {
            return None;
        }
        let mut takes = vec![Vec::new(); count];
        for note in notes.iter().filter(|note| (0..clip_ticks).contains(&note.start)) {
            let (index, offset) = groove_step(note.start, step, count);
            takes[index].push((offset, note.length.max(1), note.velocity.clamp(1, 127)));
        }
        let (offsets, expression): (Vec<_>, Vec<_>) = takes
            .into_iter()
            .map(|mut samples| {
                if samples.is_empty() {
                    return (None, None);
                }
                let midpoint = samples.len() / 2;
                let (offset, length, velocity) = *samples.select_nth_unstable(midpoint).1;
                (Some(offset), Some(GrooveExpression { length, velocity }))
            })
            .unzip();
        offsets.iter().any(Option::is_some).then_some(Self { step, offsets, expression, info })
    }

    fn apply(&self, notes: &mut [Note], settings: GrooveSettings) {
        for note in notes.iter_mut().filter(|note| note.start >= 0) {
            let (index, offset) = groove_step(note.start, self.step, self.offsets.len());
            if let Some(target) = self.offsets[index] {
                note.start = note.start.saturating_add(blend(offset, target, settings.strength) - offset).max(0);
            }
            if let Some(Some(target)) = self.expression.get(index) {
                if settings.duration_strength > 0.0 {
                    note.length = blend(note.length, target.length, settings.duration_strength).max(1);
                }
                if settings.velocity_strength > 0.0 {
                    note.velocity = blend(i64::from(note.velocity), i64::from(target.velocity), settings.velocity_strength).clamp(1, 127) as u8;
                }
            }
        }
    }

    fn audio_position(&self, session: &Session, clip: &Clip, strength: f64) -> Option<Samples> {
        // Separated beats can leave an attack anchor inside the clip for its source lead-in.
        let sync = if (0..clip.length).contains(&clip.sync_point) { clip.sync_point } else { 0 };
        let attack = clip.start.saturating_add(sync);
        let tempo = &session.tempo;
        let rate = session.sample_rate;
        let tick = tempo.samples_to_ticks_f(attack, rate);
        let step = (tick / self.step as f64).round() as i64;
        let index = step.rem_euclid(self.offsets.len() as i64) as usize;
        let target_tick = step.saturating_mul(self.step).saturating_add(self.offsets[index]?);
        let target = tempo.tick_to_samples(target_tick, rate);
        let at = blend(attack, target, strength).saturating_sub(sync);
        (at != clip.start && (0..=MAX_POSITION.saturating_sub(clip.length)).contains(&at)).then_some(at)
    }

    fn valid(&self) -> bool {
        (1..=16 * TICKS_PER_QUARTER).contains(&self.step)
            && (1..=MAX_STEPS).contains(&self.offsets.len())
            && self.offsets.iter().flatten().all(|offset| offset.unsigned_abs() <= (self.step / 2) as u64)
            && (self.expression.is_empty() || self.expression.len() == self.offsets.len())
            && self.expression.iter().flatten().all(|target| target.length > 0 && (1..=127).contains(&target.velocity))
            && self.info.settings.valid()
    }
}

fn blend(from: i64, to: i64, percent: f64) -> i64 {
    let shift = (to.saturating_sub(from) as f64 * (percent / 100.0)).round() as i64;
    from.saturating_add(shift)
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

pub fn groove_infos(s: &Session) -> BTreeMap<String, GrooveInfo> {
    saved_grooves(s).into_iter().map(|(name, groove)| (name, groove.info)).collect()
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "event.groove_extract",
            "Save MIDI Groove",
            [],
            None,
            "{name, grid?: note value | ticks, clip?, strength?: percent, duration_strength?: percent, velocity_strength?: percent, comment?}",
            always,
            extract_groove
        ),
        cmd!(
            "event.groove_quantize",
            "Apply MIDI Groove",
            [],
            None,
            "{name, strength?: percent, duration_strength?: percent, velocity_strength?: percent, recall_settings?: bool, clips? | parts?}",
            always,
            apply_groove
        ),
        cmd!(
            "clip.quantize_to_groove",
            "Apply Groove to Audio Clips",
            [],
            None,
            "{name, strength?: percent, recall_settings?: bool, clips?} — moves clip sync points or starts onto the chosen groove",
            always,
            apply_audio_groove
        ),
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
    let comment = str_param(p, "comment").unwrap_or_default();
    if comment.chars().count() > MAX_GROOVE_COMMENT {
        return Err(bad(command, "a groove comment can be at most 500 characters"));
    }
    let info = GrooveInfo { settings: GrooveSettings::from_params(p), comment: comment.to_owned() };
    let groove = Groove::extract(&sequence.notes, clip_ticks, grid_ticks(p), info)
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

fn requested_groove(e: &Engine, p: &Value, command: &str) -> Result<(Groove, GrooveSettings)> {
    let name = str_param(p, "name").ok_or_else(|| bad(command, "choose a saved groove"))?;
    let groove = saved_grooves(e.session()).remove(name).ok_or_else(|| bad(command, "saved groove not found"))?;
    let settings = if super::bool_or(p, "recall_settings", false) { groove.info.settings } else { GrooveSettings::from_params(p) };
    Ok((groove, settings))
}

fn apply_groove(e: &mut Engine, p: &Value) -> Result<Value> {
    let command = "event.groove_quantize";
    let (groove, settings) = requested_groove(e, p, command)?;
    apply_to_selected_notes(e, p, command, false, |notes| groove.apply(notes, settings))
}

fn apply_audio_groove(e: &mut Engine, p: &Value) -> Result<Value> {
    let (groove, settings) = requested_groove(e, p, "clip.quantize_to_groove")?;
    let session = e.session();
    let placements: Vec<_> = clip_ids_param(e, p)
        .into_iter()
        .filter_map(|id| {
            let (track, clip) = session.find_clip(id)?;
            if !clip.is_audio() || crate::edit::locked(clip) {
                return None;
            }
            Some((track, id, groove.audio_position(session, clip, settings.strength)?))
        })
        .collect();
    if !placements.is_empty() {
        let session = e.session_mut();
        let mut affected = BTreeSet::new();
        for (track, id, at) in &placements {
            if let Some(clip) = session.find_clip_mut(*id) {
                clip.start = *at;
                affected.insert(*track);
            }
        }
        for track in affected {
            if let Some(playlist) = session.track_mut(track).and_then(|track| track.playlist_mut()) {
                playlist.sort();
            }
        }
    }
    Ok(json!({"clips": placements.len()}))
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

    #[test]
    fn two_grooves_recall_independent_slider_values_and_comments_after_reopen() {
        let mut engine = Engine::default();
        let track = engine.session_mut().add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Recall test"));
        let source = engine.execute("midi.new_clip", &json!({"track": track.0, "start": 0, "end": 24_000})).unwrap()["clip"].clone();
        let target = engine.execute("midi.new_clip", &json!({"track": track.0, "start": 48_000, "end": 72_000})).unwrap()["clip"].clone();
        for (clip, notes) in [(&source, [(24, 120, 100), (228, 60, 50), (500, 90, 70)]), (&target, [(0, 60, 60), (240, 100, 90), (460, 70, 65)])] {
            for (index, (start, length, velocity)) in notes.into_iter().enumerate() {
                engine
                    .execute(
                        "midi.note_add",
                        &json!({
                            "clip": clip, "pitch": 60 + index, "start_ticks": start, "length_ticks": length, "velocity": velocity, "channel": 3,
                        }),
                    )
                    .unwrap();
            }
        }
        let profiles = [
            (
                "A",
                "Full length and half accent",
                GrooveSettings { strength: 25.0, duration_strength: 100.0, velocity_strength: 50.0 },
                [(6, 120, 80), (237, 60, 70)],
            ),
            (
                "B",
                "Keep the staccato feel",
                GrooveSettings { strength: 75.0, duration_strength: 25.0, velocity_strength: 100.0 },
                [(18, 75, 100), (231, 90, 50)],
            ),
        ];
        for (name, comment, settings, _) in profiles {
            let mut params = serde_json::to_value(settings).unwrap();
            params["name"] = json!(name);
            params["comment"] = json!(comment);
            params["clip"] = source.clone();
            engine.execute("event.groove_extract", &params).unwrap();
        }
        let folder = crate::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Groove-Recall").unwrap();
        let path = folder.join("Grooves.scraft");
        engine.execute("session.save_as", &json!({"path": path})).unwrap();
        drop(engine);
        let mut engine = Engine::default();
        engine.execute("session.open", &json!({"path": path})).unwrap();
        let templates = groove_infos(engine.session());
        let notes = |e: &mut Engine| e.execute("midi.notes", &json!({"clip": target})).unwrap();
        let original = notes(&mut engine);
        for (name, comment, settings, expected) in profiles {
            assert_eq!(templates[name].settings, settings);
            assert_eq!(templates[name].comment, comment);
            engine
                .execute(
                    "event.groove_quantize",
                    &json!({
                        "name": name, "recall_settings": true, "strength": 50.0, "parts": [{"clip": target, "indices": [0, 1]}],
                    }),
                )
                .unwrap();
            let mut updated = original.clone();
            for (index, (start, length, velocity)) in expected.into_iter().enumerate() {
                updated["notes"][index]["start"] = json!(start);
                updated["notes"][index]["length"] = json!(length);
                updated["notes"][index]["velocity"] = json!(velocity);
            }
            assert_eq!(notes(&mut engine), updated);
            assert!(engine.undo());
        }
        engine
            .execute(
                "event.groove_quantize",
                &json!({
                    "name": "B", "recall_settings": false, "strength": 50.0, "parts": [{"clip": target, "indices": [0, 1]}],
                }),
            )
            .unwrap();
        let mut expected = original.clone();
        expected["notes"][0]["start"] = json!(12);
        expected["notes"][1]["start"] = json!(234);
        assert_eq!(notes(&mut engine), expected);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn timing_only_grooves_from_older_documents_keep_their_default_behavior() {
        let mut session = Session::default();
        session.edit.flags.insert(format!(r#"{GROOVES_KEY}{{"Old":{{"step":240,"offsets":[15]}}}}"#));
        let mut grooves = saved_grooves(&session);
        let groove = grooves.remove("Old").unwrap();
        assert_eq!(groove.info.settings, GrooveSettings::default());
        assert!(groove.info.comment.is_empty());
        let mut notes = [Note { start: 0, length: 60, pitch: 60, velocity: 60, release_velocity: 55, muted: false, channel: 3 }];
        groove.apply(&mut notes, GrooveSettings { strength: 100.0, duration_strength: 100.0, velocity_strength: 100.0 });
        assert_eq!(notes[0], Note { start: 15, length: 60, pitch: 60, velocity: 60, release_velocity: 55, muted: false, channel: 3 });
    }
}
