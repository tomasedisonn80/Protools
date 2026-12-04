//! One logical multichannel source backed by one mono file per track channel.
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use soundcraft_model::{Session, Source, SourceId};

use super::{AudioBuffer, EngineError, MAX_IMPORT_SAMPLES, Result, read_file, session::decode_buffer, stored_path};

const PREFIX: &str = "source.split.";

pub(crate) fn saved_flags(session: &Session) -> Vec<String> {
    session.edit.flags.iter().filter(|flag| flag.starts_with(PREFIX)).cloned().collect()
}

pub(crate) fn channel_paths(session: &Session, source: &Source) -> Option<Vec<String>> {
    let prefix = format!("{PREFIX}{}=", source.id.0);
    session.edit.flags.range(prefix.clone()..).next().and_then(|flag| {
        let paths: Vec<String> = serde_json::from_str(flag.strip_prefix(&prefix)?).ok()?;
        (paths.len() == usize::from(source.channels) && (2..=16).contains(&paths.len()) && paths.first() == Some(&source.path)).then_some(paths)
    })
}

pub(crate) fn set_paths(session: &mut Session, source: SourceId, paths: &[String]) -> Result<()> {
    let prefix = format!("{PREFIX}{}=", source.0);
    let encoded = serde_json::to_string(paths).map_err(|error| EngineError::Io(error.to_string()))?;
    session.edit.flags.retain(|flag| !flag.starts_with(&prefix));
    session.edit.flags.insert(format!("{prefix}{encoded}"));
    Ok(())
}

pub(crate) fn clear(session: &mut Session) {
    session.edit.flags.retain(|flag| !flag.starts_with(PREFIX));
}

pub(crate) fn remove(session: &mut Session, source: SourceId) {
    let prefix = format!("{PREFIX}{}=", source.0);
    session.edit.flags.retain(|flag| !flag.starts_with(&prefix));
}

pub(crate) fn resolve(paths: &[String], document: &Path) -> Result<Vec<PathBuf>> {
    paths.iter().map(|path| stored_path(path, document).map_err(|why| EngineError::Io(format!("{path}: {why}")))).collect()
}

/// Read each channel once and use only frames present in every channel. Different lengths can
/// occur when disk I/O stops one channel of a live recording before the others.
pub(crate) fn load(paths: &[PathBuf], rate: u32) -> Result<(AudioBuffer, bool)> {
    load_with(paths, rate, |_, _| {})
}

pub(super) fn load_for_peaks(paths: &[PathBuf], rate: u32) -> Result<(AudioBuffer, [u8; 32])> {
    let mut hash = Sha256::new();
    hash.update(rate.to_le_bytes());
    let (audio, _) = load_with(paths, rate, |path, bytes| super::session_peaks::hash_media(&mut hash, path, bytes))?;
    Ok((audio, hash.finalize().into()))
}

fn load_with(paths: &[PathBuf], rate: u32, mut observe: impl FnMut(&Path, &[u8])) -> Result<(AudioBuffer, bool)> {
    let mut channels = Vec::with_capacity(paths.len());
    for path in paths {
        let bytes = read_file(path)?;
        observe(path, &bytes);
        let audio = decode_buffer(&bytes, path.extension().and_then(std::ffi::OsStr::to_str), rate)
            .map_err(|why| EngineError::Io(format!("{}: {why}", path.display())))?;
        if audio.channels.len() != 1 || audio.frames() > MAX_IMPORT_SAMPLES / paths.len().max(1) {
            return Err(EngineError::Io(format!("{}: expected a mono channel within the split take’s size limit", path.display())));
        }
        channels.extend(audio.channels);
    }
    let frames = channels.iter().map(Vec::len).min().unwrap_or_default();
    let shortened = channels.iter().any(|channel| channel.len() != frames);
    for channel in &mut channels {
        channel.truncate(frames);
    }
    Ok((AudioBuffer { sample_rate: rate, channels }, shortened))
}
