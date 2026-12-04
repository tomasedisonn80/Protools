//! Allowed external timecode labels. Store common label ticks so bounds survive a rate change.

use crate::{Engine, Result, cmd::bad};
use serde_json::{Value, json};
use soundcraft_model::Session;
use soundcraft_time::{FrameRate, SampleRate, Samples, Timecode};

const COMMAND: &str = "setup.external_timecode_span";
const START: &str = "sync.external_timecode.start";
const END: &str = "sync.external_timecode.end";
// Common multiple of the supported nominal timecode rates.
const TICKS_PER_SECOND: i64 = 1200;
const DAY_TICKS: i64 = 24 * 3600 * TICKS_PER_SECOND;

/// Inclusive interval of addressable external timecode labels, possibly spanning midnight.
#[derive(Clone, Copy)]
pub struct ExternalTimecodeSpan {
    start: i64,
    end: i64,
}

pub fn external_timecode_span(session: &Session) -> Option<ExternalTimecodeSpan> {
    let label = |key| session.edit.values.get(key).copied().filter(|tick| (0.0..DAY_TICKS as f64).contains(tick)).map(|tick| tick as i64);
    Some(ExternalTimecodeSpan { start: label(START)?, end: label(END)? })
}

fn ticks(label: Timecode, rate: FrameRate) -> i64 {
    let seconds = label.hours * 3600 + label.minutes * 60 + label.seconds;
    seconds * TICKS_PER_SECOND + label.frames * TICKS_PER_SECOND / rate.nominal()
}

fn day_frames(rate: FrameRate) -> i64 {
    Timecode { negative: false, hours: 24, minutes: 0, seconds: 0, frames: 0 }.to_frames(rate)
}

impl ExternalTimecodeSpan {
    pub fn labels(self, rate: FrameRate) -> [String; 2] {
        [self.start, self.end].map(|ticks| {
            let seconds = ticks / TICKS_PER_SECOND;
            let frames = ticks % TICKS_PER_SECOND * rate.nominal() / TICKS_PER_SECOND;
            Timecode { negative: false, hours: seconds / 3600, minutes: seconds / 60 % 60, seconds: seconds % 60, frames }.format(rate)
        })
    }

    pub fn locate(self, frame: i64, rate: FrameRate, sample_rate: SampleRate, origin: Samples) -> Option<Samples> {
        let day = day_frames(rate);
        let frame = frame.rem_euclid(day);
        let label = ticks(Timecode::from_frames(frame, rate), rate);
        let wraps = self.start > self.end;
        let allowed = if wraps { label >= self.start || label <= self.end } else { (self.start..=self.end).contains(&label) };
        if !allowed {
            return None;
        }
        let day_samples = rate.samples_at_frame(day, sample_rate);
        let origin = origin.rem_euclid(day_samples);
        let at = rate.samples_at_frame(frame, sample_rate).saturating_sub(origin);
        let origin_label = ticks(Timecode::from_samples(origin, rate, sample_rate), rate);
        Some(if wraps && at < 0 && label <= self.end && origin_label > self.end { at.saturating_add(day_samples) } else { at })
    }
}

pub(super) fn configure(e: &mut Engine, params: &Value) -> Result<Value> {
    let rate = e.session().frame_rate;
    match (params.get("start"), params.get("end")) {
        (None, None) => {}
        (Some(Value::Null), Some(Value::Null)) => {
            let values = &mut e.session_mut().edit.values;
            values.remove(START);
            values.remove(END);
        }
        (Some(Value::String(start)), Some(Value::String(end))) => {
            let bound = |label: &str| {
                let invalid = || bad(COMMAND, "enter valid timecode labels within one day (HH:MM:SS:FF)");
                let parsed = Timecode::parse(label).map_err(|_| invalid())?;
                if parsed.hours >= 24 || parsed.negative || Timecode::from_frames(parsed.to_frames(rate), rate) != parsed {
                    return Err(invalid());
                }
                Ok(ticks(parsed, rate))
            };
            let start = bound(start)?;
            let end = bound(end)?;
            let values = &mut e.session_mut().edit.values;
            values.insert(START.into(), start as f64);
            values.insert(END.into(), end as f64);
        }
        _ => return Err(bad(COMMAND, "provide both `start` and `end` labels, or set both to null to clear the span")),
    }
    Ok(match external_timecode_span(e.session()) {
        Some(span) => {
            let [start, end] = span.labels(rate);
            json!({"start":start,"end":end})
        }
        None => json!({"start":null,"end":null}),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_invalid_drop_frame_label_keeps_the_saved_bounds_and_clear_restores_unrestricted_input() {
        let mut e = Engine::default();
        e.session_mut().frame_rate = FrameRate::Fps29_97Drop;
        let before = e.execute(COMMAND, &json!({"start":"00:01:00;02","end":"00:02:00;02"})).unwrap();
        assert!(e.execute(COMMAND, &json!({"start":"00:01:00;01","end":"00:02:00;02"})).is_err());
        assert_eq!(e.execute(COMMAND, &json!({})).unwrap(), before);
        e.execute(COMMAND, &json!({"start":null,"end":null})).unwrap();
        assert!(external_timecode_span(e.session()).is_none());
    }
}
