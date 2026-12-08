//! Cooperative writer markers in the project directory. A shared filesystem must provide
//! atomic exclusive creation and a consistent view of the marker to all clients.

use crate::{EngineError, Result};
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

pub(crate) struct Writer {
    marker: PathBuf,
    token: String,
}

fn error(path: &Path, why: impl std::fmt::Display) -> EngineError {
    EngineError::Io(format!("{}: {why}", path.display()))
}

fn marker(path: &Path) -> Result<Option<PathBuf>> {
    let Some(target) = super::session_writer_target(path)? else { return Ok(None) };
    let parent = target.parent().ok_or_else(|| error(path, "expected a session directory"))?;
    let name = target.file_name();
    let mut name = name.ok_or_else(|| error(path, "expected a session filename"))?.to_owned();
    name.push(".soundcraft-writer");
    Ok(Some(parent.join(name)))
}

pub(super) fn has_writer(path: &Path) -> Result<bool> {
    let Some(marker) = marker(path)? else { return Ok(false) };
    match super::path_kind(&marker) {
        Ok(_) => Ok(true),
        Err(why) if why.kind() == ErrorKind::NotFound => Ok(false),
        Err(why) => Err(error(&marker, why)),
    }
}

pub(crate) fn busy(path: &Path) -> EngineError {
    error(path, "another client is editing this session. Save to a separate session file or close the other client and reopen.")
}

impl Writer {
    pub(super) fn matches(&self, path: &Path) -> Result<bool> {
        Ok(marker(path)?.as_ref() == Some(&self.marker))
    }

    pub(super) fn acquire(path: &Path) -> Result<Option<Self>> {
        let Some(marker) = marker(path)? else { return Ok(None) };
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let instant = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
        let token = format!("SoundCraft session writer {} {instant} {}\n", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        match super::create_writer_marker(&marker, token.as_bytes()) {
            Ok(()) => {}
            Err(why) if why.kind() == ErrorKind::AlreadyExists => return Ok(None),
            Err(why) => return Err(error(&marker, why)),
        }
        Ok(Some(Self { marker, token }))
    }
}

/// Hold a marker during an ordinary native save, or reuse the open session's existing claim.
/// No marker can exist in a directory that does not exist yet.
pub(crate) fn for_save(path: &Path, owner: Option<&Writer>) -> Result<Option<Writer>> {
    if let Some(owner) = owner
        && owner.matches(path)?
    {
        return if owner.still_owns_marker() { Ok(None) } else { Err(busy(path)) };
    }
    if marker(path)?.is_none() {
        return Ok(None);
    }
    Writer::acquire(path)?.map(Some).ok_or_else(|| busy(path))
}

impl Writer {
    fn still_owns_marker(&self) -> bool {
        super::writer_marker_matches(&self.marker, self.token.as_bytes())
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        // Do not remove someone else's marker if the original was manually cleared or replaced.
        if self.still_owns_marker() {
            let _ = super::remove_file_checked(&self.marker);
        }
    }
}
