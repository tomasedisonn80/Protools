//! Display numbering for the musical timeline. The session's tempo and meter map keeps its
//! original bar ordinals for grid calculations and playback.

use crate::Session;
use crate::soundcraft_time::{Samples, TimeError, TimeFormat};

const BAR_OFFSET: &str = "event.bar_number_offset";

pub trait SessionPosition {
    fn bar_number_offset(&self) -> i64;
    fn set_bar_number_offset(&mut self, offset: i64);
    fn format_timeline_position(&self, at: Samples, format: TimeFormat) -> String;
    fn parse_timeline_position(&self, text: &str, format: TimeFormat) -> Result<Samples, TimeError>;
}

impl SessionPosition for Session {
    fn bar_number_offset(&self) -> i64 {
        self.edit.value(BAR_OFFSET, 0.0) as i64
    }

    fn set_bar_number_offset(&mut self, offset: i64) {
        if offset == 0 {
            self.edit.values.remove(BAR_OFFSET);
        } else {
            self.edit.values.insert(BAR_OFFSET.into(), offset as f64);
        }
    }

    fn format_timeline_position(&self, at: Samples, format: TimeFormat) -> String {
        if format == TimeFormat::BarsBeats {
            let bb = self.tempo.bar_beat_at(at, self.sample_rate);
            format!("{}| {}| {:03}", bb.bar.saturating_add(self.bar_number_offset()), bb.beat, bb.tick)
        } else {
            self.format_position(at, format)
        }
    }

    fn parse_timeline_position(&self, text: &str, format: TimeFormat) -> Result<Samples, TimeError> {
        if format != TimeFormat::BarsBeats || self.bar_number_offset() == 0 {
            return self.parse_position(text, format);
        }
        let text = text.trim().trim_start_matches(['|', '.', ' ']);
        let end = text.find(['|', '.', ' ']).unwrap_or(text.len());
        let bar: i64 = text[..end].parse().map_err(|_| TimeError::Parse(text.into(), format.label()))?;
        let underlying = bar.saturating_sub(self.bar_number_offset());
        self.parse_position(&format!("{underlying}{}", &text[end..]), format)
    }
}

/// A duration in the format used by the counters, without the session's position offsets.
pub fn parse_timeline_duration(s: &Session, text: &str, format: TimeFormat, start: Samples) -> Option<Samples> {
    if format != TimeFormat::BarsBeats {
        return crate::soundcraft_time::parse_position(text, format, s.sample_rate, &s.tempo, s.frame_rate, 0, 0).ok();
    }
    let parts: Vec<i64> = text.split(['|', '.', ' ']).filter(|p| !p.is_empty()).map(str::parse::<i64>).collect::<Result<_, _>>().ok()?;
    if parts.is_empty() || parts.len() > 3 || parts.iter().any(|p| *p < 0) {
        return None;
    }
    let from = s.tempo.samples_to_ticks(start, s.sample_rate);
    let meter = s.tempo.meter_at_tick(from);
    let part = |i: usize, unit: i64| parts.get(i).copied().unwrap_or(0).checked_mul(unit);
    let ticks = part(0, meter.ticks_per_bar())?.checked_add(part(1, meter.ticks_per_beat())?)?.checked_add(part(2, 1)?)?;
    Some(s.tempo.tick_to_samples(from.checked_add(ticks)?, s.sample_rate).saturating_sub(start))
}
