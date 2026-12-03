//! Estimate a rhythmic clip's tempo from its source transients.

use super::{bad, clip::warp_original, clip_ids_param};
use crate::{Engine, Result};
use serde_json::{Value, json};
use soundcraft_model::{ClipId, Session, SourceAudio};
use std::sync::Arc;

const MAX_SECONDS: usize = 24;
const MAX_ANALYSIS_RATE: usize = 24_000;
const MAX_ANALYSIS_CHANNELS: usize = 8;

/// A bounded, detached read of the original audio behind an Elastic clip.
#[derive(Debug, Clone)]
pub struct ClipTempoInput {
    audio: Arc<SourceAudio>,
    start: usize,
    end: usize,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClipTempoEstimate {
    pub bpm: Option<f64>,
    pub onsets: usize,
}

impl ClipTempoInput {
    /// Capture only the clip's original source span. A saved Elastic render can have a very
    /// different rate from the unwarped material referenced by Remove Warp.
    pub fn from_clip(s: &Session, id: ClipId) -> Option<Self> {
        let (_, clip) = s.find_clip(id)?;
        let source_span = warp_original(s, id).or_else(|| {
            let ratio = if clip.stretch.is_finite() && clip.stretch > 0.0 { clip.stretch } else { 1.0 };
            let length = soundcraft_time::to_samples(clip.length as f64 / ratio);
            Some((clip.source()?, clip.source_offset(), length))
        })?;
        let (source, offset, length) = source_span;
        let audio = Arc::clone(s.pool.get(source)?);
        let rate = usize::try_from(audio.buffer.sample_rate).ok().filter(|rate| *rate > 0)?;
        let start = usize::try_from(offset.max(0)).ok()?;
        let source_end = usize::try_from(offset.saturating_add(length.max(0)).max(0)).unwrap_or(usize::MAX);
        let end = source_end.min(start.saturating_add(rate.saturating_mul(MAX_SECONDS))).min(audio.frames());
        Some(Self { audio, start, end })
    }

