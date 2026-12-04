use super::{Engine, Range, Result, Samples, Session, TrackId, bad, range_param};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use soundcraft_time::MAX_POSITION;

const ID: &str = "event.trigger_collection";
const PREFIX: &str = "event.trigger_collection.";
const MAX_COLLECTIONS: usize = 64;
const MAX_TRIGGERS: usize = 2_000;
const MAX_TRACKS: usize = 32;
const MAX_SAVED_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BeatTriggerCollection {
    pub range: Range,
    pub triggers: Vec<BeatTrigger>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BeatTrigger {
    pub sample: Samples,
    pub bar: i64,
    pub beat: i64,
    pub tracks: Vec<TrackId>,
}

pub(super) fn command(engine: &mut Engine, params: &Value) -> Result<Value> {
    let action = params["action"].as_str().unwrap_or("list");
    if action == "list" {
        return Ok(json!({"collections": beat_trigger_collection_names(engine.session()).collect::<Vec<_>>() }));
    }
    let name = params["name"]
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty() && name.chars().count() <= 64 && !name.chars().any(char::is_control))
        .ok_or_else(|| bad(ID, "give a collection name with one to 64 printable characters"))?;
    let key = format!("{PREFIX}{name}\n");
    match action {
        "load" => {
            let collection = read(engine.session(), &key)?.ok_or_else(|| bad(ID, "trigger collection was not found"))?;
            Ok(json!(collection))
        }
        "append" => append(engine, params, key),
        _ => Err(bad(ID, "action must be list, load or append")),
    }
}

pub fn beat_trigger_collection_names(session: &Session) -> impl Iterator<Item = &str> {
    session
        .edit
        .flags
        .range(PREFIX.to_owned()..)
        .take_while(|entry| entry.starts_with(PREFIX))
        .filter_map(|entry| entry.strip_prefix(PREFIX)?.split_once('\n').map(|(name, _)| name))
}

fn read(session: &Session, key: &str) -> Result<Option<BeatTriggerCollection>> {
    session
        .edit
        .flags
        .range(key.to_owned()..)
        .next()
        .and_then(|entry| entry.strip_prefix(key))
        .map(|value| {
            if value.len() > MAX_SAVED_BYTES {
                return Err(bad(ID, "saved collection exceeds the file size limit"));
            }
            let collection = serde_json::from_str::<BeatTriggerCollection>(value).map_err(|_| bad(ID, "saved collection data is invalid"))?;
            if !valid_range(collection.range)
                || collection.triggers.len() > MAX_TRIGGERS
                || !collection.triggers.iter().all(|trigger| valid_trigger(trigger, collection.range))
                || collection.triggers.windows(2).any(|pair| pair[0].sample >= pair[1].sample)
            {
                return Err(bad(ID, "saved collection data is invalid"));
            }
            Ok(collection)
        })
        .transpose()
}

fn append(engine: &mut Engine, params: &Value, key: String) -> Result<Value> {
    let range = range_param(engine, ID, params)?;
    if !valid_range(range) {
        return Err(bad(ID, "choose a valid nonempty collection range"));
    }
    let entries = params["triggers"]
        .as_array()
        .filter(|entries| (1..=MAX_TRIGGERS).contains(&entries.len()))
        .ok_or_else(|| bad(ID, "collect between one and 2000 approved triggers"))?;
    let session = engine.session();
    let previous = read(session, &key)?;
    if previous.is_none() && beat_trigger_collection_names(session).count() >= MAX_COLLECTIONS {
        return Err(bad(ID, "this session already has 64 trigger collections"));
    }
    let tolerance = params
        .get("duplicate_ms")
        .map_or(Some(15.0), Value::as_f64)
        .filter(|ms| (0.0..=30.0).contains(ms))
        .ok_or_else(|| bad(ID, "duplicate tolerance must be between 0 and 30 milliseconds"))?;
    let tolerance = session.sample_rate.samples(tolerance / 1000.0) as u64;
    let mut merged = previous.unwrap_or_else(|| BeatTriggerCollection { range, triggers: Vec::new() });
    merged.range = Range::new(merged.range.start.min(range.start), merged.range.end.max(range.end));
    let mut duplicates = 0;
    for entry in entries {
        let trigger = serde_json::from_value::<BeatTrigger>(entry.clone())
            .ok()
            .filter(|trigger| valid_trigger(trigger, range) && trigger.tracks.iter().all(|track| session.track(*track).is_some()))
            .ok_or_else(|| bad(ID, "each trigger needs a valid sample, bar, beat and at least one source track"))?;
        duplicates += usize::from(insert(&mut merged.triggers, trigger, tolerance)?);
    }
    let text = serde_json::to_string(&merged).map_err(|_| bad(ID, "could not encode the trigger collection"))?;
    if text.len() > MAX_SAVED_BYTES || merged.triggers.len() > MAX_TRIGGERS {
        return Err(bad(ID, "trigger collection is too large"));
    }
    let flags = &mut engine.session_mut().edit.flags;
    if let Some(old) = flags.range(key.clone()..).next().filter(|entry| entry.starts_with(&key)).cloned() {
        flags.remove(&old);
    }
    flags.insert(format!("{key}{text}"));
    Ok(json!({"count": merged.triggers.len(), "duplicates": duplicates}))
}

fn valid_range(range: Range) -> bool {
    !range.is_empty() && range.start >= 0 && range.end <= MAX_POSITION
}

fn valid_trigger(trigger: &BeatTrigger, range: Range) -> bool {
    range.contains(trigger.sample)
        && (-MAX_POSITION..=MAX_POSITION).contains(&trigger.bar)
        && (1..=64).contains(&trigger.beat)
        && (1..=MAX_TRACKS).contains(&trigger.tracks.len())
}

fn insert(triggers: &mut Vec<BeatTrigger>, mut trigger: BeatTrigger, tolerance: u64) -> Result<bool> {
    let index = triggers.partition_point(|existing| existing.sample < trigger.sample);
    let duplicate = [index.checked_sub(1), Some(index)]
        .into_iter()
        .flatten()
        .filter_map(|index| triggers.get(index).map(|existing| (index, existing.sample.abs_diff(trigger.sample))))
        .filter(|&(_, distance)| distance <= tolerance)
        .min_by_key(|&(_, distance)| distance);
    trigger.tracks.sort_unstable();
    trigger.tracks.dedup();
    if let Some((index, _)) = duplicate {
        let existing = &mut triggers[index];
        existing.tracks.extend(trigger.tracks);
        existing.tracks.sort_unstable();
        existing.tracks.dedup();
        if existing.tracks.len() > MAX_TRACKS {
            return Err(bad(ID, "one trigger cannot reference more than 32 source tracks"));
        }
        return Ok(true);
    }
    triggers.insert(index, trigger);
    Ok(false)
}
