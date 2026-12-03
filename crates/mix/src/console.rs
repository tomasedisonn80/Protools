//! Original symmetric saturation for the console input stage.

use soundcraft_model::console::{ConsoleCharacter, ConsoleColoration};

/// Both curves have unity slope at zero and halve a full-scale input at maximum drive.
/// Soft uses a first-order magnitude term, and Firm uses a squared term for a different
/// harmonic balance. The dry path at zero drive is bit-for-bit unchanged. The reading
/// is the largest absolute sample change at the saturation stage, in full-scale units.
pub(crate) fn apply(settings: ConsoleColoration, channels: &mut [Vec<f32>], frames: usize) -> Option<f32> {
    if !settings.active() {
        return None;
    }
    let mut peak_change = 0.0f32;
    let drive = settings.drive * 0.01;
    for sample in channels.iter_mut().flat_map(|channel| channel.iter_mut().take(frames)) {
        if !sample.is_finite() {
            *sample = 0.0;
            continue;
        }
        let magnitude = sample.abs() * drive;
        let dry = *sample;
        *sample /= match settings.character {
            ConsoleCharacter::Soft => 1.0 + magnitude,
            ConsoleCharacter::Firm => (1.0 + 3.0 * magnitude * magnitude).sqrt(),
        };
        peak_change = peak_change.max((dry - *sample).abs());
    }
    Some(peak_change)
}

/// Coefficients for a one-pole high shelf, prepared once for the block. A centered tone
/// leaves the saturation curves unchanged. Drive at zero still skips the entire stage.
#[derive(Clone, Copy)]
pub(crate) struct ToneFilter {
    low_alpha: f32,
    high_blend: f32,
}

impl ToneFilter {
    pub(crate) fn new(settings: ConsoleColoration, sample_rate: f32) -> Option<Self> {
        if !settings.active() || settings.tone == 0.0 || !sample_rate.is_finite() || sample_rate <= 0.0 {
            return None;
        }
        Some(Self {
            low_alpha: 1.0 - (-std::f32::consts::TAU * 2400.0 / sample_rate).exp(),
            high_blend: soundcraft_dsp::db_to_gain(settings.tone * 0.06) - 1.0,
        })
    }
}

#[derive(Default)]
pub(crate) struct ToneState(Option<[f32; super::MAX_CHANNELS]>);

impl ToneState {
    pub(crate) fn clear(&mut self) {
        self.0 = None;
    }

    pub(crate) fn process(&mut self, filter: Option<ToneFilter>, channels: &mut [Vec<f32>], frames: usize) {
        let Some(filter) = filter else {
            self.clear();
            return;
        };
        for (low, channel) in self.0.get_or_insert([0.0; super::MAX_CHANNELS]).iter_mut().zip(channels) {
            for sample in channel.iter_mut().take(frames) {
                *low += filter.low_alpha * (*sample - *low);
                *sample += filter.high_blend * (*sample - *low);
            }
            // The filter can decay through subnormal values when an input becomes silent.
            if low.abs() < 1e-20 {
                *low = 0.0;
            }
        }
    }
}
