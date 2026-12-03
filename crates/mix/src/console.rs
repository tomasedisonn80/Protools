//! Original symmetric saturation for the console input stage.

use soundcraft_model::console::{ConsoleCharacter, ConsoleColoration};

/// Both curves have unity slope at zero and halve a full-scale input at maximum drive.
/// Soft uses a first-order magnitude term, and Firm uses a squared term for a different
/// harmonic balance. The dry path at zero drive is bit-for-bit unchanged.
pub(crate) fn apply(settings: ConsoleColoration, channels: &mut [Vec<f32>], frames: usize) {
    if !settings.enabled || settings.drive == 0.0 {
        return;
    }
    let drive = settings.drive * 0.01;
    for sample in channels.iter_mut().flat_map(|channel| channel.iter_mut().take(frames)) {
        if !sample.is_finite() {
            *sample = 0.0;
            continue;
        }
        let magnitude = sample.abs() * drive;
        *sample /= match settings.character {
            ConsoleCharacter::Soft => 1.0 + magnitude,
            ConsoleCharacter::Firm => (1.0 + 3.0 * magnitude * magnitude).sqrt(),
        };
    }
}
