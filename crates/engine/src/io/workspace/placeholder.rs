//! Place a catalog reference before its source is available and restore only its runtime audio.

use super::open_workspace_catalog;
use crate::io::{import, native_source, session::decode_source};
use crate::{Engine, EngineError, Result, file_access};
use serde_json::{Value, json};
use soundcraft_model::{ChannelFormat, Clip, Session, Source, SourceAudio, SourceId, TrackId, TrackKind};
use soundcraft_time::Samples;
use std::path::Path;
use std::sync::Arc;

pub fn place_catalog_placeholder(engine: &mut Engine, catalog: &Path, asset: u64, target: Option<TrackId>, at: Samples) -> Result<Value> {
    if cfg!(target_arch = "wasm32") {
        return Err(error("Offline catalog placement requires the desktop filesystem."));
    }
    let entry = open_workspace_catalog(catalog)?
        .assets
        .into_iter()
        .find(|entry| entry.id == asset)
        .ok_or_else(|| error("The catalog entry is unavailable."))?;
    let audio = entry.audio.ok_or_else(|| error("The catalog has no saved PCM WAV or AIFF details for this entry."))?;
    let path = entry.path.to_str().ok_or_else(|| error("The audio path must be valid Unicode."))?;
    file_access::check_read(path).map_err(EngineError::Io)?;
    match entry.path.metadata() {
        Err(reason) if reason.kind() == std::io::ErrorKind::NotFound => {}
        Ok(_) => return Err(error("The catalog file is available. Open or import it directly.")),
        Err(reason) => return Err(error(reason.to_string())),
    }

    let session = engine.session();
    if let Some(target) = target
        && !session.track(target).is_some_and(|track| track.kind == TrackKind::Audio)
    {
        return Err(error("Place offline audio on an audio track."));
    }
    let rate = session.sample_rate.hz();
    let original = usize::try_from(audio.frames).map_err(|_| error("The catalog audio is too large to place."))?;
    if u64::from(rate) > u64::from(audio.sample_rate) * u64::from(import::MAX_RATE_EXPANSION)
        || original as f64 * f64::from(audio.channels) * f64::from(rate) / f64::from(audio.sample_rate) > import::MAX_IMPORT_SAMPLES as f64
    {
        return Err(error("The catalog audio is too large to place at this session's sample rate."));
    }
    let frames = soundcraft_dsp::offline::resampled_len(original, audio.sample_rate, rate);
    let duration = i64::try_from(frames).ok().filter(|frames| *frames > 0).ok_or_else(|| error("The catalog audio has no usable duration."))?;
    if at < 0 || at.checked_add(duration).is_none() {
        return Err(error("The offline clip falls outside the supported timeline."));
    }
    let name = entry.path.file_stem().and_then(std::ffi::OsStr::to_str).unwrap_or("Offline Audio").to_string();

    let session = engine.session_mut();
    let source = SourceId(session.alloc());
    session.sources.push(Source {
        id: source,
        name: name.clone(),
        path: path.into(),
        channels: audio.channels,
        frames: frames as u64,
        sample_rate: rate,
        format: audio.format,
        time_reference: 0,
        unsaved: false,
    });
    native_source::set_digest(session, source, &audio.fingerprint);
    native_source::set_external_link(session, source, true);
    native_source::set_catalog_placement(session, source, true);
    let track = target.unwrap_or_else(|| {
        let track = session.add_track(TrackKind::Audio, ChannelFormat::for_channels(usize::from(audio.channels)), Some(&name));
        crate::no_input::assign_first_input(session, track)
    });
    let clip = session.new_clip_id();
    crate::edit::place_clip(session, track, Clip::audio(clip, name, source, 0, at, duration));
    Ok(json!({"track": track, "clip": clip, "source": source, "frames": frames}))
}

/// An immutable request for one linked source. Its saved identity is checked again before publish.
#[derive(Clone)]
pub struct CatalogPlaceholder {
    pub source: Source,
    fingerprint: String,
}

impl CatalogPlaceholder {
    pub fn pending(session: &Session) -> Vec<Self> {
        session
            .sources
            .iter()
            .filter_map(|source| {
                if session.pool.contains(source.id) || !native_source::has_catalog_placement(session, source.id) {
                    return None;
                }
                Some(Self { source: source.clone(), fingerprint: native_source::digest(session, source.id)?.into() })
            })
            .collect()
    }

    /// Verify and decode on a worker thread. An incompatible file never fills the placeholder.
    pub fn decode(&self) -> Result<Arc<SourceAudio>> {
        let path = Path::new(&self.source.path);
        if !path.is_absolute() {
            return Err(error("The catalog placeholder has no absolute audio path."));
        }
        let bytes = native_source::verified_bytes(path, &self.fingerprint)?;
        let audio = decode_source(&bytes, path.extension().and_then(std::ffi::OsStr::to_str), self.source.sample_rate).map_err(error)?;
        if audio.frames() as u64 != self.source.frames || audio.buffer.num_channels() != self.source.channels {
            return Err(error("The audio does not match the catalog placeholder's length or channels."));
        }
        Ok(audio)
    }

    /// Fill the audio pool without editing the saved source, timeline, or undo history.
    pub fn publish(&self, engine: &mut Engine, audio: Arc<SourceAudio>) -> bool {
        let session = engine.session();
        let id = self.source.id;
        if session.pool.contains(id)
            || session.source(id) != Some(&self.source)
            || session.sample_rate.hz() != self.source.sample_rate
            || !native_source::has_catalog_placement(session, id)
            || native_source::digest(session, id) != Some(self.fingerprint.as_str())
            || audio.frames() as u64 != self.source.frames
            || audio.buffer.num_channels() != self.source.channels
            || audio.buffer.sample_rate != self.source.sample_rate
        {
            return false;
        }
        engine.runtime_session_mut().pool.insert(id, audio);
        true
    }
}

fn error(message: impl Into<String>) -> EngineError {
    EngineError::Io(message.into())
}
