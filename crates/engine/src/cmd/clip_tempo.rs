//! Estimate a rhythmic clip's tempo from its source transients.

use super::{bad, clip::warp_original, clip_ids_param};
use crate::{Engine, Result};
use serde::Serialize;
use serde_json::{Value, json};
use soundcraft_model::{ClipId, Session, SourceAudio};
use std::sync::Arc;

const MAX_SECONDS: usize = 24;
const MAX_ANALYSIS_RATE: usize = 24_000;
const MAX_ANALYSIS_CHANNELS: usize = 8;

/// Original meter of a clip, independent of the project's conductor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ClipSourceMeter {
    pub numerator: u32,
    pub denominator: u32,
}

impl ClipSourceMeter {
    fn new(numerator: u32, denominator: u32) -> Option<Self> {
        ((1..=64).contains(&numerator) && (1..=64).contains(&denominator)).then_some(Self { numerator, denominator })
    }

    fn quarters_per_pulse(self) -> f64 {
        4.0 / f64::from(self.denominator)
    }
}

/// Analyzed bar boundaries and detected pulse positions, in the original source's sample domain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClipSourceBar {
    pub start: usize,
    pub end: usize,
    pub pulses: Vec<usize>,
}

/// A bounded, detached read of the original audio behind an Elastic clip.
#[derive(Debug, Clone)]
pub struct ClipTempoInput {
    audio: Arc<SourceAudio>,
    start: usize,
    end: usize,
    meter: Option<ClipSourceMeter>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClipTempoEstimate {
    pub bpm: Option<f64>,
    pub onsets: usize,
    pub meter: Option<ClipSourceMeter>,
    pub bars: Vec<ClipSourceBar>,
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
        let meter = declared_clip_meter(s, id);
        Some(Self { audio, start, end, meter })
    }

    /// Run the existing spectral detector on a bounded excerpt. Average each decimation block
    /// to reduce the analysis rate on high-rate sources without modifying playback PCM.
    pub fn estimate(&self) -> ClipTempoEstimate {
        let pulse = detect_pulse(&self.audio.buffer, self.start, self.end, self.meter);
        let bpm = pulse.bpm(self.meter);
        let bars = self
            .meter
            .zip(pulse.interval)
            .map_or_else(Vec::new, |(meter, interval)| self.source_bars(&pulse.onsets, interval * pulse.rate, pulse.factor, meter));
        ClipTempoEstimate { bpm, onsets: pulse.onsets.len(), meter: self.meter, bars }
    }

    fn source_bars(&self, onsets: &[usize], period: f64, decimation: usize, meter: ClipSourceMeter) -> Vec<ClipSourceBar> {
        let tolerance = period * 0.10;
        let Some(origin) = onsets.windows(2).find(|pair| ((pair[1] - pair[0]) as f64 - period).abs() <= tolerance).map(|pair| pair[0]) else {
            return Vec::new();
        };
        let mut slots = Vec::new();
        for &onset in onsets.iter().filter(|&&onset| onset >= origin) {
            let elapsed = (onset - origin) as f64;
            let slot = (elapsed / period).round() as usize;
            if (elapsed - slot as f64 * period).abs() <= tolerance && slots.last().is_none_or(|&(last, _)| last != slot) {
                slots.push((slot, onset));
            }
        }
        let beats = meter.numerator as usize;
        let to_source = |at: usize| self.start.saturating_add(at.saturating_mul(decimation));
        slots
            .chunk_by(|a, b| a.0 / beats == b.0 / beats)
            .filter_map(|group| {
                let &(first_slot, first_onset) = group.first()?;
                if !first_slot.is_multiple_of(beats) || group.len() != beats {
                    return None;
                }
                let expected_end = to_source(origin + ((first_slot + beats) as f64 * period).round() as usize);
                if expected_end > self.end.saturating_add((tolerance * decimation as f64) as usize) {
                    return None;
                }
                Some(ClipSourceBar {
                    start: to_source(first_onset),
                    end: expected_end.min(self.end),
                    pulses: group.iter().map(|&(_, onset)| to_source(onset)).collect(),
                })
            })
            .collect()
    }
}

