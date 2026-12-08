//! Original, deterministic spectrotemporal source model (MIT OR Apache-2.0).
//! A sustained source is locally stable in time. A transient source is locally broad in
//! frequency. Bins that do not strongly favor either class stay in the residual stem.
use rustfft::{Fft, FftPlanner, num_complex::Complex32};
use std::f32::consts::PI;

pub const MAX_PCM_SAMPLES: usize = 8_000_000;
const TIME: usize = 11;
const FREQUENCY: usize = 19;

pub type Stems = [Vec<Vec<f32>>; 3];

pub fn separate(input: &[Vec<f32>], rate: u32, canceled: impl Fn() -> bool) -> Option<Stems> {
    let frames = input.first()?.len();
    if frames == 0
        || rate == 0
        || input.len() > 2
        || frames > MAX_PCM_SAMPLES / input.len()
        || input.iter().any(|ch| ch.len() != frames || ch.iter().any(|x| !x.is_finite()))
    {
        return None;
    }
    let n = if rate <= 24_000 { 512 } else { 1024 };
    let hop = n / 4;
    let bins = n / 2 + 1;
    let blocks = (frames + n / 2).div_ceil(hop);
    let window: Vec<_> = (0..n).map(|i| (PI * (i as f32 + 0.5) / n as f32).sin()).collect();
    let mut plan = FftPlanner::new();
    let forward = plan.plan_fft_forward(n);
    let inverse = plan.plan_fft_inverse(n);
    let scratch = forward.get_inplace_scratch_len().max(inverse.get_inplace_scratch_len());
    let mut work = vec![Complex32::new(0.0, 0.0); scratch];
    let mut spectrum = vec![Complex32::new(0.0, 0.0); n];
    let mut magnitudes = vec![0.0; blocks * bins];
    for i in 0..blocks {
        if canceled() {
            return None;
        }
        let start = offset(i, hop, n);
        let energy = &mut magnitudes[i * bins..(i + 1) * bins];
        for channel in input {
            transform(channel, start, &window, &mut spectrum, forward.as_ref(), &mut work);
            for (energy, bin) in energy.iter_mut().zip(&spectrum) {
                *energy += bin.norm_sqr();
            }
        }
        energy.iter_mut().for_each(|power| *power = power.sqrt());
    }
    let mut output = std::array::from_fn(|_| vec![vec![0.0; frames]; input.len()]);
    let mut norm = vec![0.0; frames];
    let mut masks = vec![[0.0; 2]; bins];
    let mut masked = spectrum.clone();
    for i in 0..blocks {
        if canceled() {
            return None;
        }
        let start = offset(i, hop, n);
        estimate(&magnitudes, bins, blocks, i, &mut masks);
        for (channel, wave) in input.iter().enumerate() {
            transform(wave, start, &window, &mut spectrum, forward.as_ref(), &mut work);
            for class in 0..2 {
                for (k, (dst, src)) in masked.iter_mut().zip(&spectrum).enumerate() {
                    *dst = *src * masks[k.min(n - k)][class];
                }
                inverse.process_with_scratch(&mut masked, &mut work);
                let dst = &mut output[class][channel];
                for (frame, k) in frame_indices(start, n, frames) {
                    dst[frame] += masked[k].re * window[k] / n as f32;
                }
            }
        }
        for (frame, k) in frame_indices(start, n, frames) {
            norm[frame] += window[k] * window[k];
        }
    }
    for (channel, wave) in input.iter().enumerate() {
        for frame in 0..frames {
            let weight = norm[frame].max(f32::EPSILON);
            output[0][channel][frame] /= weight;
            output[1][channel][frame] /= weight;
            output[2][channel][frame] = wave[frame] - output[0][channel][frame] - output[1][channel][frame];
        }
    }
    Some(output)
}

fn offset(block: usize, hop: usize, size: usize) -> isize {
    (block * hop) as isize - (size / 2) as isize
}

fn frame_indices(start: isize, size: usize, frames: usize) -> impl Iterator<Item = (usize, usize)> {
    let from = start.saturating_neg().max(0) as usize;
    let to = ((frames as isize).saturating_sub(start)).clamp(0, size as isize) as usize;
    (from..to).map(move |k| ((start + k as isize) as usize, k))
}

fn transform(src: &[f32], start: isize, win: &[f32], dst: &mut [Complex32], fft: &dyn Fft<f32>, work: &mut [Complex32]) {
    dst.fill(Complex32::new(0.0, 0.0));
    for (frame, k) in frame_indices(start, win.len(), src.len()) {
        dst[k].re = src[frame] * win[k];
    }
    fft.process_with_scratch(dst, work);
}

fn estimate(magnitudes: &[f32], bins: usize, blocks: usize, i: usize, masks: &mut [[f32; 2]]) {
    fn median<const N: usize>(mut x: [f32; N]) -> f32 {
        *x.select_nth_unstable_by(N / 2, f32::total_cmp).1
    }
    let at = |frame: usize, bin: usize| magnitudes[frame.min(blocks - 1) * bins + bin.min(bins - 1)];
    let evidence = |a: f32, b: f32| ((a / b.max(1.0e-7) - 1.75) / 3.25).clamp(0.0, 1.0);
    for (k, mask) in masks.iter_mut().enumerate() {
        let tonal = median(std::array::from_fn::<_, TIME, _>(|j| at((i + j).saturating_sub(TIME / 2), k)));
        let transient = median(std::array::from_fn::<_, FREQUENCY, _>(|j| at(i, (k + j).saturating_sub(FREQUENCY / 2))));
        *mask = [evidence(tonal, transient), evidence(transient, tonal)];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_stem_model_isolates_sustained_tone_and_broadband_impulses_without_shifting_time() {
        let count = 20_000;
        let sustained: Vec<_> = (0..count).map(|i| (i as f32 * 2.0 * PI / 64.0).sin() * 0.14).collect();
        let events = [4_099, 11_208, 16_433];
        let mix: Vec<_> = sustained
            .iter()
            .enumerate()
            .map(|(i, tone)| {
                let residual = (((i as u32).wrapping_mul(74294357) ^ ((i + 7) as u32).wrapping_mul(323254289)) % 509) as f32 / 509.0 - 0.5;
                tone + if events.contains(&i) { 0.72 } else { 0.0 } + residual * 0.01
            })
            .collect();
        let stems = separate(std::slice::from_ref(&mix), 48_000, || false).unwrap();
        let gain = |wave: &[f32]| wave.iter().zip(&sustained).map(|(a, b)| a * b).sum::<f32>() / sustained.iter().map(|x| x * x).sum::<f32>();
        assert!(gain(&stems[0][0]) > 0.90);
        assert!(gain(&stems[1][0]).abs() < 0.08);
        for at in events {
            assert!(stems[1][0][at] > 0.48, "transient at {at}: {}", stems[1][0][at]);
            assert!(stems[0][0][at] < 0.27);
        }
        assert!(mix.iter().enumerate().all(|(i, sample)| (stems.iter().map(|stem| stem[0][i]).sum::<f32>() - sample).abs() < 1.0e-6));
    }
}
