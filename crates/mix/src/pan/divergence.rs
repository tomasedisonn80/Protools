use super::{MAX_CHANNELS, SpeakerPos, SurroundParams};
use soundcraft_model::surround_divergence::SurroundDivergence;

pub(super) fn apply(layout: &[SpeakerPos], position: SurroundParams, settings: SurroundDivergence, gains: &mut [f32; MAX_CHANNELS]) {
    let mut powers = gains.map(|gain| gain * gain);
    if settings.depth > 0.0 {
        let mut mirrored = [0.0; MAX_CHANNELS];
        soundcraft_dsp::pan::surround_gains(layout, &SurroundParams { y: -position.y, ..position }, &mut mirrored);
        let share = settings.depth * 0.5;
        for (power, gain) in powers.iter_mut().zip(&mirrored) {
            *power = *power * (1.0 - share) + gain * gain * share;
        }
    }
    for (front, amount) in [(true, settings.front), (false, settings.rear)] {
        if amount == 0.0 {
            continue;
        }
        // Keep each hemisphere's power and height balance while changing its horizontal spread.
        for top in [false, true] {
            spread_group(layout, &mut powers, amount, front, top);
        }
    }
    for (gain, power) in gains.iter_mut().zip(powers) {
        *gain = power.sqrt();
    }
}

fn spread_group(layout: &[SpeakerPos], powers: &mut [f32; MAX_CHANNELS], amount: f32, front: bool, top: bool) {
    let member = |speaker: &SpeakerPos| !speaker.lfe && (speaker.el > 1.0) == top && (speaker.az.abs() < 90.0) == front;
    let count = layout.iter().filter(|speaker| member(speaker)).count();
    if count < 2 {
        return;
    }
    let total: f32 = powers.iter().zip(layout).filter(|(_, speaker)| member(speaker)).map(|(power, _)| power).sum();
    let share = amount * total / count as f32;
    for (power, speaker) in powers.iter_mut().zip(layout) {
        if member(speaker) {
            *power = *power * (1.0 - amount) + share;
        }
    }
}
