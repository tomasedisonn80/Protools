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
