use super::{
    Arc, Engine, EngineError, Path, Result, Session, SourceAudio, SourceId, Value, find_identified_audio, import, json, managed_audio_path,
    native_source, pcm_depth, read_interchange_file,
};
use soundcraft_model::FileFormat;

mod search;
pub use search::{AudioCandidate, AudioCandidateKind, MissingAudioReport, MissingAudioSearch, MissingAudioSource};

/// Whether an audio source has a persistent fingerprint for identity-based relinking.
pub fn has_audio_identity(session: &Session, source: SourceId) -> bool {
    native_source::digest(session, source).is_some()
}

/// Whether a missing source has the saved representation needed to check a substitute.
pub fn can_substitute_audio(session: &Session, source: SourceId) -> bool {
    session.source(source).is_some() && !session.pool.contains(source) && pcm_depth::get(session, source).is_some()
}

pub(crate) fn relink_audio_identity(engine: &mut Engine, source: SourceId, folder: &Path) -> Result<Value> {
    if cfg!(target_arch = "wasm32") {
        return Err(EngineError::Io("Relinking audio by identity requires the desktop filesystem".into()));
    }
    let session = engine.session();
    session.source(source).ok_or_else(|| EngineError::Io("The audio source is unavailable".into()))?;
    let fingerprint = native_source::digest(session, source).ok_or_else(|| EngineError::Io("The source has no saved audio fingerprint".into()))?;
    let (bytes, sha256) = parse_fingerprint(fingerprint).ok_or_else(|| EngineError::Io("Invalid saved audio fingerprint".into()))?;
    let file = find_identified_audio(folder, bytes, sha256)?;
    let fingerprint = fingerprint.to_owned();
    restore_identified_audio(engine, source, &file, &fingerprint)
}

fn parse_fingerprint(fingerprint: &str) -> Option<(u64, &str)> {
    let (bytes, sha256) = fingerprint.split_once(':')?;
    let bytes = bytes.parse::<u64>().ok().filter(|len| *len > 0 && *len <= native_source::MAX_NATIVE_BYTES)?;
    (sha256.len() == 64 && sha256.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some((bytes, sha256))
}

fn restore_identified_audio(engine: &mut Engine, source: SourceId, file: &Path, fingerprint: &str) -> Result<Value> {
    let session = engine.session();
    let original = session.source(source).ok_or_else(|| EngineError::Io("The audio source is unavailable".into()))?;
    let path = file.to_str().ok_or_else(|| EngineError::Io("The audio path must be valid Unicode".into()))?;
    let bytes = native_source::verified_bytes(file, fingerprint)?;
    let (info, audio) = import::decode_import_bytes(path, &bytes, session.sample_rate.hz(), true)?;
    if FileFormat::of(&info) != original.format || info.channels != original.channels || audio.frames() as u64 != original.frames {
        return Err(EngineError::Io("The identified file does not match the source's saved format, width or length".into()));
    }
    publish_link(engine, source, file, audio, None, pcm_depth::read(&bytes, FileFormat::of(&info)))
}

pub(crate) fn confirm_audio_relink(engine: &mut Engine, source: SourceId, file: &Path, fingerprint: &str) -> Result<Value> {
    if cfg!(target_arch = "wasm32") || engine.session().pool.contains(source) {
        return Err(EngineError::Io("Choose an offline audio source in the desktop app".into()));
    }
    parse_fingerprint(fingerprint).ok_or_else(|| EngineError::Io("The candidate has no valid audio fingerprint".into()))?;
    let file = std::path::absolute(file).map_err(|error| EngineError::Io(error.to_string()))?;
    if let Some(saved) = native_source::digest(engine.session(), source) {
        if saved != fingerprint {
            return Err(EngineError::Io("The candidate does not match the source's saved audio identity".into()));
        }
        restore_identified_audio(engine, source, &file, fingerprint)
    } else {
        substitute_verified_audio(engine, source, &file, Some(fingerprint))
    }
}

pub(crate) fn substitute_missing_audio(engine: &mut Engine, source: SourceId, file: &Path) -> Result<Value> {
    substitute_verified_audio(engine, source, file, None)
}

fn substitute_verified_audio(engine: &mut Engine, source: SourceId, file: &Path, fingerprint: Option<&str>) -> Result<Value> {
    if cfg!(target_arch = "wasm32") {
        return Err(EngineError::Io("Substituting audio requires the desktop filesystem".into()));
    }
    let session = engine.session();
    let original = session.source(source).ok_or_else(|| EngineError::Io("The audio source is unavailable".into()))?;
    if session.pool.contains(source) {
        return Err(EngineError::Io("Choose an offline source to substitute its audio".into()));
    }
    let depth = pcm_depth::get(session, source).ok_or_else(|| EngineError::Io("The source's original PCM bit depth was not saved".into()))?;
    let file = std::path::absolute(file).map_err(|error| EngineError::Io(error.to_string()))?;
    let path = file.to_str().ok_or_else(|| EngineError::Io("The audio path must be valid Unicode".into()))?;
    let bytes = match fingerprint {
        Some(expected) => native_source::verified_bytes(&file, expected)?,
        None => read_interchange_file(&file, native_source::MAX_NATIVE_BYTES)?,
    };
    let info = craft_audio::probe(&bytes, file.extension().and_then(std::ffi::OsStr::to_str)).map_err(|error| EngineError::Io(error.to_string()))?;
    if info.codec != craft_audio::CodecId::Pcm
        || FileFormat::of(&info) != original.format
        || info.sample_rate != original.sample_rate
        || info.channels != original.channels
        || pcm_depth::read(&bytes, original.format) != Some(depth)
    {
        return Err(EngineError::Io("The substitute must match the saved container, sample rate, channel count and PCM bit depth".into()));
    }
    if info.frames < original.frames {
        return Err(EngineError::Io("The substitute is too short to keep the source's saved clip offsets and extents".into()));
    }
    let (_, audio) = import::decode_import_bytes(path, &bytes, session.sample_rate.hz(), true)?;
    if (audio.frames() as u64) < original.frames {
        return Err(EngineError::Io("The substitute is too short to keep the source's saved clip offsets and extents".into()));
    }
    let fingerprint = native_source::fingerprint(&bytes);
    publish_link(engine, source, &file, audio, Some(&fingerprint), Some(depth))
}

fn publish_link(
    engine: &mut Engine,
    source: SourceId,
    file: &Path,
    audio: Arc<SourceAudio>,
    fingerprint: Option<&str>,
    depth: Option<pcm_depth::Depth>,
) -> Result<Value> {
    let session = engine.session();
    let path = file.to_str().ok_or_else(|| EngineError::Io("The audio path must be valid Unicode".into()))?;
    let managed = session.folder.as_ref().and_then(|folder| managed_audio_path(file, &folder.join("Audio Files")));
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
    original.frames = audio.frames() as u64;
    if let Some(fingerprint) = fingerprint {
        native_source::set_digest(session, source, fingerprint);
    }
    pcm_depth::set(session, source, depth);
    native_source::set_external_link(session, source, external);
    session.pool.insert(source, audio);
    Ok(json!({"source": source, "path": updated}))
}
