//! Place a cue-marked WAVE interchange loop on an edit playlist without changing its pitch or PCM.
//!
//! Microsoft/IBM RIFF WAVE cue and adtl interpretation comes from the shared craft-audio reader.
//! See https://www.mmsp.ece.mcgill.ca/Documents/AudioFormats/WAVE/WAVE.html.
//! Native REX conversion is an optional external backend. Clip placement is shared.

use super::import::{add_source_audio, declared_wave_loop_timing, decode_import_bytes};
use crate::{EngineError, Result};
use serde::Serialize;
use soundcraft_model::{ChannelFormat, Clip, ClipId, Fade, FadeShape, FileFormat, Session, SourceId, TrackId, TrackKind};
use soundcraft_time::{MAX_POSITION, Range, Samples};
use std::path::Path;

pub(super) const MAX_SLICES: usize = 4096;
pub const MAX_FADE_MS: f64 = 1000.0;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Options {
    pub at: Samples,
    pub track: Option<TrackId>,
    pub source_bpm: Option<f64>,
    pub fade_ms: f64,
    pub shape: FadeShape,
}

#[derive(Debug, Serialize)]
pub(crate) struct Report {
    pub track: TrackId,
    pub source: SourceId,
    pub slices: Vec<ClipId>,
    pub from: Samples,
    pub to: Samples,
    pub source_bpm: Option<f64>,
    pub project_bpm: f64,
}

struct Cue {
    source: Samples,
    label: String,
}

struct Slice {
    offset: Samples,
    start: Samples,
    length: Samples,
    label: String,
}

fn bad(why: impl Into<String>) -> EngineError {
    EngineError::Io(why.into())
}

fn read_cues(bytes: &[u8], frames: Samples, session_rate: u32) -> Result<Vec<Cue>> {
    let metadata = craft_audio::wav_markers::read(bytes);
    if metadata.cue.is_empty() {
        return Err(bad("The WAVE file does not contain any RIFF cue points"));
    }
    if metadata.limited || metadata.cue.len() > MAX_SLICES {
        return Err(bad("The WAVE cue metadata exceeds the supported slice limit"));
    }
    let mut cues = Vec::with_capacity(metadata.cue.len() + 2);
    for marker in metadata.cue {
        if !marker.rate.is_finite() || marker.rate <= 0. || !marker.start.is_finite() || marker.start < 0. {
            return Err(bad("A WAVE slice has an invalid cue point"));
        }
        let converted = (marker.start * f64::from(session_rate) / marker.rate).round();
        if converted > frames as f64 {
            return Err(bad("A WAVE slice cue is outside its audio"));
        }
        cues.push(Cue { source: converted as Samples, label: marker.name });
    }
    normalize_cues(cues, frames)
}

fn normalize_cues(mut cues: Vec<Cue>, frames: Samples) -> Result<Vec<Cue>> {
    cues.sort_unstable_by_key(|cue| cue.source);
    if cues.windows(2).any(|c| c[0].source == c[1].source) {
        return Err(bad("Two WAVE slice cues resolve to the same source sample"));
    }
    if cues.first().is_some_and(|cue| cue.source != 0) {
        cues.insert(0, Cue { source: 0, label: String::new() });
    }
    if cues.last().is_some_and(|cue| cue.source != frames) {
        cues.push(Cue { source: frames, label: String::new() });
    }
    if !(3..=MAX_SLICES + 1).contains(&cues.len()) {
        return Err(bad("Choose a WAVE loop with two to 4096 slices"));
    }
    Ok(cues)
}

fn place_bounds(cues: &[Cue], at: Samples, ratio: f64) -> Result<(Vec<Slice>, Samples)> {
    if !(0..MAX_POSITION).contains(&at) || !ratio.is_finite() || ratio <= 0. {
        return Err(bad("The sliced loop starts at an invalid timeline position or tempo"));
    }
    let start = |offset: Samples| {
        let scaled = (offset as f64 * ratio).round();
        if scaled.is_finite() && (0. ..=(MAX_POSITION - at) as f64).contains(&scaled) {
            Ok(at + scaled as Samples)
        } else {
            Err(bad("The tempo-adjusted loop exceeds the timeline"))
        }
    };
    let mut slices = Vec::with_capacity(cues.len() - 1);
    let mut from = at;
    for pair in cues.windows(2) {
        let right = start(pair[1].source)?;
        let length = (right - from).min(pair[1].source - pair[0].source);
        if length <= 0 {
            return Err(bad("Two slices would start at the same project sample at this tempo"));
        }
        slices.push(Slice { offset: pair[0].source, start: from, length, label: pair[0].label.clone() });
        from = right;
    }
    Ok((slices, from))
}

