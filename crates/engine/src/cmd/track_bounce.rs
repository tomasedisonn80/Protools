use super::{bad, range_param, tracks_required};
use crate::{Engine, Result, io::Bounce};
use serde_json::{Value, json};
use std::path::Path;

const CMD: &str = "track.bounce";

/// Creates the same file-only job used by the desktop's incremental bounce dialog.
pub fn track_bounce_job(e: &Engine, params: &Value) -> Result<Bounce> {
    let tracks = tracks_required(e, CMD, params)?;
    let [track] = tracks.as_slice() else { return Err(bad(CMD, "Choose exactly one track to bounce to this file")) };
    let text = params
        .get("path")
        .and_then(Value::as_str)
        .filter(|path| !path.trim().is_empty())
        .ok_or_else(|| bad(CMD, "`path` must be an audio file path"))?;
    let proposed = Path::new(text);
    let path = if proposed.extension().is_none() { proposed.with_extension("wav") } else { proposed.to_path_buf() };
    let format = path
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .and_then(craft_audio::encode_format_for)
        .ok_or_else(|| bad(CMD, format!("Choose a supported audio extension ({})", craft_audio::ENCODE_EXTENSIONS.join(", "))))?;
    let bit_depth = match params.get("bit_depth").map(|value| value.as_str().map_or_else(|| value.to_string(), str::to_owned)).as_deref() {
        None | Some("24") => craft_audio::BitDepth::Int24,
        Some("16") => craft_audio::BitDepth::Int16,
        Some("32") | Some("32f") => craft_audio::BitDepth::Float32,
        _ => return Err(bad(CMD, "`bit_depth` must be 16, 24, or 32f")),
    };
    let replace = params.get("replace").map_or(Ok(false), |value| value.as_bool().ok_or_else(|| bad(CMD, "`replace` must be a boolean")))?;
    let include_mix_controls = params
        .get("include_mix_controls")
        .map_or(Ok(false), |value| value.as_bool().ok_or_else(|| bad(CMD, "`include_mix_controls` must be a boolean")))?;
    let encoding = craft_audio::EncodeOptions::new(format).with_bit_depth(bit_depth).with_dither(false);
    let target = path.to_str().ok_or_else(|| bad(CMD, "Choose a Unicode file path"))?;
    let destination = super::bounce_destination::destination(e, Some(target), format.extension())?;
    let range = range_param(e, CMD, params)?;
    let start = || crate::io::track_bounce::job(e, *track, &destination.path, range, &encoding, replace, include_mix_controls);
    match destination.project.as_ref() {
        Some((root, folder)) => crate::io::with_project_bounce_folder(root, Path::new(folder), start),
        None => start(),
    }
}

pub(super) fn run(e: &mut Engine, params: &Value) -> Result<Value> {
    let job = track_bounce_job(e, params)?;
    let path = job.path().to_string_lossy().into_owned();
    let frames = job.range().len();
    let done = job.run()?;
    Ok(json!({"path": path, "frames": frames, "bytes": done.bytes, "peak_db": done.peak_db}))
}
