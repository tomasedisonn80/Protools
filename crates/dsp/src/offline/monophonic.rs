use super::{MAX_OFFLINE_SAMPLES, max_len, time_stretch};
use crate::{pitch_detect::yin, util::sane_sr};
use std::f32::consts::PI;

/// Pitch-synchronous overlap-add for a single voiced line. The period is estimated at the mapped
/// source time. The grains retain the source waveform and every channel uses the same marks.
pub fn stretch_monophonic(channels: &[Vec<f32>], ratio: f64, sample_rate: f32) -> Vec<Vec<f32>> {
    let len = max_len(channels);
    let ratio = if ratio.is_finite() { ratio.clamp(0.1, 10.0) } else { 1.0 };
    let out_len = ((len as f64 * ratio).round() as usize).min(MAX_OFFLINE_SAMPLES);
    if (ratio - 1.0).abs() < 1e-9 || out_len == 0 {
        return time_stretch(channels, ratio, sample_rate);
    }
    let Some(analysis) = Analysis::new(channels, sample_rate) else { return time_stretch(channels, ratio, sample_rate) };
    let mut out = vec![vec![0.0; out_len]; channels.len()];
    let mut weights = vec![0.0; out_len];
    render_voiced(channels, &analysis, len, &mut out, &mut weights);
    finish(channels, ratio, sample_rate, &mut out, &weights);
    out
}

struct Analysis {
    step: usize,
    hop: usize,
    periods: Vec<Option<f32>>,
    marks: Vec<usize>,
}

impl Analysis {
    fn new(channels: &[Vec<f32>], sr: f32) -> Option<Self> {
        let sr = sane_sr(sr);
        let step = ((sr / 12_000.0).round() as usize).max(1);
        let rate = sr / step as f32;
        // Follow the channel with the most energy. Averaging channels would cancel some stereo
        // recordings or compare unrelated phases. Rendering still takes each channel separately.
        let guide = channels.iter().max_by(|a, b| guide_energy(a).total_cmp(&guide_energy(b)))?;
        let guide: Vec<_> = guide.chunks(step).map(|chunk| finite_sum(chunk) / chunk.len() as f32).collect();
        let window = ((rate * 0.038) as usize).max(128);
        let hop = ((rate * 0.012) as usize).max(24);
        if guide.len() < window {
            return None;
        }
        let periods = (0..guide.len())
            .step_by(hop)
            .map(|center| {
                let start = center.saturating_sub(window / 2).min(guide.len() - window);
                let samples = &guide[start..start + window];
                let energy = samples.iter().map(|x| x * x).sum::<f32>() / samples.len() as f32;
                if energy < 1e-6 {
                    return None;
                }
                yin(samples, rate, 50.0, 1_500.0, 0.16).map(|pitch| rate / pitch)
            })
            .collect();
        let mut analysis = Self { step, hop, periods, marks: Vec::new() };
        analysis.marks = analysis.source_marks(&guide);
        (!analysis.marks.is_empty()).then_some(analysis)
    }

    fn period(&self, frame: usize) -> Option<f32> {
        // Interpolate pitch for vibrato and glissando, and use the nearer estimate at a note or
        // voiced/unvoiced boundary so adjacent but unrelated periods are not averaged together.
        let i = frame / self.hop;
        let p = self.periods.get(i).copied().flatten();
        let q = self.periods.get(i + 1).copied().unwrap_or(p);
        let fraction = (frame % self.hop) as f32 / self.hop as f32;
        match (p, q) {
            (Some(a), Some(b)) if a.max(b) < 1.2 * a.min(b) => Some(a + (b - a) * fraction),
            _ if fraction < 0.5 => p,
            _ => q,
        }
    }

    fn source_marks(&self, guide: &[f32]) -> Vec<usize> {
        let mut marks = Vec::new();
        let mut previous = None;
        let mut next = 0;
        while next < guide.len() {
            let Some(period) = self.period(next) else {
                previous = None;
                next += self.hop / 2;
                continue;
            };
            let period = (period.round() as usize).max(2);
            let mark = if let Some(prev) = previous {
                align_mark(guide, prev, next, period)
            } else {
                let end = (next + period).min(guide.len());
                (next..end).max_by(|&a, &b| guide[a].total_cmp(&guide[b])).unwrap_or(next)
            };
            marks.push(mark);
            previous = Some(mark);
            next = mark + period;
        }
        marks
    }

