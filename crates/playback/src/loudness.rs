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

pub(crate) struct Measurement {
    meter: LoudnessMeter,
    format: ChannelFormat,
    intervals: u64,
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
            generation: 0,
            reading: LoudnessReading::default(),
            dirty: false,
        };
        measurement.set_weights();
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
            if count == next {
                self.intervals = self.intervals.saturating_add(1);
                self.reading = LoudnessReading {
                    momentary: measured(self.meter.momentary_lufs()),
                    short_term: (self.intervals >= 30).then(|| measured(self.meter.short_term_lufs())).flatten(),
                    integrated: measured(self.meter.integrated_lufs()),
                    true_peak: measured(self.meter.true_peak_db()),
                };
                self.dirty = true;
            }
        }
    }

    pub(crate) fn publish(&mut self, shared: &Shared) {
        if self.dirty
            && let Ok(mut reading) = shared.loudness.try_lock()
        {
            *reading = (self.generation, self.reading);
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
        let audio: Vec<_> = (0..32_000)
            .map(|frame| {
                let gain = if frame < 24_000 { 0.4 } else { 0.05 };
                gain * (std::f32::consts::TAU * (frame % 8) as f32 / 8.0).sin()
            })
            .collect();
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
        let first = shared.loudness.lock().unwrap().1;
        assert!(first.momentary.is_some());
        assert!(first.short_term.is_none(), "the three-second window has not filled");

        for _ in 8..60 {
            state.fill(&mut out, 2);
        }
        let loud = shared.loudness.lock().unwrap().1;
        assert!((loud.momentary.unwrap() - loud.short_term.unwrap()).abs() < 0.3);
        for _ in 0..10 {
            state.fill(&mut out, 2);
        }
        let quieter = shared.loudness.lock().unwrap().1;
        assert!(quieter.momentary.unwrap() < loud.momentary.unwrap() - 12.0);
        assert!(quieter.short_term.unwrap() > quieter.momentary.unwrap() + 8.0);
        assert!(quieter.integrated.unwrap() > quieter.short_term.unwrap());

        send.send(Cmd::Stop).unwrap();
        shared.loudness_reset.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        state.fill(&mut out, 2);
        let (generation, reset) = *shared.loudness.lock().unwrap();
        assert_eq!(generation, 1);
        assert_eq!(reset, LoudnessReading::default());
    }
}
