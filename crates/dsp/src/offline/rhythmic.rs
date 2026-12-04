use super::{MAX_OFFLINE_SAMPLES, detect_transients, max_len, time_stretch};
use crate::util::sane_sr;

/// Pitch-preserving stretch for rhythmic material. Detected onsets follow the requested time
/// map, while an unscaled span around each attack retains its original waveform.
pub fn stretch_rhythmic(channels: &[Vec<f32>], ratio: f64, sample_rate: f32) -> Vec<Vec<f32>> {
    let len = max_len(channels);
    let ratio = if ratio.is_finite() { ratio.clamp(0.1, 10.0) } else { 1.0 };
    let out_len = ((len as f64 * ratio).round() as usize).min(MAX_OFFLINE_SAMPLES);
    if (ratio - 1.0).abs() < 1e-9 || out_len == 0 {
        return time_stretch(channels, ratio, sample_rate);
    }
    let onsets = detect_transients(channels, sample_rate, 0.6);
    if onsets.is_empty() {
        return time_stretch(channels, ratio, sample_rate);
    }
    let sr = f64::from(sane_sr(sample_rate));
    let guards = Guards { post: (sr * 0.012) as usize, pre: (sr * 0.004) as usize, fade: (sr * 0.002) as usize };
    let map_time = |at: usize| ((at as f64 * out_len as f64 / len as f64).round() as usize).min(out_len);
    let bounds: Vec<_> = std::iter::once(0).chain(onsets.into_iter().filter(|&at| at > 0 && at < len)).chain(std::iter::once(len)).collect();
    let mut out = vec![vec![0.0; out_len]; channels.len()];
    for pair in bounds.windows(2) {
        let [start, end] = [pair[0], pair[1]];
        let mut guards = guards;
        if end == len {
            guards.pre = 0;
        }
        render_interval(channels, &mut out, start..end, map_time(start)..map_time(end), guards, sample_rate);
    }
    out
}

#[derive(Clone, Copy)]
struct Guards {
    post: usize,
    pre: usize,
    fade: usize,
}

impl Guards {
    fn limit(self, input: usize, output: usize) -> Self {
        let short = input.min(output);
        // Leave room for the pitch-preserving tail even at the supported extreme ratios.
        let compression = output.saturating_mul(10).saturating_sub(input) / 9;
        let expansion = input.saturating_mul(10).saturating_sub(output) / 9;
        let per_side = (short / 3).min(compression.min(expansion) / 2);
        Self { post: self.post.min(per_side), pre: self.pre.min(per_side), ..self }
    }
}

fn render_interval(
    channels: &[Vec<f32>],
    out: &mut [Vec<f32>],
    input: std::ops::Range<usize>,
    output: std::ops::Range<usize>,
    guards: Guards,
    sample_rate: f32,
) {
    if output.is_empty() {
        return;
    }
    let guards = guards.limit(input.len(), output.len());
    let left_overlap = guards.fade.min(guards.post / 2);
    let right_overlap = guards.fade.min(guards.pre / 2);
    let left = guards.post - left_overlap;
    let right = guards.pre - right_overlap;
    let body_in = input.start + left..input.end - right;
    let body_out = output.start + left..output.end - right;
    let audio: Vec<Vec<f32>> = channels.iter().map(|c| body_in.clone().map(|i| c.get(i).copied().unwrap_or(0.0)).collect()).collect();
    let body = time_stretch(&audio, body_out.len() as f64 / body_in.len() as f64, sample_rate);
    for ((dst, src), audio) in out.iter_mut().zip(channels).zip(body) {
        for (sample, value) in dst[body_out.clone()].iter_mut().zip(audio) {
            *sample = value;
        }
        crossfade_guard(&mut dst[output.start..output.start + guards.post], src, input.start, left_overlap, false);
        crossfade_guard(&mut dst[output.end - guards.pre..output.end], src, input.end - guards.pre, right_overlap, true);
    }
}

fn crossfade_guard(dst: &mut [f32], src: &[f32], start: usize, overlap: usize, at_end: bool) {
    let len = dst.len();
    for (i, sample) in dst.iter_mut().enumerate() {
        let distance = if at_end { i } else { len - 1 - i };
        let mix = if overlap == 0 { 1.0 } else { (distance as f32 / overlap as f32).min(1.0) };
        let dry = src.get(start + i).copied().unwrap_or(0.0);
        *sample += (dry - *sample) * mix;
    }
}
