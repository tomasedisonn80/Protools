//! Project settings for sending SMPTE linear timecode to a hardware output.

use crate::Session;
use crate::soundcraft_time::FrameRate;

pub const OUTPUT_CHANNEL_KEY: &str = "audio.linear_timecode.output";

pub fn supported(rate: FrameRate) -> bool {
    rate.nominal() <= 30
}

/// The configured physical output number, starting at one.
pub fn destination(session: &Session) -> Option<u16> {
    let channel = session.edit.value(OUTPUT_CHANNEL_KEY, 0.0);
    ((1.0..=f64::from(u16::MAX)).contains(&channel) && channel.fract() == 0.0).then_some(channel as u16)
}
