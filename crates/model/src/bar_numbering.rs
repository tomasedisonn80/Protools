//! Display numbering for the musical timeline. The session's tempo and meter map keeps its
//! original bar ordinals for grid calculations and playback.

use crate::Session;
use crate::soundcraft_time::{FrameRate, Samples, TimeError, TimeFormat};

const BAR_OFFSET: &str = "event.bar_number_offset";

const FILM_RATE: &str = "setup.feet_frames_rate";

/// Film counting rates that can be selected independently of SMPTE.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeetFramesRate {
    Fps24,
    Fps23_976,
}

impl FeetFramesRate {
    pub const ALL: [Self; 2] = [Self::Fps24, Self::Fps23_976];

    pub fn id(self) -> &'static str {
        match self {
            Self::Fps24 => "24",
            Self::Fps23_976 => "23.976",
        }
    }

    pub fn frame_rate(self) -> FrameRate {
        match self {
            Self::Fps24 => FrameRate::Fps24,
            Self::Fps23_976 => FrameRate::Fps23_976,
        }
    }
}

pub trait SessionPosition {
    fn feet_frames_rate_override(&self) -> Option<FeetFramesRate>;
    fn set_feet_frames_rate(&mut self, rate: Option<FeetFramesRate>);
    fn timebase_rate(&self, format: TimeFormat) -> FrameRate;
    fn bar_number_offset(&self) -> i64;
    fn set_bar_number_offset(&mut self, offset: i64);
    fn format_timeline_position(&self, at: Samples, format: TimeFormat) -> String;
    fn parse_timeline_position(&self, text: &str, format: TimeFormat) -> Result<Samples, TimeError>;
}

impl SessionPosition for Session {
    fn feet_frames_rate_override(&self) -> Option<FeetFramesRate> {
        match self.edit.values.get(FILM_RATE).copied() {
            Some(24_000.0) => Some(FeetFramesRate::Fps24),
            Some(23_976.0) => Some(FeetFramesRate::Fps23_976),
            _ => None,
        }
    }

    fn set_feet_frames_rate(&mut self, rate: Option<FeetFramesRate>) {
        if let Some(rate) = rate {
            let key = match rate {
                FeetFramesRate::Fps24 => 24_000.0,
                FeetFramesRate::Fps23_976 => 23_976.0,
            };
            self.edit.values.insert(FILM_RATE.into(), key);
        } else {
            self.edit.values.remove(FILM_RATE);
        }
    }

    fn timebase_rate(&self, format: TimeFormat) -> FrameRate {
        if format == TimeFormat::FeetFrames {
            self.feet_frames_rate_override().map_or(self.frame_rate, FeetFramesRate::frame_rate)
        } else {
            self.frame_rate
        }
    }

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
        } else if format == TimeFormat::FeetFrames {
            crate::soundcraft_time::format_position(
                at,
                format,
                self.sample_rate,
                &self.tempo,
                self.timebase_rate(format),
                self.timecode_start,
                self.feet_frames_start(),
            )
        } else {
            self.format_position(at, format)
        }
    }

    fn parse_timeline_position(&self, text: &str, format: TimeFormat) -> Result<Samples, TimeError> {
        if format == TimeFormat::FeetFrames {
            return crate::soundcraft_time::parse_position(
                text,
                format,
                self.sample_rate,
                &self.tempo,
                self.timebase_rate(format),
                self.timecode_start,
                self.feet_frames_start(),
            );
        }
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
        return crate::soundcraft_time::parse_position(text, format, s.sample_rate, &s.tempo, s.timebase_rate(format), 0, 0).ok();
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
