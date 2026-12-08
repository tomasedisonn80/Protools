//! The Chirashi CLI supplies PCM, native slice markers and the declared loop tempo.
//! The external executable is optional and is not linked or distributed by SoundCraft.
use super::local_converter::{self, Directory, error};
use super::{Path, Result};
use serde::Deserialize;
use std::process::{Command, Stdio};

const CONVERTER: &str = "SOUNDCRAFT_REX_CONVERTER";

#[derive(Deserialize)]
struct Metadata {
    format: String,
    tempo: Tempo,
    audio: Audio,
    slice_regions: Regions,
}

#[derive(Deserialize)]
struct Tempo {
    bpm: Option<f64>,
}

#[derive(Deserialize)]
struct Audio {
    channels: u16,
    sample_rate_hz: u32,
    total_frames: u64,
}

#[derive(Deserialize)]
struct Regions {
    list: Vec<Region>,
}

#[derive(Deserialize)]
struct Region {
    start_frame: u64,
    end_frame: u64,
}

pub(crate) fn read(path: &Path) -> Result<(Vec<u8>, Option<f64>)> {
    if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("rex") || ext.eq_ignore_ascii_case("rx2")) {
        return Err(error("Choose a native .rex or .rx2 loop"));
    }
    let converter = local_converter::executable("REX", CONVERTER, "chirashi")?;
    let input = super::canonical_path(path)?;
    if !super::is_regular_read_entry(&input) {
        return Err(error("Choose a regular REX loop file"));
    }
    let scratch = Directory::temp("rex")?;
    let report = scratch.path().join("metadata.json");
    let stdout = super::create_new_output_checked(&report).map_err(error)?;
    let mut info = Command::new(&converter);
    info.args(["--info", "--json", "--input-file"]).arg(&input);
    local_converter::run("REX", &mut info, stdout.into())?;
    let metadata: Metadata = serde_json::from_slice(&local_converter::read_metadata(&report)?).map_err(error)?;
    if !matches!(metadata.format.as_str(), "REX" | "REX1" | "REX2") || metadata.audio.sample_rate_hz == 0 {
        return Err(error("The converter did not identify valid native REX audio"));
    }
    if !(2..=super::sliced_loop::MAX_SLICES).contains(&metadata.slice_regions.list.len()) {
        return Err(error("Choose a REX loop with two to 4096 slices"));
    }
    let mut regions = metadata.slice_regions.list;
    regions.sort_unstable_by_key(|slice| slice.start_frame);
    // This backend uses the full-length PCM interchange. Reject slice geometry it
    // cannot carry, instead of silently creating, extending or merging slices.
    if regions.first().is_none_or(|slice| slice.start_frame != 0)
        || regions.last().is_none_or(|slice| slice.end_frame != metadata.audio.total_frames)
        || regions.iter().any(|slice| slice.start_frame >= slice.end_frame)
        || regions.windows(2).any(|pair| pair[0].end_frame != pair[1].start_frame)
    {
        return Err(error("The REX loop's native slices do not fully cover its audio without gaps or overlaps"));
    }
    let output = scratch.path().join("Decoded.wav");
    let mut decode = Command::new(converter);
    decode.args(["--quiet", "--format", "wav", "--output-file"]).arg(&output).arg("--input-file").arg(&input);
    local_converter::run("REX", &mut decode, Stdio::null())?;
    let bytes = super::read_file(&output)?;
    let info = craft_audio::probe(&bytes, Some("wav")).map_err(error)?;
    if (info.channels, info.sample_rate, info.frames) != (metadata.audio.channels, metadata.audio.sample_rate_hz, metadata.audio.total_frames) {
        return Err(error("Converted WAVE has a different channel count, rate or duration than the native REX audio"));
    }
    let markers = craft_audio::wav_markers::read(&bytes);
    let rate = f64::from(metadata.audio.sample_rate_hz);
    let starts: Vec<_> = regions.into_iter().map(|slice| slice.start_frame).collect();
    let mut actual: Vec<_> = markers.cue.iter().map(|cue| (cue.start * rate / cue.rate).round() as u64).collect();
    actual.sort_unstable();
    if markers.limited || actual != starts {
        return Err(error("Converted WAVE cues do not agree with the native REX slice table"));
    }
    let bpm = metadata.tempo.bpm.filter(|bpm| crate::cmd::valid_declared_tempo(*bpm));
    Ok((bytes, bpm))
}
