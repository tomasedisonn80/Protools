//! Project setting for the audio channel that carries the external LTC reference.

use crate::Session;

pub const PICTURE_REFERENCE: &str = "video.picture_ltc_reference";

pub const INPUT_CHANNEL_KEY: &str = "audio.linear_timecode.input";

pub fn source(session: &Session) -> Option<u16> {
    let channel = session.edit.value(INPUT_CHANNEL_KEY, 0.0);
    ((1.0..=f64::from(u16::MAX)).contains(&channel) && channel.fract() == 0.0).then_some(channel as u16)
}
