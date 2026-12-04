use super::{WorkspaceAudioInspection, inspect_workspace_audio, open_checked_file};
use crate::{EngineError, Result, file_access};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{Metadata, OpenOptions};
use std::io::Read;
use std::path::Path;
use std::time::SystemTime;

const CACHE_FORMAT: u16 = 1;
const MAX_ENTRY_BYTES: u64 = 32 * 1024;

/// The revision of a library file that the browser last inspected.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct WorkspaceFileVersion {
    bytes: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}

impl WorkspaceFileVersion {
    pub(super) fn has_modified_time(&self) -> bool {
        self.modified.is_some()
    }

    pub(super) fn same_content_revision(&self, other: &Self) -> bool {
        self.modified.is_some() && self.modified == other.modified && self.bytes == other.bytes
    }

    /// Check the read scope before probing the selected file's revision.
    pub fn read(path: &Path) -> Result<Self> {
        file_access::check_read(path).map_err(EngineError::Io)?;
        let info = std::fs::metadata(path).map_err(|error| EngineError::Io(format!("{}: {error}", path.display())))?;
        Ok(Self::from_metadata(&info))
    }

    fn from_metadata(info: &Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            bytes: info.len(),
            modified: info.modified().ok(),
            created: info.created().ok(),
            #[cfg(unix)]
            identity: (info.dev(), info.ino(), info.ctime(), info.ctime_nsec()),
        }
    }
}

#[derive(Deserialize, Serialize)]
struct Entry {
    format: u16,
    key: [u8; 32],
    version: WorkspaceFileVersion,
    report: WorkspaceAudioInspection,
}

/// Read or generate the peaks for a library file. The cache is private to the desktop profile.
/// It has a fixed set of 256 slots, with a full digest in each slot to detect collisions.
pub fn inspect_cached_workspace_waveform(path: &Path, cache: &Path, canceled: impl Fn() -> bool) -> Result<Option<WorkspaceAudioInspection>> {
    if canceled() {
        return Ok(None);
    }
    // Confirm that the source is still a readable regular file before returning cached data.
    let (source, canonical) = open_checked_file(path)?;
    let version = source.metadata().ok().map(|info| WorkspaceFileVersion::from_metadata(&info));
    drop(source);
    let Some(version) = version.filter(|version| version.modified.is_some()) else {
        return inspect_workspace_audio(path, false, canceled);
    };
    let key: [u8; 32] = Sha256::digest(canonical.as_os_str().as_encoded_bytes()).into();
    let slot = cache.join(format!("{:02x}.json", key[0]));
    if let Some(report) = lookup(&slot, key, &version) {
        return Ok((!canceled()).then_some(report));
    }
    let report = inspect_workspace_audio(path, false, &canceled)?;
    if let Some(report) = &report
        && !canceled()
        && WorkspaceFileVersion::read(path).is_ok_and(|current| current == version)
    {
        store(cache, &slot, Entry { format: CACHE_FORMAT, key, version, report: report.clone() });
    }
    Ok(report)
}

fn lookup(slot: &Path, key: [u8; 32], version: &WorkspaceFileVersion) -> Option<WorkspaceAudioInspection> {
    let (cached, _) = open_checked_file(slot).ok()?;
    let mut bytes = Vec::new();
    cached.take(MAX_ENTRY_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_ENTRY_BYTES {
        return None;
    }
    let entry: Entry = serde_json::from_slice(&bytes).ok()?;
    (entry.format == CACHE_FORMAT && entry.key == key && entry.version == *version && valid(&entry.report)).then_some(entry.report)
}

fn valid(report: &WorkspaceAudioInspection) -> bool {
    report.sample_rate > 0
        && (1..=super::MAX_PREVIEW_FRAMES).contains(&report.preview_frames)
        && report.source_frames.is_none_or(|frames| frames >= report.preview_frames as u64)
        && report.bpm.is_none()
        && report.waveform.len() == report.preview_frames.min(super::WAVEFORM_COLUMNS)
        && report.waveform.iter().all(|&(low, high)| (-1.0..=0.0).contains(&low) && (0.0..=1.0).contains(&high))
}

fn store(cache: &Path, slot: &Path, entry: Entry) {
    let Ok(bytes) = serde_json::to_vec(&entry) else { return };
    if bytes.len() as u64 <= MAX_ENTRY_BYTES {
        let _ = write_profile_slot(cache, slot, "peaks.tmp", &bytes);
    }
}

pub(super) fn write_profile_slot(cache: &Path, slot: &Path, temporary: &str, bytes: &[u8]) -> Result<()> {
    with_profile_writer(cache, || crate::io::replace_file(&cache.join(temporary), slot, bytes))
}

pub(super) fn with_profile_writer<T>(cache: &Path, write: impl FnOnce() -> Result<T>) -> Result<T> {
    crate::io::make_dir(cache)?;
    let lock_path = cache.join("writer.lock");
    file_access::check_write(&lock_path).map_err(EngineError::Io)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|error| EngineError::Io(format!("{}: {error}", lock_path.display())))?;
    // Readers see a whole entry through the atomic rename. Serialize writers across processes
    // so they can reuse a single bounded temporary filename and recover interrupted writes.
    if !lock.metadata().is_ok_and(|info| info.is_file()) {
        return Err(EngineError::Io(format!("{}: not a regular file", lock_path.display())));
    }
    lock.try_lock().map_err(|error| EngineError::Io(format!("{}: {error}", lock_path.display())))?;
    write()
}
