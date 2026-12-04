//! Identify Beat's positional mode. Refit only the tempo intervals between the edited anchor
//! and its nearest neighbors. The origin is an implicit binding.

use crate::{Engine, Result};
use serde_json::{Value, json};
use soundcraft_model::{BeatAnchor, BeatAnchors, SessionPosition};
use soundcraft_time::{BarBeat, MAX_POSITION, SampleRate, TICKS_PER_QUARTER, TempoEvent};

use super::{bad, event::conductor_map, position_param};

pub(super) fn add(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "event.identify_beat";
    let sample = position_param(e, id, p, "at")?.filter(|at| *at >= 0).ok_or_else(|| bad(id, "give a sample position inside the session"))?;
    let bar = p.get("bar").and_then(Value::as_i64).ok_or_else(|| bad(id, "give an integer bar number"))?;
    let beat = p.get("beat").map_or(Some(1), Value::as_i64).filter(|beat| *beat >= 1).ok_or_else(|| bad(id, "give a positive integer beat"))?;
    let offset = p.get("tick").map_or(Some(0), Value::as_i64).filter(|tick| *tick >= 0).ok_or_else(|| bad(id, "give a nonnegative tick offset"))?;
    let s = e.session();
    let map = &s.tempo;
    let musical = BarBeat { bar: bar.saturating_sub(s.bar_number_offset()), beat, tick: offset };
    let tick = map.tick_at_bar_beat(musical);
    if !(0..=MAX_POSITION).contains(&tick) || map.bar_beat_at_tick(tick) != musical {
        return Err(bad(id, "the named beat must exist in its measure"));
    }
    bind(e, id, BeatAnchor { tick, sample })?;
    Ok(json!({"tick": tick, "sample": sample, "bar": bar, "beat": beat}))
}

pub(super) fn move_anchor(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "event.beat_anchor_move";
    let tick = p.get("tick").and_then(Value::as_i64).ok_or_else(|| bad(id, "give the beat anchor's absolute musical tick"))?;
    let sample = position_param(e, id, p, "at")?.filter(|at| *at >= 0).ok_or_else(|| bad(id, "give a sample position inside the session"))?;
    if !e.session().beat_anchors().iter().any(|anchor| anchor.tick == tick) {
        return Err(bad(id, "no beat anchor at that tick"));
    }
    bind(e, id, BeatAnchor { tick, sample })?;
    Ok(json!({"tick": tick, "sample": sample}))
}

fn bind(e: &mut Engine, id: &str, anchor: BeatAnchor) -> Result<()> {
    let BeatAnchor { tick, sample } = anchor;
    let s = e.session();
    let map = &s.tempo;
    if tick == 0 && sample != 0 {
        return Err(bad(id, "the first beat at session start is fixed at sample zero"));
    }

    let existing = s.beat_anchors();
    let lower = existing.iter().rev().find(|a| a.tick < tick).copied().unwrap_or(BeatAnchor { tick: 0, sample: 0 });
    let upper = existing.iter().find(|a| a.tick > tick).copied();
    if (tick > 0 && sample <= lower.sample) || upper.is_some_and(|a| sample >= a.sample) {
        return Err(bad(id, "the anchor must follow the preceding beat anchor and precede the next one"));
    }
    if existing.contains(&anchor) {
        return Ok(());
    }
    let mut tempos = map.tempos().to_vec();
    if lower.tick < anchor.tick {
        fit_interval(id, &mut tempos, lower, anchor, s.sample_rate)?;
    }
    if let Some(upper) = upper {
        fit_interval(id, &mut tempos, anchor, upper, s.sample_rate)?;
    }

    let adjusted = conductor_map(id, &tempos, map.meters())?;
    if adjusted.tick_to_samples(tick, s.sample_rate) != sample
        || existing.iter().filter(|a| a.tick != tick).any(|a| adjusted.tick_to_samples(a.tick, s.sample_rate) != a.sample)
    {
        return Err(bad(id, "the tempo map cannot place this anchor at the requested sample"));
    }
    let s = e.session_mut();
    s.tempo = adjusted;
    s.store_beat_anchor(anchor);
    Ok(())
}

pub(super) fn remove(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = "event.beat_anchor_remove";
    let tick = p.get("tick").and_then(Value::as_i64).ok_or_else(|| bad(id, "give the beat anchor's absolute musical tick"))?;
    let removed = e.session().beat_anchors().iter().any(|anchor| anchor.tick == tick);
    if removed {
        e.session_mut().remove_beat_anchor(tick);
    }
    Ok(json!({"removed": removed}))
}

