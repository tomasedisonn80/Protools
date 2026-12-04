//! Bidirectional Edit timeline projection. The document, playback and scroll anchor continue to
//! use samples. Musical view uses fixed spacing per quarter note, expressed in equivalent samples
//! at 120 BPM so the existing zoom presets have comparable sizes in either view.

use crate::Session;
use crate::soundcraft_time::{MAX_POSITION, SampleRate, Samples, TICKS_PER_QUARTER, TempoMap, to_samples};

pub const MUSICAL_TIMELINE: &str = "view.timeline.musical";
const REFERENCE_BPM: f64 = 120.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TimelineScale {
    Samples,
    Musical,
}

impl TimelineScale {
    pub fn for_session(session: &Session) -> Self {
        if session.edit.flag(MUSICAL_TIMELINE) { Self::Musical } else { Self::Samples }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "samples" => Some(Self::Samples),
            "musical" => Some(Self::Musical),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Samples => "samples",
            Self::Musical => "musical",
        }
    }
}

#[derive(Clone, Copy)]
pub struct TimelineAxis<'a> {
    scale: TimelineScale,
    map: &'a TempoMap,
    rate: SampleRate,
}

impl<'a> TimelineAxis<'a> {
    pub fn new(session: &'a Session) -> Self {
        Self { scale: TimelineScale::for_session(session), map: &session.tempo, rate: session.sample_rate }
    }

    fn samples_per_tick(self) -> f64 {
        self.rate.as_f64() * 60.0 / (REFERENCE_BPM * TICKS_PER_QUARTER as f64)
    }

    pub fn project(self, at: Samples) -> f64 {
        match self.scale {
            TimelineScale::Samples => at as f64,
            TimelineScale::Musical => self.map.samples_to_ticks_f(at, self.rate) * self.samples_per_tick(),
        }
    }

    pub fn unproject(self, units: f64) -> Samples {
        if self.scale == TimelineScale::Samples {
            return to_samples(units);
        }
        if units >= self.project(MAX_POSITION) {
            return MAX_POSITION;
        }
        if units <= self.project(-MAX_POSITION) {
            return -MAX_POSITION;
        }
        if units.is_nan() {
            return 0;
        }
        let tick = units / self.samples_per_tick();
        let whole = tick.floor() as i64;
        let left = self.map.tick_to_samples(whole, self.rate);
        let right = self.map.tick_to_samples(whole.saturating_add(1), self.rate);
        // Integer tick conversion rounds each endpoint. Choose the adjacent sample whose
        // projected position is nearest, including when adjacent ticks round to the same sample.
        let estimate = to_samples(left as f64 + right.saturating_sub(left) as f64 * (tick - whole as f64));
        [estimate.saturating_sub(1), estimate, estimate.saturating_add(1)]
            .into_iter()
            .min_by(|&a, &b| (self.project(a) - units).abs().total_cmp(&(self.project(b) - units).abs()))
            .unwrap_or(estimate)
    }

    /// Actual samples per pixel within one constant-tempo segment of the current scale.
    pub fn local_samples_per_px(self, scale_units_per_px: f64, quarter_bpm: f64) -> f64 {
        match self.scale {
            TimelineScale::Samples => scale_units_per_px,
            TimelineScale::Musical => scale_units_per_px * REFERENCE_BPM / quarter_bpm,
        }
    }
}
