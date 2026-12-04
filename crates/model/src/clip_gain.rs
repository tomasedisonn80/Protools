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

pub const FADE_OFFSET_PREFIX: &str = "clip.fade_offset.";

fn offset_key(clip: ClipId, incoming: bool) -> String {
    format!("{FADE_OFFSET_PREFIX}{}.{clip_id}=", if incoming { "in" } else { "out" }, clip_id = clip.0)
}

pub fn fade_offset(edit: &EditState, clip: &Clip, incoming: bool) -> Samples {
    use std::io::Write;

    let len = if incoming { clip.fade_in.len } else { clip.fade_out.len };
    if len <= 1 {
        return 0;
    }
    let mut bytes = [0; FADE_OFFSET_PREFIX.len() + 27];
    let mut cursor = bytes.as_mut_slice();
    let side = if incoming { "in" } else { "out" };
    if write!(cursor, "{FADE_OFFSET_PREFIX}{side}.{}=", clip.id.0).is_err() {
        return 0;
    }
    let remaining = cursor.len();
    let key = std::str::from_utf8(&bytes[..bytes.len() - remaining]).unwrap_or("");
    use std::ops::Bound;
    edit.flags
        .range::<str, _>((Bound::Included(key), Bound::Unbounded))
        .next()
        .and_then(|flag| flag.strip_prefix(key))
        .and_then(|value| value.parse::<Samples>().ok())
        .filter(|offset| (0..len).contains(offset))
        .unwrap_or(0)
}

pub fn set_fade_offset(edit: &mut EditState, clip: ClipId, incoming: bool, offset: Samples) {
    let key = offset_key(clip, incoming);
    if let Some(prior) = edit.flags.range(key.clone()..).next().filter(|flag| flag.starts_with(&key)).cloned() {
        edit.flags.remove(&prior);
    }
    if offset > 0 {
        edit.flags.insert(format!("{key}{offset}"));
    }
}

/// Evaluate the audible gain, retaining fades even during gain bypass.
pub fn at_with_fades(clip: &Clip, rel: Samples, fade_in: Fade, fade_out: Fade, bypassed: bool) -> f32 {
    at_with_fade_offsets(clip, rel, (fade_in, fade_out), (0, 0), bypassed)
}

/// Evaluate the audible gain after independently delaying either authored fade curve.
pub fn at_with_fade_offsets(
    clip: &Clip,
    rel: Samples,
    (fade_in, fade_out): (Fade, Fade),
    (in_offset, out_offset): (Samples, Samples),
    bypassed: bool,
) -> f32 {
    at_with_gains(clip, rel, fade_factors(clip.length, rel, (fade_in, fade_out), (in_offset, out_offset)), bypassed)
}

/// The independent fade factors before a linked curve overrides one side.
pub fn fade_factors(length: Samples, rel: Samples, (fade_in, fade_out): (Fade, Fade), (in_offset, out_offset): (Samples, Samples)) -> (f32, f32) {
    let in_gain = if fade_in.len > 0 && rel < fade_in.len {
        fade_in.gain(rel.saturating_sub(in_offset) as f32 / fade_in.len.saturating_sub(in_offset).max(1) as f32)
    } else {
        1.0
    };
    let from_end = length.saturating_sub(rel);
    let out_length = fade_out.len.saturating_sub(out_offset);
    let out_gain = if out_length > 0 && from_end <= out_length { fade_out.gain(from_end as f32 / out_length as f32) } else { 1.0 };
    (in_gain, out_gain)
}

pub fn at_with_gains(clip: &Clip, rel: Samples, (in_gain, out_gain): (f32, f32), bypassed: bool) -> f32 {
    let db = if bypassed { 0.0 } else { clip.gain_db + envelope_db(&clip.gain_env, rel) };
    let gain = if db.is_nan() || db <= -144.0 { 0.0 } else { 10_f32.powf(db.min(48.0) / 20.0) };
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