/// Estimate the tempo of original disk audio without inserting it into a session.
pub(crate) fn workspace_source_tempo(audio: &craft_audio::AudioBuffer) -> Option<f64> {
    if audio.sample_rate == 0 {
        return None;
    }
    let end = audio.frames().min((audio.sample_rate as usize).saturating_mul(MAX_SECONDS));
    detect_pulse(audio, 0, end, None).bpm(None)
}

struct DetectedPulse {
    onsets: Vec<usize>,
    rate: f64,
    factor: usize,
    interval: Option<f64>,
}

impl DetectedPulse {
    fn bpm(&self, meter: Option<ClipSourceMeter>) -> Option<f64> {
        self.interval.map(|interval| meter.map_or(1.0, ClipSourceMeter::quarters_per_pulse) * 60.0 / interval)
    }
}

fn detect_pulse(audio: &craft_audio::AudioBuffer, start: usize, end: usize, meter: Option<ClipSourceMeter>) -> DetectedPulse {
    let rate = audio.sample_rate as usize;
    let factor = rate.div_ceil(MAX_ANALYSIS_RATE);
    let rate = rate as f64 / factor as f64;
    // Declared loop bars may begin on the very first source sample. Give the spectral
    // detector some leading silence to detect that edge, then return original coordinates.
    let preamble = if meter.is_some() { (rate * 0.1) as usize } else { 0 };
    let channels: Vec<Vec<f32>> = audio
        .channels
        .iter()
        .take(MAX_ANALYSIS_CHANNELS)
        .filter_map(|channel| channel.get(start..end.min(channel.len())))
        .map(|channel| {
            std::iter::repeat_n(0.0, preamble)
                .chain(channel.chunks_exact(factor).map(|block| block.iter().copied().sum::<f32>() / factor as f32))
                .collect()
        })
        .collect();
    let onsets = soundcraft_dsp::offline::detect_transients(&channels, rate as f32, 0.5);
    let edge = (rate * 0.005) as usize;
    let onsets: Vec<_> = onsets.into_iter().filter(|at| at.saturating_add(edge) >= preamble).map(|at| at.saturating_sub(preamble)).collect();
    let duration_scale = meter.map_or(1.0, ClipSourceMeter::quarters_per_pulse);
    let interval = pulse_interval(&onsets, rate, duration_scale);
    DetectedPulse { onsets, rate, factor, interval }
}

/// Find a dominant cluster of successive attacks. A rhythm needs at least four consistent beat
/// intervals. Sparse, irregular, or strongly ambiguous passages have insufficient evidence.
fn pulse_interval(onsets: &[usize], rate: f64, quarters_per_pulse: f64) -> Option<f64> {
    let total = onsets.len().saturating_sub(1);
    let min_seconds = 60.0 * quarters_per_pulse / 240.0;
    let max_seconds = 60.0 * quarters_per_pulse / 40.0;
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
    Some((intervals[start + count / 2] + intervals[start + (count - 1) / 2]) * 0.5)
}

fn declaration_key(clip: ClipId) -> String {
    format!("clip.bpm.{}", clip.0)
}

/// The authored source tempo used by Conform to Tempo, independently of any measured estimate.
pub fn declared_clip_tempo(s: &Session, clip: ClipId) -> Option<f64> {
    s.edit.values.get(&declaration_key(clip)).copied().filter(|value| valid_declared_tempo(*value))
}

pub(super) fn store_declaration(s: &mut Session, clip: ClipId, bpm: Option<f64>) {
    let key = declaration_key(clip);
    if let Some(value) = bpm {
        s.edit.values.insert(key, value);
    } else {
        s.edit.values.remove(&key);
    }
}

pub fn valid_declared_tempo(value: f64) -> bool {
    (5.0..=1000.0).contains(&value)
}

