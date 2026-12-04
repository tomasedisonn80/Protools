//! Per-clip audition state for the saved gain and envelope.

use crate::{Clip, ClipId, EditState, Fade, soundcraft_time::Samples};

pub const BYPASS_PREFIX: &str = "clip.gain.bypass.";

pub fn bypassed(edit: &EditState, clip: ClipId) -> bool {
    use std::io::Write;

    let mut bytes = [0; BYPASS_PREFIX.len() + 20];
    let mut remaining = bytes.as_mut_slice();
    if write!(remaining, "{BYPASS_PREFIX}{}", clip.0).is_err() {
        return false;
    }
    let available = remaining.len();
    std::str::from_utf8(&bytes[..bytes.len() - available]).is_ok_and(|key| edit.flag(key))
}

pub fn set_bypassed(edit: &mut EditState, clip: ClipId, value: bool) {
    edit.set_flag(&format!("{BYPASS_PREFIX}{}", clip.0), value);
}

/// Evaluate the audible gain, retaining fades even during gain bypass.
pub fn at_with_fades(clip: &Clip, rel: Samples, fade_in: Fade, fade_out: Fade, bypassed: bool) -> f32 {
    if !bypassed {
        return clip.gain_at_with_fades(rel, fade_in, fade_out);
    }
    let in_gain = if fade_in.len > 0 && rel < fade_in.len { fade_in.gain(rel as f32 / fade_in.len as f32) } else { 1.0 };
    let from_end = clip.length.saturating_sub(rel);
    let out_gain = if fade_out.len > 0 && from_end <= fade_out.len { fade_out.gain(from_end as f32 / fade_out.len as f32) } else { 1.0 };
    in_gain * out_gain
}

pub fn at(clip: &Clip, rel: Samples, bypassed: bool) -> f32 {
    at_with_fades(clip, rel, clip.fade_in, clip.fade_out, bypassed)
}
