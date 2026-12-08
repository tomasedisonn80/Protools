use super::instances::PluginFailures;

/// Processing and compensation delays along a track's output path, in session samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StripDelay {
    /// Processor-reported delay before applying the mixer's alignment budget.
    pub reported: usize,
    pub compensation: usize,
}

impl StripDelay {
    /// The portion of the reported processor delay above this strip's compensation budget.
    pub fn excess(self) -> usize {
        self.reported.saturating_sub(super::strip::MAX_LATENCY)
    }
}

/// Peak meter values for one strip (linear, per channel). [`MixEngine`] measures one block; a
/// realtime host folds blocks together with [`StripMeter::accumulate`] so a reader polling less
/// often than blocks arrive sees the highest peak since it last looked, not just the latest block.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StripMeter {
    /// First two channels (mono strips repeat channel 0), for stereo meters.
    pub peak: [f32; 2],
    /// Every channel of the strip (or of the main mix).
    pub peaks: Vec<f32>,
    /// Actual routed signal peak for each send, independent of the destination bus sum.
    pub send_peaks: [f32; soundcraft_model::SEND_SLOTS],
    /// Gain reduction of the first dynamics insert, dB.
    pub gain_reduction_db: f32,
    /// Gain reduction of every insert slot, dB; a slot without dynamics reads zero.
    pub insert_gain_reduction_db: Vec<f32>,
    /// Sum of the dynamics readings, the track's combined reduction in dB.
    pub combined_gain_reduction_db: f32,
    /// Peak saturation change in full-scale units, or absent when the stage is inactive.
    pub console_activity: Option<f32>,
    pub plugin_failures: PluginFailures,
    pub delay: Option<StripDelay>,
    /// Inline hardware slot and whether its configured device range was available.
    pub hardware_insert: Option<(usize, bool)>,
    pub tracking_dsp: crate::tracking_dsp::Status,
    pub tracking_dsp_routes: crate::tracking_dsp::RouteFailures,
    pub tracking_dsp_inserts: [crate::tracking_dsp::InsertStatus; soundcraft_model::INSERT_SLOTS],
}

impl StripMeter {
    /// Copy another meter without reallocating once the channel count is stable.
    pub fn copy_from(&mut self, o: &StripMeter) {
        self.peak = o.peak;
        self.peaks.clone_from(&o.peaks);
        self.send_peaks = o.send_peaks;
        self.gain_reduction_db = o.gain_reduction_db;
        self.insert_gain_reduction_db.clone_from(&o.insert_gain_reduction_db);
        self.combined_gain_reduction_db = o.combined_gain_reduction_db;
        self.console_activity = o.console_activity;
        self.plugin_failures = o.plugin_failures;
        self.delay = o.delay;
        self.hardware_insert = o.hardware_insert;
        self.tracking_dsp = o.tracking_dsp;
        self.tracking_dsp_inserts = o.tracking_dsp_inserts;
        self.tracking_dsp_routes = o.tracking_dsp_routes.clone();
    }

    /// Fold another (later) measurement in: per-channel peaks and the gain reduction keep their
    /// maximum, plugin failures take the later value (the count only grows). Allocation-free once
    /// the channel count is stable, so it can run on the audio thread every block.
    pub fn accumulate(&mut self, o: &StripMeter) {
        if self.peaks.len() != o.peaks.len() {
            // The strip's format changed (a document edit): earlier channels no longer line up.
            self.peaks.clone_from(&o.peaks);
            self.peak = o.peak;
        } else {
            for (p, q) in self.peaks.iter_mut().zip(&o.peaks) {
                *p = max_level(*p, *q);
            }
            for (p, q) in self.peak.iter_mut().zip(o.peak) {
                *p = max_level(*p, q);
            }
        }
        for (peak, sample) in self.send_peaks.iter_mut().zip(o.send_peaks) {
            *peak = finite_peak(*peak, sample);
        }
        self.gain_reduction_db = max_level(self.gain_reduction_db, o.gain_reduction_db);
        if self.insert_gain_reduction_db.len() != o.insert_gain_reduction_db.len() {
            self.insert_gain_reduction_db.clone_from(&o.insert_gain_reduction_db);
        } else {
            for (p, q) in self.insert_gain_reduction_db.iter_mut().zip(&o.insert_gain_reduction_db) {
                *p = max_level(*p, *q);
            }
        }
        self.combined_gain_reduction_db = max_level(self.combined_gain_reduction_db, o.combined_gain_reduction_db);
        // Reflect the same block for tracks and the aggregate, including any bypass changes.
        self.console_activity = o.console_activity;
        self.plugin_failures = o.plugin_failures;
        self.delay = o.delay;
        self.hardware_insert = o.hardware_insert;
        self.tracking_dsp = o.tracking_dsp;
        self.tracking_dsp_inserts = o.tracking_dsp_inserts;
        self.tracking_dsp_routes = o.tracking_dsp_routes.clone();
    }