pub(super) fn declare(e: &mut Engine, p: &Value) -> Result<Value> {
    let command = "clip.set_source_tempo";
    let clip = selected_audio_clip(e, p, command)?;
    if let Some(value) = p.get("bpm") {
        let bpm = if value.is_null() {
            None
        } else {
            Some(value.as_f64().filter(|bpm| valid_declared_tempo(*bpm)).ok_or_else(|| bad(command, "source tempo must be 5..1000 BPM"))?)
        };
        if declared_clip_tempo(e.session(), clip) != bpm {
            store_declaration(e.session_mut(), clip, bpm);
        }
    }
    Ok(json!({"clip": clip.0, "bpm": declared_clip_tempo(e.session(), clip)}))
}

fn meter_keys(clip: ClipId) -> (String, String) {
    (format!("clip.source_meter.{}.numerator", clip.0), format!("clip.source_meter.{}.denominator", clip.0))
}

pub fn declared_clip_meter(s: &Session, clip: ClipId) -> Option<ClipSourceMeter> {
    let (numerator, denominator) = meter_keys(clip);
    let numerator = *s.edit.values.get(&numerator)?;
    let denominator = *s.edit.values.get(&denominator)?;
    if numerator.fract() != 0.0 || denominator.fract() != 0.0 {
        return None;
    }
    ClipSourceMeter::new(numerator as u32, denominator as u32)
}

pub(super) fn declare_meter(e: &mut Engine, p: &Value) -> Result<Value> {
    let command = "clip.set_source_meter";
    let clip = selected_audio_clip(e, p, command)?;
    if let Some(value) = p.get("meter") {
        let meter = if value.is_null() {
            None
        } else {
            let parse = |name: &str| value.get(name).and_then(Value::as_u64).and_then(|number| u32::try_from(number).ok());
            Some(
                parse("numerator")
                    .zip(parse("denominator"))
                    .and_then(|(n, d)| ClipSourceMeter::new(n, d))
                    .ok_or_else(|| bad(command, "source meter numerator and denominator must each be an integer from 1 to 64"))?,
            )
        };
        if declared_clip_meter(e.session(), clip) != meter {
            let (numerator, denominator) = meter_keys(clip);
            let values = &mut e.session_mut().edit.values;
            if let Some(meter) = meter {
                values.insert(numerator, f64::from(meter.numerator));
                values.insert(denominator, f64::from(meter.denominator));
            } else {
                values.remove(&numerator);
                values.remove(&denominator);
            }
        }
    }
    Ok(json!({"clip": clip.0, "meter": declared_clip_meter(e.session(), clip)}))
}

fn selected_audio_clip(e: &Engine, p: &Value, command: &str) -> Result<ClipId> {
    clip_ids_param(e, p)
        .into_iter()
        .find(|id| e.session().find_clip(*id).is_some_and(|(_, clip)| clip.is_audio()))
        .ok_or_else(|| bad(command, "select an audio clip"))
}