fn check_destination(session: &Session, target: Option<TrackId>, channels: u16, range: Range) -> Result<()> {
    let Some(id) = target else { return Ok(()) };
    let track = session.track(id).ok_or_else(|| bad("The sliced loop destination track does not exist"))?;
    if track.kind != TrackKind::Audio
        || track.channels() != usize::from(channels)
        || track.inactive
        || track.playlist().is_none()
        || crate::cmd::frozen_track_ids(session).any(|frozen| frozen == id)
    {
        return Err(bad("Choose an active, unfrozen audio track with the same channel count as the loop"));
    }
    if track.clips().iter().any(|clip| clip.range().overlaps(&range)) {
        return Err(bad("The sliced loop destination must be empty"));
    }
    Ok(())
}

pub(crate) fn import(session: &mut Session, path: &Path, options: Options) -> Result<Report> {
    let bytes = super::read_file(path)?;
    import_bytes(session, path, &bytes, options)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn import_rex(session: &mut Session, path: &Path, mut options: Options) -> Result<Report> {
    let (bytes, bpm) = super::rex::read(path)?;
    options.source_bpm = options.source_bpm.or(bpm);
    import_bytes(session, &path.with_extension("wav"), &bytes, options)
}

fn import_bytes(session: &mut Session, path: &Path, bytes: &[u8], options: Options) -> Result<Report> {
    if !craft_audio::wav_markers::is_wav(bytes) {
        return Err(bad("Choose a WAV or RF64 loop with slice cues"));
    }
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("Sliced Loop.wav");
    let rate = session.sample_rate;
    let (info, audio) = decode_import_bytes(name, bytes, rate.hz(), false)?;
    let (channels, format) = match audio.buffer.num_channels() {
        1 => (1, ChannelFormat::Mono),
        2 => (2, ChannelFormat::Stereo),
        _ => return Err(bad("Only mono and stereo sliced WAVE loops are supported")),
    };
    if FileFormat::of(&info) != FileFormat::Wav || info.codec != craft_audio::CodecId::Pcm || info.damaged != 0 {
        return Err(bad("Choose an intact PCM or floating-point WAVE loop"));
    }
    let cues = read_cues(bytes, audio.frames() as Samples, rate.hz())?;
    let project_bpm = session.tempo.tempo_at_tick(session.tempo.samples_to_ticks(options.at, rate));
    let source_bpm = options.source_bpm.or_else(|| declared_wave_loop_timing(bytes).map(|timing| timing.bpm));
    let ratio = source_bpm.map_or(1., |bpm| bpm / project_bpm);
    let (slices, to) = place_bounds(&cues, options.at, ratio)?;
    check_destination(session, options.track, channels, Range::new(options.at, to))?;
    let stem = path.file_stem().and_then(|name| name.to_str()).unwrap_or("Sliced Loop");
    let track_id = options.track.unwrap_or_else(|| session.add_track(TrackKind::Audio, format, Some(stem)));
    let source = add_source_audio(session, name, audio, None, FileFormat::Wav);
    let mut placed = Vec::with_capacity(slices.len());
    let total = slices.len();
    let fade_frames = rate.samples(options.fade_ms / 1000.0);
    for (i, slice) in slices.into_iter().enumerate() {
        let label = if slice.label.trim().is_empty() { format!("{stem} {}", i + 1) } else { slice.label };
        let mut clip = Clip::audio(session.new_clip_id(), label, source, slice.offset, slice.start, slice.length);
        let edge = Fade { len: fade_frames.min(clip.length / 2), shape: options.shape, curvature: 0. };
        if edge.len > 0 {
            if i != 0 {
                clip.fade_in = edge;
            }
            if i + 1 != total {
                clip.fade_out = edge;
            }
        }
        placed.push(clip);
    }
    let ids = placed.iter().map(|clip| clip.id).collect::<Vec<_>>();
    let playlist =
        session.track_mut(track_id).and_then(|track| track.playlist_mut()).ok_or_else(|| bad("The loop destination has no edit playlist"))?;
    playlist.clips.extend(placed);
    playlist.sort();
    Ok(Report { track: track_id, source, slices: ids, from: options.at, to, source_bpm, project_bpm })
}
