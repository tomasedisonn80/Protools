use super::{Engine, Result, bad, range_param};
use crate::cmd::{clip_ids_param, event::conductor_map};
use serde_json::{Value, json};
use soundcraft_model::{BeatAnchor, BeatAnchors, BeatUnit, Session, SessionPosition, TempoNotation};
use soundcraft_time::{BarBeat, MAX_POSITION, Range, TICKS_PER_QUARTER, TempoEvent};
use std::collections::{BTreeMap, BTreeSet};

mod timing;

const COMMAND: &str = "event.tempo_map_from_triggers";

pub(super) fn apply(engine: &mut Engine, params: &Value) -> Result<Value> {
    let range = range_param(engine, COMMAND, params)?;
    if range.is_empty() || range.start < 0 {
        return Err(bad(COMMAND, "select a nonempty range after the session start"));
    }
    let session = engine.session();
    let entries = params
        .get("triggers")
        .and_then(Value::as_array)
        .filter(|inputs| (2..=2000).contains(&inputs.len()))
        .ok_or_else(|| bad(COMMAND, "approve between two and 2000 triggers"))?;
    let anchors = entries.iter().map(|entry| parse_trigger(session, range, entry)).collect::<Result<Vec<_>>>()?;
    let (start, end) = enclosing_ticks(session, range)?;
    let points = fit_points(session, start, end, &anchors)?;
    let events = tempo_events(session, start, end, &points)?;
    let map = conductor_map(COMMAND, &events, session.tempo.meters())?;
    if points.iter().any(|(&tick, &sample)| map.tick_to_samples(tick, session.sample_rate) != sample) {
        return Err(bad(COMMAND, "the tempo intervals cannot reach each approved sample exactly"));
    }
    let preserve_samples = match params.get("preserve_samples") {
        None => false,
        Some(value) => value.as_bool().ok_or_else(|| bad(COMMAND, "preserve_samples must be a boolean"))?,
    };
    let preserved: BTreeSet<_> = if preserve_samples { clip_ids_param(engine, params).into_iter().collect() } else { BTreeSet::new() };
    let old_units: Vec<_> = session.tempo.tempos().iter().filter(|event| (start..end).contains(&event.tick)).map(|event| event.tick).collect();
    let affected = Range::new(session.tempo.tick_to_samples(start, session.sample_rate), session.tempo.tick_to_samples(end, session.sample_rate));
    let session = engine.session_mut();
    let (fixed, rounding) = timing::project(session, &map, affected, &preserved);
    session.tempo = map;
    for tick in old_units {
        session.set_tempo_unit(tick, BeatUnit::QUARTER);
    }
    for anchor in &anchors {
        session.store_beat_anchor(*anchor);
    }
    Ok(json!({"anchors": anchors.len(), "start_tick": start, "end_tick": end, "preserved_clips": fixed, "midi_rounding_samples": rounding}))
}

fn parse_trigger(session: &Session, range: Range, entry: &Value) -> Result<BeatAnchor> {
    let (sample, bar, beat) = entry["sample"]
        .as_i64()
        .zip(entry["bar"].as_i64())
        .zip(entry["beat"].as_i64())
        .map(|((sample, bar), beat)| (sample, bar, beat))
        .ok_or_else(|| bad(COMMAND, "each trigger needs a sample, bar and beat"))?;
    let position = BarBeat { bar: bar.saturating_sub(session.bar_number_offset()), beat, tick: 0 };
    let tick = session.tempo.tick_at_bar_beat(position);
    if !(range.start..=range.end).contains(&sample) || !(0..=MAX_POSITION).contains(&tick) || session.tempo.bar_beat_at_tick(tick) != position {
        return Err(bad(COMMAND, "each trigger must name a valid beat and a sample inside the selection"));
    }
    Ok(BeatAnchor { tick, sample })
}

fn enclosing_ticks(session: &Session, range: Range) -> Result<(i64, i64)> {
    let map = &session.tempo;
    let rate = session.sample_rate;
    let start = map.samples_to_ticks(range.start, rate);
    let start = start - i64::from(map.tick_to_samples(start, rate) > range.start);
    let end = map.samples_to_ticks(range.end, rate);
    let end = end + i64::from(map.tick_to_samples(end, rate) < range.end);
    if !(0..end).contains(&start) || end > MAX_POSITION {
        return Err(bad(COMMAND, "the selection needs two distinct timeline ticks"));
    }
    Ok((start, end))
}