pub(super) fn run(e: &mut Engine, p: &Value) -> Result<Value> {
    let command = "clip.source_tempo";
    let id = selected_audio_clip(e, p, command)?;
    let analysis = ClipTempoInput::from_clip(e.session(), id).map(|input| input.estimate());
    let bpm = analysis.as_ref().and_then(|estimate| estimate.bpm);
    let status = if bpm.is_some() {
        "estimated"
    } else if analysis.is_none() {
        "unavailable"
    } else {
        "insufficient_evidence"
    };
    Ok(json!({
        "clip": id.0,
        "bpm": bpm,
        "onsets": analysis.as_ref().map(|estimate| estimate.onsets),
        "status": status,
        "source_meter": declared_clip_meter(e.session(), id),
        "source_bars": analysis.as_ref().map_or(&[][..], |estimate| estimate.bars.as_slice())
    }))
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

    #[test]
    fn source_tempo_correction_conforms_to_beats_and_preserves_original_pcm() {
        let mut s = Session::default();
        let rate = s.sample_rate.hz() as i64;
        let beat = rate / 2;
        let source_beat = rate * 2 / 3; // 90 BPM
        let mut samples = vec![0.0; (source_beat * 4) as usize];
        for i in 0..4 {
            let start = (i * source_beat) as usize;
            samples[start..start + 32].fill(0.5);
        }
        let id = source_clip(&mut s, "Original 90 BPM", samples.clone());
        let start = s.tempo.tick_to_samples(3840, s.sample_rate);
        let (track, clip) = s.find_clip(id).unwrap();
        let source = clip.source().unwrap();
        s.find_clip_mut(id).unwrap().start = start;
        let mut e = Engine::new(s);

        let conform = |e: &mut Engine| e.execute("clip.conform_to_tempo", &json!({"clip": id.0})).unwrap();
        let pulse_offsets = |e: &Engine| {
            let clip = e.session().find_clip(id).unwrap().1;
            let audio = soundcraft_mix::render_clips(e.session(), track, clip.range());
            audio[0]
                .iter()
                .enumerate()
                .filter_map(|(i, sample)| (*sample >= 0.4 && (i == 0 || audio[0][i - 1] < 0.4)).then_some(i as i64))
                .collect::<Vec<_>>()
        };

        e.execute("clip.set_source_tempo", &json!({"clip": id.0, "bpm": 100.0})).unwrap();
        conform(&mut e);
        assert_ne!(pulse_offsets(&e), [0, beat, 2 * beat, 3 * beat]);
        let wrong = e.session().find_clip(id).unwrap().1.clone();
        e.execute("clip.set_source_tempo", &json!({"clip": id.0, "bpm": 90.0})).unwrap();
        assert_eq!(e.session().find_clip(id).unwrap().1, &wrong);
        assert_eq!(e.execute("clip.set_source_tempo", &json!({"clip": id.0})).unwrap()["bpm"], 90.0);

        let result = conform(&mut e);
        assert_eq!(result["clips"][0]["stretch"], 0.75);
        let aligned = e.session().find_clip(id).unwrap().1;
        assert_eq!((aligned.start, aligned.length, aligned.source()), (start, 4 * beat, Some(source)));
        assert_eq!(pulse_offsets(&e), [0, beat, 2 * beat, 3 * beat]);
        assert_eq!(e.session().pool.get(source).unwrap().channel(0).unwrap(), samples);

        let dir = std::env::temp_dir().join(format!("sc-declared-clip-tempo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("original.scraft");
        e.execute("session.save_as", &json!({"path": path})).unwrap();
        let mut reopened = Engine::default();
        reopened.execute("session.open", &json!({"path": path})).unwrap();
        assert_eq!(reopened.execute("clip.set_source_tempo", &json!({"clip": id.0})).unwrap()["bpm"], 90.0);
        assert_eq!(pulse_offsets(&reopened), [0, beat, 2 * beat, 3 * beat]);
        assert_eq!(reopened.session().pool.get(source).unwrap().channel(0).unwrap(), samples);

        reopened.execute("track.elastic", &json!({"track": track, "algorithm": "polyphonic"})).unwrap();
        conform(&mut reopened);
        let rendered = reopened.session().find_clip(id).unwrap().1;
        assert_eq!((rendered.start, rendered.length, rendered.stretch), (start, 4 * beat, 1.0));
        assert_ne!(rendered.source(), Some(source));
        assert_eq!(warp_original(reopened.session(), id), Some((source, 0, 4 * source_beat)));
        reopened.execute("clip.set_source_tempo", &json!({"clip": id.0, "bpm": 100.0})).unwrap();
        conform(&mut reopened);
        let second = reopened.session().find_clip(id).unwrap().1;
        assert_eq!(second.length, soundcraft_time::to_samples(4.0 * source_beat as f64 * 100.0 / 120.0));
        assert_eq!(warp_original(reopened.session(), id), Some((source, 0, 4 * source_beat)));
        assert_eq!(reopened.session().pool.get(source).unwrap().channel(0).unwrap(), samples);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn seven_eighth_source_meter_groups_real_onsets_and_keeps_project_meter() {
        let mut s = Session::default();
        let rate = s.sample_rate.hz() as usize;
        let pulse = rate / 3;
        let offset = rate / 8;
        let mut samples = vec![0.0; offset + pulse * 7];
        for hit in 0..7 {
            let start = offset + hit * pulse;
            samples[start..start + 96].fill(0.5);
        }
        let id = source_clip(&mut s, "Seven eighths", samples.clone());
        let project_map = s.tempo.clone();
        let start = s.tempo.tick_to_samples(3840, s.sample_rate);
        let (track, clip) = s.find_clip(id).unwrap();
        let source = clip.source().unwrap();
        let clip = s.find_clip_mut(id).unwrap();
        clip.content = soundcraft_model::ClipContent::Audio { source, offset: offset as i64 };
        clip.start = start;
        clip.length = (pulse * 7) as i64;
        let mut e = Engine::new(s);

        let declare = |e: &mut Engine, numerator, denominator| {
            e.execute("clip.set_source_meter", &json!({"clip": id.0, "meter": {"numerator": numerator, "denominator": denominator}})).unwrap()
        };
        let analyze = |e: &mut Engine| e.execute("clip.source_tempo", &json!({"clip": id.0})).unwrap();
        declare(&mut e, 4, 4);
        let straight = analyze(&mut e);
        assert!((straight["bpm"].as_f64().unwrap() - 180.0).abs() < 0.3);
        assert_eq!(straight["source_bars"].as_array().unwrap().len(), 1);
        assert_eq!(straight["source_bars"][0]["pulses"].as_array().unwrap().len(), 4);

        declare(&mut e, 7, 8);
        let dir = std::env::temp_dir().join(format!("sc-source-meter-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("source-meter.scraft");
        e.execute("session.save_as", &json!({"path": path})).unwrap();
        let mut reopened = Engine::default();
        reopened.execute("session.open", &json!({"path": path})).unwrap();
        let estimate = analyze(&mut reopened);
        assert_eq!(estimate["source_meter"], json!({"numerator": 7, "denominator": 8}));
        assert_eq!(estimate["source_bars"].as_array().unwrap().len(), 1);
        let bar = &estimate["source_bars"][0];
        let near = |value: &Value, expected: usize| value.as_u64().unwrap().abs_diff(expected as u64) < 64;
        assert!(near(&bar["start"], offset), "{estimate}");
        assert!(near(&bar["end"], offset + pulse * 7), "{estimate}");
        let pulses = bar["pulses"].as_array().unwrap();
        assert_eq!(pulses.len(), 7);
        assert!(pulses.iter().enumerate().all(|(i, pos)| near(pos, offset + i * pulse)), "{estimate}");

        let bpm = estimate["bpm"].as_f64().unwrap();
        assert!((bpm - 90.0).abs() < 0.15);
        reopened.execute("clip.conform_to_tempo", &json!({"clip": id.0, "source_bpm": bpm})).unwrap();
        let conformed = reopened.session().find_clip(id).unwrap().1;
        let rendered = soundcraft_mix::render_clips(reopened.session(), track, conformed.range());
        let attacks: Vec<_> =
            rendered[0].iter().enumerate().filter(|&(i, sample)| *sample >= 0.4 && (i == 0 || rendered[0][i - 1] < 0.4)).map(|(i, _)| i).collect();
        assert_eq!(attacks.len(), 7);
        assert!(attacks.iter().enumerate().all(|(i, &pos)| pos.abs_diff(i * rate / 4) < 64));
        assert_eq!(reopened.session().tempo, project_map);
        assert_eq!(reopened.session().pool.get(source).unwrap().channel(0).unwrap(), samples);
        let _ = std::fs::remove_dir_all(dir);
    }
}