    /// Zero the signal levels after a reader took them, keeping the channel
    /// count and the plugin failure record. Never allocates.
    pub fn reset_levels(&mut self) {
        self.peak = [0.0; 2];
        self.peaks.iter_mut().for_each(|p| *p = 0.0);
        self.send_peaks.fill(0.0);
        self.gain_reduction_db = 0.0;
        self.insert_gain_reduction_db.iter_mut().for_each(|gr| *gr = 0.0);
        self.combined_gain_reduction_db = 0.0;
        self.console_activity = None;
    }

    pub(crate) fn measure(&mut self, bufs: &[Vec<f32>], frames: usize, gr: f32) {
        if self.peaks.len() != bufs.len() {
            self.peaks.resize(bufs.len(), 0.0);
        }
        for (p, b) in self.peaks.iter_mut().zip(bufs.iter()) {
            *p = peak(b.get(..frames).unwrap_or(&[]));
        }
        self.finish_peaks(gr);
    }

    /// Measure one block and keep the per-insert dynamics readings beside the aggregate.
    pub(crate) fn measure_inserts(&mut self, bufs: &[Vec<f32>], frames: usize, gr: f32, inserts: &[f32]) {
        self.measure(bufs, frames, gr);
        if self.insert_gain_reduction_db.len() != inserts.len() {
            self.insert_gain_reduction_db.resize(inserts.len(), 0.0);
        }
        self.insert_gain_reduction_db.copy_from_slice(inserts);
        self.combined_gain_reduction_db = inserts.iter().copied().filter(|value| value.is_finite()).sum::<f32>().max(0.0);
    }

    fn finish_peaks(&mut self, gr: f32) {
        let last = self.peaks.len().saturating_sub(1);
        self.peak = [self.peaks.first().copied().unwrap_or(0.0), self.peaks.get(1.min(last)).copied().unwrap_or(0.0)];
        self.gain_reduction_db = gr;
        self.combined_gain_reduction_db = gr.max(0.0);
    }
}

/// Delays the measured signal on the meter path only. The shared ring offset is advanced
/// once for the block, so transients on separate channels keep the same presentation time.
#[derive(Default)]
pub(super) struct MeterDelay {
    pub(super) frames: usize,
    offset: usize,
    rings: Vec<Vec<f32>>,
}

impl MeterDelay {
    pub(super) fn clear(&mut self) {
        self.offset = 0;
        for ring in &mut self.rings {
            ring.fill(0.0);
        }
    }

    pub(super) fn measure(&mut self, meter: &mut StripMeter, input: &[Vec<f32>], frames: usize, delay: usize) {
        if self.frames != delay || self.rings.len() != input.len() {
            self.offset = 0;
            self.frames = delay;
            self.rings.resize_with(input.len(), Vec::new);
            for ring in &mut self.rings {
                ring.resize(delay, 0.0);
                ring.fill(0.0);
            }
        }
        if delay == 0 {
            meter.measure(input, frames, 0.0);
            return;
        }
        meter.peaks.resize(input.len(), 0.0);
        let mut end = self.offset;
        for ((peak, ring), input) in meter.peaks.iter_mut().zip(&mut self.rings).zip(input) {
            let mut at = self.offset;
            *peak = 0.0;
            for frame in 0..frames {
                let sample = input.get(frame).copied().unwrap_or_default();
                *peak = finite_peak(*peak, std::mem::replace(&mut ring[at], sample));
                at += 1;
                if at == delay {
                    at = 0;
                }
            }
            end = at;
        }
        self.offset = end;
        meter.finish_peaks(0.0);
    }
}

#[inline]
pub(super) fn finite_peak(peak: f32, sample: f32) -> f32 {
    if sample.is_finite() { peak.max(sample.abs()) } else { peak }
}

/// The larger of two meter levels; a NaN (from a misbehaving plugin) never wins or sticks.
fn max_level(a: f32, b: f32) -> f32 {
    match (a.is_finite(), b.is_finite()) {
        (true, true) => a.max(b),
        (true, false) => a,
        (false, true) => b,
        (false, false) => 0.0,
    }
}

fn peak(x: &[f32]) -> f32 {
    soundcraft_dsp::offline::channel_peak(x)
}
