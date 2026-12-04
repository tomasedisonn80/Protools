//! Open an independent project with portable names for its original audio media.

use super::{
    Engine, EngineError, MediaWrites, Path, PathBuf, Result, SaveOptions, Session, SourceId, source_folders, split_output_names, split_source,
    write_session_files,
};
use serde::Serialize;
use soundcraft_model::Source;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize)]
pub(crate) struct Recovery {
    path: PathBuf,
    audio: Vec<MediaName>,
}

#[derive(Serialize)]
struct MediaName {
    source: SourceId,
    original: String,
    copy: String,
    collision: bool,
}

fn original_paths(session: &Session, source: &Source) -> Vec<String> {
    split_source::channel_paths(session, source).unwrap_or_else(|| vec![source.path.clone()])
}

fn reserve_names(stems: &mut BTreeSet<String>, base: &str, split_channels: usize) -> Result<(String, bool)> {
    for suffix in 0..10_000 {
        let stem = if suffix == 0 { base.to_owned() } else { format!("{base}_{suffix:02}") };
        let keys = if split_channels > 1 { split_output_names(&stem, "wav", split_channels) } else { vec![stem.clone()] };
        let keys: Vec<_> = keys.into_iter().map(|key| key.to_lowercase()).collect();
        if keys.iter().all(|key| !stems.contains(key)) {
            stems.extend(keys);
            return Ok((stem, suffix != 0));
        }
    }
    Err(EngineError::Io(format!("No portable media name remains for {base}")))
}

/// Read the selected source normally, then publish a new project only in the requested folder.
/// The existing project and its media are never opened for writing.
pub(crate) fn open(engine: &mut Engine, original: &Path, folder: &Path) -> Result<Recovery> {
    if cfg!(target_arch = "wasm32") || folder.as_os_str().is_empty() {
        return Err(EngineError::Io("Choose a new recovery folder in the desktop app".into()));
    }
    let original = std::path::absolute(original).map_err(|error| EngineError::Io(error.to_string()))?;
    let copy = std::path::absolute(folder).map_err(|error| EngineError::Io(error.to_string()))?;
    crate::file_access::check_write(&copy).map_err(EngineError::Io)?;
    let (session, missing) = super::session::read_linked_session(&original, &original)?;
    if let Some(problem) = missing.first() {
        return Err(EngineError::Io(format!("Cannot recover a complete copy because media is unavailable: {problem}")));
    }
    let name = source_folders::portable_component(&session.name);
    let path = copy.join(format!("{name}.{}", soundcraft_model::SESSION_EXTENSION));
    let path_text = path.to_str().ok_or_else(|| EngineError::Io("The recovery path must be valid Unicode".into()))?;
    let mut used = BTreeSet::new();
    let mut stems = BTreeMap::new();
    let mut paths = BTreeMap::new();
    for source in &session.sources {
        let files = original_paths(&session, source);
        let stem =
            if files.len() == 1 { Path::new(&files[0]).file_stem().and_then(std::ffi::OsStr::to_str).unwrap_or(&source.name) } else { &source.name };
        let base = source_folders::portable_component(stem);
        let (stem, collision) = reserve_names(&mut used, &base, files.len())?;
        stems.insert(source.id, stem);
        paths.insert(source.id, (files, collision));
    }
    let mut destination = MediaWrites::default();
    destination.mkdir(&copy, true)?;
    let options =
        SaveOptions { exclusive: true, pictures: true, preserve_compatible: true, complete_audio: true, recovery_stems: stems, ..Default::default() };
    let (saved, _, saved_path) = write_session_files(&session, path_text, options)?;
    let mut audio = Vec::new();
    for source in &saved.sources {
        let Some((files, collision)) = paths.remove(&source.id) else { continue };
        audio.extend(files.into_iter().zip(original_paths(&saved, source)).map(|(original, copy)| MediaName {
            source: source.id,
            original,
            copy,
            collision,
        }));
    }
    destination.commit();
    engine.replace_session(saved);
    engine.path = Some(path_text.to_owned());
    Ok(Recovery { path: saved_path, audio })
}
