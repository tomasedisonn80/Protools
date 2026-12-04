use super::{MAX_CHANNELS, Shared};
use soundcraft_dsp::{MIN_DB, meter::LoudnessMeter};
use soundcraft_model::{ChannelFormat, Speaker};

/// A main-output measurement before device fold-down, clipping or independent audition audio.
/// The three loudness values are in LUFS. True peak is the maximum since reset in dBTP.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize)]
pub struct LoudnessReading {
    pub momentary: Option<f32>,
    pub short_term: Option<f32>,
    pub integrated: Option<f32>,
    pub true_peak: Option<f32>,
}

const HISTORY_CAPACITY: usize = 600;

/// One reading and peak from a 100 ms interval on the main output.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize)]
pub struct LoudnessPoint {
    pub elapsed_frames: u64,
    pub momentary: Option<f32>,
    pub short_term: Option<f32>,
    pub integrated: Option<f32>,
    pub true_peak: Option<f32>,
    pub true_peak_frame: Option<u64>,
}

/// Up to one minute of the main mix, with times in frames since the last reset.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct LoudnessHistory {
    pub sample_rate: u32,
    pub points: Vec<LoudnessPoint>,
}

#[derive(Default)]
pub(crate) struct Published {
    pub(crate) generation: u64,
    pub(crate) reading: LoudnessReading,
    pub(crate) history: HistoryRing,
}

/// Storage is fixed at construction. Publishing only copies samples into an equally sized ring.
pub(crate) struct HistoryRing {
    points: Box<[LoudnessPoint]>,
    rate: u32,
    next: usize,
    len: usize,
}

impl Default for HistoryRing {
    fn default() -> Self {
        Self { points: vec![LoudnessPoint::default(); HISTORY_CAPACITY].into_boxed_slice(), rate: 0, next: 0, len: 0 }
    }
}

impl HistoryRing {
    fn push(&mut self, point: LoudnessPoint) {
        self.points[self.next] = point;
        self.next = (self.next + 1) % HISTORY_CAPACITY;
        self.len = (self.len + 1).min(HISTORY_CAPACITY);
    }

    fn clear(&mut self, rate: u32) {
        self.rate = rate;
        self.next = 0;
        self.len = 0;
    }

    fn copy_from(&mut self, other: &Self) {
        self.points.copy_from_slice(&other.points);
        self.rate = other.rate;
        self.next = other.next;
        self.len = other.len;
    }

    pub(crate) fn snapshot(&self) -> LoudnessHistory {
        let first = (self.next + HISTORY_CAPACITY - self.len) % HISTORY_CAPACITY;
        let points = (0..self.len).map(|index| self.points[(first + index) % HISTORY_CAPACITY]).collect();
        LoudnessHistory { sample_rate: self.rate, points }
    }
}

pub(crate) struct Measurement {
    meter: LoudnessMeter,
    format: ChannelFormat,
    intervals: u64,
    elapsed_frames: u64,
    interval_start: u64,
    history: HistoryRing,
    generation: u64,
    reading: LoudnessReading,
    dirty: bool,
}

impl Measurement {
    pub(crate) fn new(rate: f32, format: ChannelFormat) -> Self {
        let mut measurement = Self {
            meter: LoudnessMeter::new(rate, MAX_CHANNELS),
            format,
            intervals: 0,
            elapsed_frames: 0,
            interval_start: 0,
            history: HistoryRing::default(),
            generation: 0,
            reading: LoudnessReading::default(),
            dirty: false,
        };
        measurement.set_weights();
        measurement.history.clear(rate as u32);
        measurement
    }

    fn set_weights(&mut self) {
        for channel in 0..self.format.channels() {
            let weight = match self.format.speakers().get(channel) {
                Some(Speaker::Lfe) => 0.0,
                Some(Speaker::Ls | Speaker::Rs | Speaker::Cs | Speaker::Lss | Speaker::Rss | Speaker::Lrs | Speaker::Rrs) => 1.41,
                _ => 1.0,
            };
            self.meter.set_channel_weight(channel, weight);
        }
    }

    pub(crate) fn configure(&mut self, rate: f32, format: ChannelFormat) {
        if format != self.format || (rate - self.meter.sample_rate()).abs() > 0.5 {
            self.format = format;
            self.meter.set_sample_rate(rate);
            self.set_weights();
            self.clear_reading();
        }
    }

    fn clear_reading(&mut self) {
        self.intervals = 0;
        self.elapsed_frames = 0;
        self.interval_start = 0;
        self.history.clear(self.meter.sample_rate() as u32);
        self.reading = LoudnessReading::default();
        self.dirty = true;
    }

    pub(crate) fn sync_reset(&mut self, generation: u64) {
        if generation != self.generation {
            self.generation = generation;
            self.meter.reset();
            self.clear_reading();
        }
    }

    pub(crate) fn process(&mut self, audio: &[Vec<f32>], frames: usize) {
        let mut from = 0;
        while from < frames {
            let next = self.meter.frames_until_reading();
            let count = next.min(frames - from);
            self.meter.process_range(audio, from..from + count);
            from += count;
            self.elapsed_frames = self.elapsed_frames.saturating_add(count as u64);
            if count == next {
                self.intervals = self.intervals.saturating_add(1);
                self.reading = LoudnessReading {
                    momentary: measured(self.meter.momentary_lufs()),
                    short_term: (self.intervals >= 30).then(|| measured(self.meter.short_term_lufs())).flatten(),
                    integrated: measured(self.meter.integrated_lufs()),
                    true_peak: measured(self.meter.true_peak_db()),
                };
                let (peak_offset, peak) = self.meter.take_true_peak_interval();
                let peak = measured(peak);
                self.history.push(LoudnessPoint {
                    elapsed_frames: self.elapsed_frames,
                    momentary: self.reading.momentary,
                    short_term: self.reading.short_term,
                    integrated: self.reading.integrated,
                    true_peak: peak,
                    true_peak_frame: peak.map(|_| self.interval_start.saturating_add(peak_offset as u64)),
                });
                self.interval_start = self.elapsed_frames;
                self.dirty = true;
            }
        }
    }