    fn closest_mark(&self, frame: usize, period: usize) -> Option<usize> {
        let next = self.marks.partition_point(|&mark| mark < frame);
        let pair = [next.checked_sub(1).and_then(|i| self.marks.get(i)), self.marks.get(next)];
        pair.into_iter().flatten().copied().min_by_key(|mark| mark.abs_diff(frame)).filter(|mark| mark.abs_diff(frame) <= period * 2)
    }
}

fn guide_energy(channel: &[f32]) -> f64 {
    channel.iter().step_by(97).filter(|sample| sample.is_finite()).map(|&sample| f64::from(sample).powi(2)).sum()
}

fn finite_sum(chunk: &[f32]) -> f32 {
    chunk.iter().filter(|sample| sample.is_finite()).sum()
}

fn align_mark(guide: &[f32], prev: usize, nominal: usize, period: usize) -> usize {
    let search = (period / 4).max(2);
    let first = nominal.saturating_sub(search).max(prev + 1);
    let last = (nominal + search).min(guide.len() - 1);
    let width = period / 2;
    let score = |at: usize| {
        let a = prev.saturating_sub(width);
        let b = at.saturating_sub(width);
        let mut xy = 0.0;
        let mut yy = 1e-9;
        for i in 0..period {
            let x = guide.get(a + i).copied().unwrap_or(0.0);
            let y = guide.get(b + i).copied().unwrap_or(0.0);
            xy += x * y;
            yy += y * y;
        }
        xy / yy.sqrt()
    };
    (first..=last).max_by(|&a, &b| score(a).total_cmp(&score(b))).unwrap_or(nominal)
}

fn render_voiced(channels: &[Vec<f32>], analysis: &Analysis, in_len: usize, out: &mut [Vec<f32>], weights: &mut [f32]) {
    let out_len = weights.len();
    let mut center = 0.0_f64;
    while center < out_len as f64 {
        let source = (center * in_len as f64 / out_len as f64 / analysis.step as f64).round() as usize;
        let Some(period) = analysis.period(source) else {
            center += (analysis.step * (analysis.hop / 2)) as f64;
            continue;
        };
        let radius = ((period * analysis.step as f32).round() as usize).max(2);
        if let Some(mark) = analysis.closest_mark(source, period.round() as usize) {
            add_grain(channels, out, weights, mark * analysis.step, center.round() as usize, radius);
        }
        center += f64::from(period) * analysis.step as f64;
    }
}

fn add_grain(channels: &[Vec<f32>], out: &mut [Vec<f32>], weights: &mut [f32], source: usize, target: usize, radius: usize) {
    let pre = source.min(target).min(radius);
    let post = weights.len().saturating_sub(target).min(radius);
    let first = target - pre;
    let start = source - pre;
    for (i, weight) in weights[first..target + post].iter_mut().enumerate() {
        let phase = PI * (i as f32 - pre as f32) / radius as f32;
        let window = 0.5 + 0.5 * phase.cos();
        for (src, dest) in channels.iter().zip(out.iter_mut()) {
            dest[first + i] += window * src.get(start + i).copied().unwrap_or(0.0);
        }
        *weight += window;
    }
}

fn finish(channels: &[Vec<f32>], ratio: f64, rate: f32, out: &mut [Vec<f32>], weights: &[f32]) {
    // Unvoiced spans and the skirts of voiced regions use the ordinary renderer to preserve
    // consonants and breath in the original recording.
    let fallback = weights.iter().any(|&weight| weight < 0.5).then(|| time_stretch(channels, ratio, rate));
    for (index, channel) in out.iter_mut().enumerate() {
        let bed = fallback.as_ref().and_then(|bed| bed.get(index));
        for (i, (sample, &weight)) in channel.iter_mut().zip(weights).enumerate() {
            if weight >= 0.5 {
                *sample /= weight;
            } else if let Some(ordinary) = bed.and_then(|bed| bed.get(i)) {
                *sample = *sample * 2.0 + ordinary * (1.0 - weight * 2.0);
            }
        }
    }
}