fn split_at(tempos: &mut Vec<TempoEvent>, tick: i64) -> usize {
    match tempos.binary_search_by_key(&tick, |event| event.tick) {
        Ok(index) => index,
        Err(index) => {
            let bpm = tempos.get(index.saturating_sub(1)).map_or(120.0, |event| event.bpm);
            tempos.insert(index, TempoEvent { tick, bpm });
            index
        }
    }
}

fn fit_interval(id: &str, tempos: &mut Vec<TempoEvent>, start: BeatAnchor, end: BeatAnchor, sr: SampleRate) -> Result<()> {
    let left = split_at(tempos, start.tick);
    let right = split_at(tempos, end.tick);
    // Match the same unrounded integration used by the tempo map. Scale the rates together
    // so the shape of tempo variations inside the interval survives.
    let elapsed = tempos[left..=right].windows(2).map(|pair| (pair[1].tick - pair[0].tick) as f64 / pair[0].bpm).sum::<f64>();
    let desired = (end.sample - start.sample) as f64 * TICKS_PER_QUARTER as f64 / (sr.as_f64() * 60.0);
    let factor = elapsed / desired;
    for event in &mut tempos[left..right] {
        event.bpm *= factor;
        if !(5.0..=1000.0).contains(&event.bpm) {
            return Err(bad(id, "the anchor spacing requires a tempo outside 5 to 1000 BPM"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_audio::{AudioBuffer, EncodeFormat, EncodeOptions, encode};

    #[test]
    fn two_generated_transients_stay_bound_to_their_beats_after_bundle_reopen() {
        let hits = [(2, 110_400usize), (3, 211_200usize)];
        let mut sound = AudioBuffer::new(48_000, 1, 220_000);
        for (_, sample) in hits {
            sound.channels[0][sample] = 0.75;
        }
        let wav = encode(&sound, &EncodeOptions::new(EncodeFormat::Wav)).unwrap();
        let mut e = Engine::default();
        crate::io::import_audio_bytes(&mut e, "Pulse.wav", &wav, None, None, 0).unwrap();
        for (bar, at) in hits {
            e.execute("event.identify_beat", &json!({"at": at, "bar": bar, "beat": 1})).unwrap();
        }
        let (bytes, _) = crate::io::session_bundle(e.session()).unwrap();
        let mut reopened = Engine::default();
        assert!(crate::io::open_session_bytes(&mut reopened, "Pulses.scraftz", &bytes).unwrap().is_empty());
        let s = reopened.session();
        let source = s.pool.get(s.sources[0].id).unwrap();
        let anchors = s.beat_anchors();
        assert_eq!(anchors.len(), hits.len());
        for ((bar, sample), anchor) in hits.into_iter().zip(anchors) {
            assert!(source.buffer.channels[0][sample] > 0.5);
            assert_eq!(anchor.sample, sample as i64);
            assert_eq!(anchor.tick, s.tempo.bar_start_tick(bar));
            assert_eq!(s.tempo.tick_to_samples(anchor.tick, s.sample_rate), anchor.sample);
        }
    }

    #[test]
    fn changing_an_existing_binding_refits_only_its_neighboring_intervals() {
        let mut e = Engine::default();
        e.execute("event.tempo", &json!({"at": "bars_beats:5|1|0", "bpm": 88})).unwrap();
        for (bar, sample) in [(2, 90_000), (3, 210_000), (4, 310_000)] {
            e.execute("event.identify_beat", &json!({"at": sample, "bar": bar})).unwrap();
        }
        let old = e.session_arc();
        let middle = old.tempo.bar_start_tick(3);
        assert!(e.execute("event.beat_anchor_move", &json!({"tick": middle, "at": 315_000})).is_err());
        assert_eq!(e.session().beat_anchors(), old.beat_anchors());
        assert_eq!(e.session().tempo, old.tempo);
        e.execute("event.beat_anchor_move", &json!({"tick": middle, "at": 220_000})).unwrap();
        let s = e.session();
        let actual = s.beat_anchors();
        assert_eq!(actual.iter().map(|a| a.sample).collect::<Vec<_>>(), [90_000, 220_000, 310_000]);
        assert!(actual.iter().all(|a| s.tempo.tick_to_samples(a.tick, s.sample_rate) == a.sample));
        assert_eq!(s.tempo.tempos().first(), old.tempo.tempos().first());
        assert_eq!(s.tempo.tempos().last(), old.tempo.tempos().last());
        assert_ne!(s.tempo.tempo_at_tick(3840), old.tempo.tempo_at_tick(3840));
        let before = e.session_arc();
        assert!(e.execute("event.tempo", &json!({"at": 0, "bpm": 106})).is_err());
        assert_eq!(e.session().tempo, before.tempo);
        assert!(e.undo());
        assert_eq!(e.session().tempo, old.tempo);
        assert_eq!(e.session().beat_anchors(), old.beat_anchors());
    }
}