    pub(crate) fn publish(&mut self, shared: &Shared) {
        if self.dirty
            && let Ok(mut reading) = shared.loudness.try_lock()
        {
            reading.generation = self.generation;
            reading.reading = self.reading;
            reading.history.copy_from(&self.history);
            self.dirty = false;
        }
    }
}

fn measured(db: f32) -> Option<f32> {
    (db.is_finite() && db > MIN_DB).then_some(db)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AudioState, Cmd, Session, channel};
    use craft_audio::AudioBuffer;
    use soundcraft_model::{Clip, SourceAudio, SourceId, TrackKind};
    use soundcraft_time::SampleRate;
    use std::sync::Arc;

    #[test]
    fn live_main_output_tracks_loudness_windows_across_a_level_change_and_reset() {
        let rate = SampleRate::new(8_000).unwrap();
        let mut session = Session::new("Generated loudness fixture", rate);
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, None);
        // Original synthetic PCM. The same tone drops in level after three measured seconds.
        let mut audio: Vec<_> = (0..32_000)
            .map(|frame| {
                let gain = if frame < 24_000 { 0.4 } else { 0.05 };
                gain * (std::f32::consts::TAU * (frame % 8) as f32 / 8.0).sin()
            })
            .collect();
        let peak_sample = 30_212;
        audio[peak_sample] = 0.97;
        let source = SourceId(session.alloc());
        session.pool.insert(source, Arc::new(SourceAudio::new(AudioBuffer { sample_rate: rate.hz(), channels: vec![audio.clone(), audio] })));
        let clip = Clip::audio(session.new_clip_id(), "Level step", source, 0, 0, 32_000);
        session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
        let shared = Arc::new(Shared::default());
        let (send, receive) = channel();
        let mut state = AudioState::new(receive, Arc::clone(&shared), Arc::new(session), rate.as_f64(), channel().0);
        send.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
        let mut out = [0.0; 800];
        for _ in 0..8 {
            state.fill(&mut out, 2);
        }
        let first = shared.loudness.lock().unwrap().reading;
        assert!(first.momentary.is_some());
        assert!(first.short_term.is_none(), "the three-second window has not filled");

        for _ in 8..60 {
            state.fill(&mut out, 2);
        }
        let loud = shared.loudness.lock().unwrap().reading;
        assert!((loud.momentary.unwrap() - loud.short_term.unwrap()).abs() < 0.3);
        for _ in 0..10 {
            state.fill(&mut out, 2);
        }
        let quieter = shared.loudness.lock().unwrap().reading;
        assert!(quieter.momentary.unwrap() < loud.momentary.unwrap() - 12.0);
        assert!(quieter.short_term.unwrap() > quieter.momentary.unwrap() + 8.0);
        assert!(quieter.integrated.unwrap() > quieter.short_term.unwrap());

        for _ in 0..8 {
            state.fill(&mut out, 2);
        }
        let history = shared.loudness.lock().unwrap().history.snapshot();
        assert_eq!(history.sample_rate, rate.hz());
        assert!(history.points.windows(2).all(|w| w[0].elapsed_frames < w[1].elapsed_frames));
        let peak =
            history.points.iter().filter(|p| p.true_peak.is_some()).max_by(|a, b| a.true_peak.unwrap().total_cmp(&b.true_peak.unwrap())).unwrap();
        let at = peak.true_peak_frame.unwrap();
        assert!(at.abs_diff(peak_sample as u64) <= 8, "peak was measured at {at}");
        assert!(peak.true_peak.unwrap() > loud.true_peak.unwrap() + 4.0, "peak event was lost between polls");

        send.send(Cmd::Stop).unwrap();
        shared.loudness_reset.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        state.fill(&mut out, 2);
        let reset = shared.loudness.lock().unwrap();
        assert_eq!(reset.generation, 1);
        assert_eq!(reset.reading, LoudnessReading::default());
        assert!(reset.history.snapshot().points.is_empty());
    }

    #[test]
    fn loudness_history_retains_only_its_latest_minute_in_sample_order() {
        let mut ring = HistoryRing::default();
        ring.clear(48_000);
        let frames_per_interval = 4_800;
        let offsets = 19;
        for i in 1..=HISTORY_CAPACITY + offsets {
            ring.push(LoudnessPoint { elapsed_frames: (i * frames_per_interval) as u64, ..Default::default() });
        }
        let history = ring.snapshot();
        assert_eq!(history.points.len(), HISTORY_CAPACITY);
        assert_eq!(history.points.first().unwrap().elapsed_frames, ((offsets + 1) * frames_per_interval) as u64);
        assert_eq!(history.points.last().unwrap().elapsed_frames, ((HISTORY_CAPACITY + offsets) * frames_per_interval) as u64);
        assert!(history.points.windows(2).all(|w| w[1].elapsed_frames - w[0].elapsed_frames == frames_per_interval as u64));
    }
}
