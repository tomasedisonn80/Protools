//! Native imports keep the exact file bytes. A digest ties the pending copy to the audio the
//! import decoded, so editing or replacing the external file cannot silently change the session.
use sha2::{Digest, Sha256};
use soundcraft_model::{FileFormat, Session, SourceId};

use super::{EngineError, Path, Result, read_interchange_file};

const PREFIX: &str = "source.native.";
pub(super) const MAX_NATIVE_BYTES: u64 = 8 << 30;

pub(crate) fn digest(session: &Session, id: SourceId) -> Option<&str> {
    let prefix = format!("{PREFIX}{}=", id.0);
    session.edit.flags.range(prefix.clone()..).next()?.strip_prefix(&prefix)
}

pub(crate) fn set_digest(session: &mut Session, source: SourceId, digest: &str) {
    remove(session, source);
    session.edit.flags.insert(format!("{PREFIX}{}={digest}", source.0));
}

pub(crate) fn remove(session: &mut Session, source: SourceId) {
    let prefix = format!("{PREFIX}{}=", source.0);
    session.edit.flags.retain(|flag| !flag.starts_with(&prefix));
}

pub(crate) fn saved_flags(session: &Session) -> impl Iterator<Item = String> + '_ {
    session.edit.flags.iter().filter(|flag| flag.starts_with(PREFIX)).cloned()
}

pub(crate) fn clear(session: &mut Session) {
    session.edit.flags.retain(|flag| !flag.starts_with(PREFIX));
}

pub(super) fn fingerprint(bytes: &[u8]) -> String {
    format!("{}:{:x}", bytes.len(), Sha256::digest(bytes))
}

pub(super) fn verified_bytes(path: &Path, expected: &str) -> Result<Vec<u8>> {
    let size = expected
        .split_once(':')
        .and_then(|(size, _)| size.parse::<u64>().ok())
        .filter(|size| *size <= MAX_NATIVE_BYTES)
        .ok_or_else(|| EngineError::Io(format!("{}: invalid native audio fingerprint", path.display())))?;
    let bytes = read_interchange_file(path, size)?;
    if fingerprint(&bytes) == expected {
        Ok(bytes)
    } else {
        Err(EngineError::Io(format!("{}: the native audio differs from the imported file; restore it or import it again", path.display())))
    }
}

pub(super) fn extension(format: FileFormat) -> Option<&'static str> {
    match format {
        FileFormat::Wav => Some("wav"),
        FileFormat::Aiff => Some("aif"),
        _ => None,
    }
}
