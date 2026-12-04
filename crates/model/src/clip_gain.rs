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

pub fn copy_bypass(edit: &mut EditState, source: ClipId, destination: ClipId) {
    if bypassed(edit, source) {
        set_bypassed(edit, destination, true);
    }
}

/// Evaluate the audible gain, retaining fades even during gain bypass.
pub fn at_with_fades(clip: &Clip, rel: Samples, fade_in: Fade, fade_out: Fade, bypassed: bool) -> f32 {
    let db = if bypassed { 0.0 } else { clip.gain_db + envelope_db(&clip.gain_env, rel) };
    let gain = if db.is_nan() || db <= -144.0 { 0.0 } else { 10_f32.powf(db.min(48.0) / 20.0) };
    let in_gain = if fade_in.len > 0 && rel < fade_in.len { fade_in.gain(rel as f32 / fade_in.len as f32) } else { 1.0 };
    let from_end = clip.length.saturating_sub(rel);
    let out_gain = if fade_out.len > 0 && from_end <= fade_out.len { fade_out.gain(from_end as f32 / fade_out.len as f32) } else { 1.0 };
    gain * in_gain * out_gain
}

fn envelope_db(points: &[(Samples, f32)], at: Samples) -> f32 {
    let next = points.partition_point(|&(time, _)| time < at);
    let previous = next.checked_sub(1).and_then(|index| points.get(index));
    match (previous, points.get(next)) {
        (Some(&(start, from)), Some(&(end, to))) if end > start => {
            let elapsed = i128::from(at) - i128::from(start);
            let duration = i128::from(end) - i128::from(start);
            from + (to - from) * (elapsed as f32 / duration as f32)
        }
        (_, Some(&(_, value))) | (Some(&(_, value)), _) => value,
        (None, None) => 0.0,
    }
}

pub fn at(clip: &Clip, rel: Samples, bypassed: bool) -> f32 {
    at_with_fades(clip, rel, clip.fade_in, clip.fade_out, bypassed)
}