fn fit_points(session: &Session, start: i64, end: i64, approved: &[BeatAnchor]) -> Result<BTreeMap<i64, i64>> {
    let mut points = BTreeMap::new();
    for tick in [start, end] {
        points.insert(tick, session.tempo.tick_to_samples(tick, session.sample_rate));
    }
    for anchor in session.beat_anchors().into_iter().filter(|anchor| (start..=end).contains(&anchor.tick)).chain(approved.iter().copied()) {
        if !(start..=end).contains(&anchor.tick) || points.insert(anchor.tick, anchor.sample).is_some_and(|earlier| earlier != anchor.sample) {
            return Err(bad(COMMAND, "approved beats must be inside the selected range and agree with its boundaries and saved anchors"));
        }
    }
    if approved.windows(2).any(|pair| pair[0].tick >= pair[1].tick || pair[0].sample >= pair[1].sample) {
        return Err(bad(COMMAND, "approved triggers must follow strictly increasing beats and samples"));
    }
    Ok(points)
}

fn tempo_events(session: &Session, start: i64, end: i64, points: &BTreeMap<i64, i64>) -> Result<Vec<TempoEvent>> {
    let old = session.tempo.tempos();
    let mut events: Vec<_> = old.iter().take_while(|event| event.tick < start).cloned().collect();
    for ((&tick, &sample), (&next_tick, &next_sample)) in points.iter().zip(points.iter().skip(1)) {
        let bpm = 60.0 * session.sample_rate.as_f64() * (next_tick - tick) as f64 / (TICKS_PER_QUARTER as f64 * (next_sample - sample) as f64);
        if !(5.0..=1000.0).contains(&bpm) {
            return Err(bad(COMMAND, "approved trigger spacing requires a tempo outside 5 to 1000 BPM"));
        }
        events.push(TempoEvent { tick, bpm });
    }
    let after = old.partition_point(|event| event.tick < end);
    if old.get(after).is_none_or(|event| event.tick != end) {
        events.push(TempoEvent { tick: end, bpm: session.tempo.tempo_at_tick(end) });
    }
    events.extend_from_slice(&old[after..]);
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approved_triggers_fit_each_tempo_interval_and_preserve_the_surrounding_map() {
        let mut engine = Engine::default();
        let rate = engine.session().sample_rate;
        let quarter = TICKS_PER_QUARTER;
        engine.session_mut().tempo.set_tempo(5 * quarter, 92.0).unwrap();
        let baseline = engine.session_arc();
        let approved = [(2, 47_000), (3, 73_000), (4, 98_000)];
        let range_start = 24_000;
        let range_end = baseline.tempo.tick_to_samples(quarter * 6, rate);
        let set = |changed| {
            json!({
                "start": range_start,
                "end": range_end,
                "triggers": approved.iter().map(|(beat, sample)| {
                    json!({"bar": 1, "beat": if *beat == 4 { changed } else { *beat }, "sample": sample})
                }).collect::<Vec<_>>()
            })
        };
        let invalid = set(3);
        assert!(engine.execute(COMMAND, &invalid).is_err());
        assert!(std::sync::Arc::ptr_eq(&baseline, &engine.session_arc()));

        let actual = [(1, 3, 47_000), (1, 4, 73_000), (2, 1, 98_000)];
        let valid = json!({
            "start": range_start,
            "end": range_end,
            "triggers": actual.iter().map(|(bar, beat, sample)| json!({"bar": bar, "beat": beat, "sample": sample})).collect::<Vec<_>>()
        });
        engine.execute(COMMAND, &valid).unwrap();
        let session = engine.session();
        for (bar, beat, sample) in actual {
            let tick = session.tempo.tick_at_bar_beat(BarBeat { bar, beat, tick: 0 });
            assert_eq!(session.tempo.tick_to_samples(tick, rate), sample);
        }
        let early_bpm = session.tempo.tempo_at_tick(quarter);
        let late_bpm = session.tempo.tempo_at_tick(2 * quarter);
        assert!((early_bpm - 24_000.0 * 120.0 / 23_000.0).abs() < 1e-8);
        assert!((late_bpm - 24_000.0 * 120.0 / 26_000.0).abs() < 1e-8);
        for tick in [0, quarter / 2, quarter, 6 * quarter, 12 * quarter] {
            assert_eq!(session.tempo.tick_to_samples(tick, rate), baseline.tempo.tick_to_samples(tick, rate));
        }
        assert_eq!(session.tempo.tempo_at_tick(6 * quarter), 92.0);
        assert_eq!(session.tempo.tempo_at_tick(12 * quarter), 92.0);
        assert_eq!(session.beat_anchors().len(), 3);
        engine.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(engine.session().tempo, baseline.tempo);
        assert!(engine.session().beat_anchors().is_empty());
    }
}
