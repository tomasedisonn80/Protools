//! Copy a single online linked recording into the current project without changing its source ID.

use super::{
    Engine, EngineError, MediaWrites, Path, PathBuf, Result, SourceId, Value, audio_source_file, json, managed_audio_path, native_source, pcm_depth,
    sanitize_name, split_source, sync_dir, write_managed_audio,
};

fn project_folder(engine: &Engine) -> Option<PathBuf> {
    let path = Path::new(engine.path.as_deref()?);
    if path.extension().and_then(std::ffi::OsStr::to_str).is_some_and(|ext| ext.eq_ignore_ascii_case(super::BUNDLE_EXTENSION)) {
        return None;
    }
    let project = std::path::absolute(path).ok()?;
    project.parent().map(Path::to_path_buf)
}

/// Whether the Clip List has an online external audio file that can be collected.
pub fn can_collect_audio_source(engine: &Engine, source: SourceId) -> bool {
    if cfg!(target_arch = "wasm32") || engine.transport.recording {
        return false;
    }
    let session = engine.session();
    let Some(entry) = session.source(source) else { return false };
    let Some(project) = project_folder(engine) else { return false };
    !entry.unsaved
        && session.pool.contains(source)
        && native_source::extension(entry.format).is_some()
        && super::adm_link::stored(session, source).is_none()
        && split_source::channel_paths(session, entry).is_none()
        && audio_source_file(engine, source).is_ok_and(|file| managed_audio_path(&file, &project.join("Audio Files")).is_none())
}

pub(crate) fn collect_audio_source(engine: &mut Engine, source: SourceId) -> Result<Value> {
    if cfg!(target_arch = "wasm32") {
        return Err(EngineError::Io("Collecting external audio requires the desktop filesystem".into()));
    }
    if engine.transport.recording {
        return Err(EngineError::Io("Stop recording before collecting audio".into()));
    }
    let project = project_folder(engine).ok_or_else(|| EngineError::Io("Save the current session before collecting external audio".into()))?;
    let audio_dir = project.join("Audio Files");
    let session = engine.session();
    let index =
        session.sources.iter().position(|entry| entry.id == source).ok_or_else(|| EngineError::Io("The audio source is unavailable".into()))?;
    let entry = &session.sources[index];
    let audio = session.pool.get(source).ok_or_else(|| EngineError::Io("Relink the offline audio before collecting it".into()))?;
    let extension =
        native_source::extension(entry.format).ok_or_else(|| EngineError::Io("Collecting external audio requires linked WAV or AIFF".into()))?;
    if super::adm_link::stored(session, source).is_some() {
        return Err(EngineError::Io("Use Save Session Copy to collect the logical channels of a linked ADM master".into()));
    }
    if entry.unsaved {
        return Err(EngineError::Io("Save the current session to collect audio that is still pending import".into()));
    }

    if split_source::channel_paths(session, entry).is_some() {
        return Err(EngineError::Io("Collecting external audio requires a single media file, not a split-channel source".into()));
    }

    let file = audio_source_file(engine, source).map_err(EngineError::Io)?;
    if managed_audio_path(&file, &audio_dir).is_some() {
        return Err(EngineError::Io("The audio source is already in the project's Audio Files folder".into()));
    }
    let (bytes, digest) = match native_source::digest(session, source) {
        Some(digest) => (native_source::verified_bytes(&file, digest)?, digest.to_owned()),
        None => {
            let bytes = native_source::compatible_bytes(&file, entry.format, &audio.buffer)
                .ok_or_else(|| EngineError::Io("The external file does not match the session's decoded PCM".into()))?;
            let digest = native_source::fingerprint(&bytes);
            (bytes, digest)
        }
    };
    let stem = sanitize_name(&entry.name);
    let depth = pcm_depth::read(&bytes, entry.format);
    let mut media = MediaWrites::default();
    media.mkdir(&audio_dir, false)?;
    let (path, copied) = write_managed_audio(&audio_dir, Path::new(""), &stem, extension, &bytes, true, &mut media)?;
    sync_dir(&audio_dir);
    sync_dir(&project);
    // Keep updates after all fallible file work. The original recording and in-memory audio are
    // retained, so every playlist and other use of this source follows the same managed file.
    let session = engine.session_mut();
    session.sources[index].path.clone_from(&path);
    native_source::set_digest(session, source, &digest);
    pcm_depth::set(session, source, depth);
    media.commit();
    let disk_path = project.join(&path);
    Ok(json!({"source": source, "path": path, "file": disk_path, "copied": copied}))
}