    /// Run the existing spectral detector on a bounded excerpt. Average each decimation block
    /// to reduce the analysis rate on high-rate sources without modifying playback PCM.
    pub fn estimate(&self) -> ClipTempoEstimate {
        let rate = self.audio.buffer.sample_rate as usize;
        let factor = rate.div_ceil(MAX_ANALYSIS_RATE);
        let rate = rate as f64 / factor as f64;
        let channels: Vec<Vec<f32>> = self
            .audio
            .buffer
            .channels
            .iter()
            .take(MAX_ANALYSIS_CHANNELS)
            .filter_map(|channel| channel.get(self.start..self.end.min(channel.len())))
            .map(|channel| channel.chunks_exact(factor).map(|block| block.iter().copied().sum::<f32>() / factor as f32).collect())
            .collect();
        let onsets = soundcraft_dsp::offline::detect_transients(&channels, rate as f32, 0.5);
        ClipTempoEstimate { bpm: periodic_tempo(&onsets, rate), onsets: onsets.len() }
    }
}

/// Find a dominant cluster of successive attacks. A rhythm needs at least four consistent beat
/// intervals. Sparse, irregular, or strongly ambiguous passages have insufficient evidence.
fn periodic_tempo(onsets: &[usize], rate: f64) -> Option<f64> {
    let total = onsets.len().saturating_sub(1);
    let min_seconds = 60.0 / 240.0;
    let max_seconds = 60.0 / 40.0;
    let mut intervals: Vec<_> =
        onsets.windows(2).map(|pair| (pair[1] - pair[0]) as f64 / rate).filter(|interval| (min_seconds..=max_seconds).contains(interval)).collect();
    intervals.sort_by(f64::total_cmp);
    let (start, end) = intervals
        .iter()
        .enumerate()
        .map(|(start, &interval)| (start, intervals.partition_point(|&value| value <= interval * 1.08)))
        .max_by_key(|(start, end)| end - start)?;
    let count = end - start;
    if count < 4 || count * 3 < total * 2 {
        return None;
    }
    let median = (intervals[start + count / 2] + intervals[start + (count - 1) / 2]) * 0.5;
    Some(60.0 / median)
}

pub(super) fn run(e: &mut Engine, p: &Value) -> Result<Value> {
    let command = "clip.source_tempo";
    let id = clip_ids_param(e, p)
        .into_iter()
        .find(|id| e.session().find_clip(*id).is_some_and(|(_, clip)| clip.is_audio()))
        .ok_or_else(|| bad(command, "select an audio clip"))?;
    let analysis = ClipTempoInput::from_clip(e.session(), id).map(|input| input.estimate());
    let bpm = analysis.and_then(|estimate| estimate.bpm);
    let status = if bpm.is_some() {
        "estimated"
    } else if analysis.is_none() {
        "unavailable"
    } else {
        "insufficient_evidence"
    };
    Ok(json!({"clip": id.0, "bpm": bpm, "onsets": analysis.map(|estimate| estimate.onsets), "status": status}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_audio::AudioBuffer;
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};

    fn source_clip(s: &mut Session, name: &str, samples: Vec<f32>) -> ClipId {
        let len = samples.len() as i64;
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(name));
        let source = crate::io::add_source(s, name, AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![samples] }, None, FileFormat::Wav);
        let clip = s.new_clip_id();
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::audio(clip, name, source, 0, 1200, len));
        clip
    }

    fn clicks(rate: usize, bpm: f64) -> Vec<f32> {
        let period = (rate as f64 * 60.0 / bpm).round() as usize;
        let mut samples = vec![0.0; period * 9];
        for hit in 0..8 {
            let start = rate / 8 + hit * period;
            for frame in 0..rate / 350 {
                let amplitude = 1.0 - frame as f32 / (rate / 350) as f32;
                samples[start + frame] = amplitude * (frame as f32 * 0.83).sin();
            }
        }
        samples
    }

    #[test]
    fn estimates_two_original_click_tempos_and_rejects_a_steady_tone() {
        let mut s = Session::default();
        let rate = s.sample_rate.hz() as usize;
        let slow = source_clip(&mut s, "Slow clicks", clicks(rate, 90.0));
        let fast = source_clip(&mut s, "Fast clicks", clicks(rate, 144.0));
        let tone = (0..rate * 4).map(|frame| (frame as f32 * 997.0 * std::f32::consts::TAU / rate as f32).sin() * 0.6).collect();
        let tone = source_clip(&mut s, "Steady tone", tone);

        let mut e = Engine::new(s);
        let original = e.session().clone();
        let revision = e.revision;
        let read = |e: &mut Engine, clip: ClipId| e.execute("clip.source_tempo", &json!({"clip": clip})).unwrap();
        for (clip, expected) in [(slow, 90.0), (fast, 144.0)] {
            let result = read(&mut e, clip);
            assert_eq!(result["status"], "estimated");
            assert!((result["bpm"].as_f64().unwrap() - expected).abs() < 1.0, "{result}");
            assert!(result["onsets"].as_u64().unwrap() >= 5);
        }
        let result = read(&mut e, tone);
        assert_eq!(result["status"], "insufficient_evidence");
        assert!(result["bpm"].is_null());
        assert!(e.session() == &original, "source analysis should leave the session unchanged");
        assert_eq!(e.revision, revision);
        assert!(!e.can_undo());

        let (track, clip) = e.session().find_clip(fast).unwrap();
        let source = clip.source().unwrap();
        e.execute("track.elastic", &json!({"track": track, "algorithm": "polyphonic"})).unwrap();
        e.execute("clip.elastic_properties", &json!({"clip": fast, "ratio": 1.5})).unwrap();
        assert_ne!(e.session().find_clip(fast).unwrap().1.source(), Some(source));
        let warped = e.session().clone();
        let result = read(&mut e, fast);
        assert!((result["bpm"].as_f64().unwrap() - 144.0).abs() < 1.0);
        assert!(e.session() == &warped, "analyzing the original source must preserve the warped clip");
    }
}
