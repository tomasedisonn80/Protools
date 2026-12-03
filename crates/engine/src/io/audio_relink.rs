use super::{Engine, EngineError, Path, Result, Session, SourceId, Value, find_identified_audio, import, json, managed_audio_path, native_source};
use soundcraft_model::FileFormat;

/// Whether an audio source has a persistent fingerprint for identity-based relinking.
pub fn has_audio_identity(session: &Session, source: SourceId) -> bool {
    native_source::digest(session, source).is_some()
}

pub(crate) fn relink_audio_identity(engine: &mut Engine, source: SourceId, folder: &Path) -> Result<Value> {
    if cfg!(target_arch = "wasm32") {
        return Err(EngineError::Io("Relinking audio by identity requires the desktop filesystem".into()));
    }
    let session = engine.session();
    let original = session.source(source).ok_or_else(|| EngineError::Io("The audio source is unavailable".into()))?;
    let fingerprint = native_source::digest(session, source).ok_or_else(|| EngineError::Io("The source has no saved audio fingerprint".into()))?;
    let (bytes, sha256) = fingerprint.split_once(':').ok_or_else(|| EngineError::Io("Invalid saved audio fingerprint".into()))?;
    let bytes = bytes
        .parse::<u64>()
        .ok()
        .filter(|len| *len > 0 && *len <= native_source::MAX_NATIVE_BYTES)
        .ok_or_else(|| EngineError::Io("Invalid saved audio file size".into()))?;
    if sha256.len() != 64 || !sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(EngineError::Io("Invalid saved audio fingerprint".into()));
    }
    let file = find_identified_audio(folder, bytes, sha256)?;
    let path = file.to_str().ok_or_else(|| EngineError::Io("The audio path must be valid Unicode".into()))?;
    let bytes = native_source::verified_bytes(&file, fingerprint)?;
    let (info, audio) = import::decode_import_bytes(path, &bytes, session.sample_rate.hz(), true)?;
    if FileFormat::of(&info) != original.format || info.channels != original.channels || audio.frames() as u64 != original.frames {
        return Err(EngineError::Io("The identified file does not match the source's saved format, width or length".into()));
    }
    let managed = session.folder.as_ref().and_then(|folder| managed_audio_path(&file, &folder.join("Audio Files")));
    let external = managed.is_none();
    let updated = managed.unwrap_or_else(|| path.to_owned());
    let link_origin =
        engine.path.as_deref().map(Path::new).map(Path::to_path_buf).or_else(|| session.folder.as_ref().map(|folder| folder.join("Session.scraft")));
    if let Some(document) = link_origin {
        super::stored_path(&updated, &document).map_err(EngineError::Io)?;
    }
    let session = engine.session_mut();
    let original =
        session.sources.iter_mut().find(|entry| entry.id == source).ok_or_else(|| EngineError::Io("The audio source is unavailable".into()))?;
    original.path.clone_from(&updated);
    original.unsaved = false;
    native_source::set_external_link(session, source, external);
    session.pool.insert(source, audio);
    Ok(json!({"source": source, "path": updated}))
}
