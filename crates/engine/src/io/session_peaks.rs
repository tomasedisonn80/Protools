//! Disposable peak pyramids for audio managed by a native session.

use super::{canonical_path, create_dir_new, open_checked_file, replace_with_owned_temp, write_new_session_file};
use craft_audio::{
    AudioBuffer,
    peaks::{BLOCK, FANOUT, Peaks},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use soundcraft_model::SourceAudio;
use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

const FORMAT: u16 = 1;
const OWNER: &[u8] = b"SoundCraft session waveform cache\n";
const MAX_ENTRY_BYTES: usize = 32 * 1024 * 1024;
const SLOTS: u8 = 32;
const CHECKSUM_BYTES: usize = 32;

pub(super) struct SessionPeakCache {
    folder: PathBuf,
    media: PathBuf,
    reused: usize,
    generated: usize,
    queued: usize,
}

#[derive(Clone)]
pub(super) struct PeakCacheKey {
    slot: PathBuf,
    content: [u8; 32],
}

#[derive(Deserialize)]
struct Entry {
    format: u16,
    content: [u8; 32],
    peaks: Vec<Peaks>,
}

#[derive(Serialize)]
struct EntryRef<'a> {
    format: u16,
    content: [u8; 32],
    peaks: &'a [Peaks],
}

impl SessionPeakCache {
    pub(super) fn new(document: &Path) -> Option<Self> {
        if cfg!(target_arch = "wasm32") {
            return None;
        }
        let folder = document.parent()?;
        let root = canonical_path(if folder.as_os_str().is_empty() { Path::new(".") } else { folder }).ok()?;
        Some(Self { folder: root.join(".soundcraft-waveform-peaks"), media: root.join("Audio Files"), reused: 0, generated: 0, queued: 0 })
    }

    /// Cache only items physically stored in this project's media folder.
    pub(super) fn slot<'a>(&self, paths: impl IntoIterator<Item = &'a Path>, sample_rate: u32) -> Option<PathBuf> {
        let mut salt = Sha256::new();
        salt.update(sample_rate.to_le_bytes());
        let mut any = false;
        for path in paths {
            let canonical = canonical_path(path).ok()?;
            if !canonical.starts_with(&self.media) {
                return None;
            }
            let name = canonical.as_os_str().as_encoded_bytes();
            salt.update(name.len().to_le_bytes());
            salt.update(name);
            any = true;
        }
        let slot = salt.finalize()[0] % SLOTS;
        any.then(|| self.folder.join(format!("{slot:02x}.peaks")))
    }

    pub(super) fn trace(&self) -> Option<String> {
        if self.queued > 0 {
            Some(format!("Managed waveform peaks reused: {}, queued: {}.", self.reused, self.queued))
        } else {
            (self.reused + self.generated > 0).then(|| format!("Managed waveform peaks reused: {}, generated: {}.", self.reused, self.generated))
        }
    }
}

/// A document's outstanding display work and completed peak data.
#[derive(Default)]
pub(crate) struct SessionWaveforms {
    jobs: VecDeque<SessionWaveformJob>,
    active: Option<Weak<SourceAudio>>,
    detail: HashMap<usize, SessionWaveformResult>,
}

impl SessionWaveforms {
    pub(crate) fn next(&mut self) -> Option<SessionWaveformJob> {
        self.active = None;
        while let Some(job) = self.jobs.pop_front() {
            if job.audio.strong_count() != 0 {
                self.active = Some(job.audio.clone());
                return Some(job);
            }
        }
        None
    }

    pub(crate) fn install(&mut self, result: SessionWaveformResult) {
        if self.active.take().is_some_and(|audio| Weak::ptr_eq(&audio, &result.audio)) && result.audio.strong_count() != 0 {
            self.detail.insert(result.audio.as_ptr() as usize, result);
        }
    }

    pub(crate) fn peaks<'a>(&'a self, audio: &'a SourceAudio) -> &'a [Peaks] {
        if !audio.peaks.is_empty() {
            return &audio.peaks;
        }
        self.detail.get(&(std::ptr::from_ref(audio) as usize)).map_or(&[], |result| &result.peaks)
    }
}

/// Immutable source data for a single off-thread waveform build.
#[derive(Clone)]
pub struct SessionWaveformJob {
    audio: Weak<SourceAudio>,
    key: Option<PeakCacheKey>,
    roots: Option<Arc<crate::file_access::AutomationRoots>>,
}

/// Display data produced by a waveform build.
pub struct SessionWaveformResult {
    audio: Weak<SourceAudio>,
    peaks: Vec<Peaks>,
}

impl SessionWaveformJob {
    /// Build the detailed waveform without updating the document or holding the edit thread.
    pub fn build(self) -> Option<SessionWaveformResult> {
        let audio = self.audio.upgrade()?;
        let peaks = audio.buffer.channels.iter().map(|samples| Peaks::build(samples)).collect::<Vec<_>>();
        if let Some(key) = &self.key {
            crate::file_access::confine(self.roots.as_ref(), || key.write(&peaks));
        }
        Some(SessionWaveformResult { audio: self.audio, peaks })
    }
}

/// Select eager or progressive summaries while loading a session's decoded PCM.
pub(super) struct PeakLoad {
    pub(super) cache: Option<SessionPeakCache>,
    pub(super) waveforms: Option<SessionWaveforms>,
}

impl PeakLoad {
    pub(super) fn new(cache: Option<SessionPeakCache>, progressive: bool) -> Self {
        Self { cache, waveforms: progressive.then(SessionWaveforms::default) }
    }

    pub(super) fn audio(&mut self, buffer: AudioBuffer, key: Option<PeakCacheKey>) -> Arc<SourceAudio> {
        if let Some(peaks) = key.as_ref().and_then(|key| key.read(&buffer)) {
            if let Some(cache) = &mut self.cache {
                cache.reused += 1;
            }
            return Arc::new(SourceAudio { buffer, peaks });
        }
        if let Some(waveforms) = &mut self.waveforms {
            if let Some(cache) = &mut self.cache
                && key.is_some()
            {
                cache.queued += 1;
            }
            let audio = Arc::new(SourceAudio { buffer, peaks: Vec::new() });
            waveforms.jobs.push_back(SessionWaveformJob { audio: Arc::downgrade(&audio), key, roots: crate::file_access::current() });
            return audio;
        }
        let audio = Arc::new(SourceAudio::new(buffer));
        if let Some(key) = key {
            if let Some(cache) = &mut self.cache {
                cache.generated += 1;
            }
            key.write(&audio.peaks);
        }
        audio
    }
}

impl PeakCacheKey {
    pub(super) fn new(slot: PathBuf, content: [u8; 32]) -> Self {
        Self { slot, content }
    }

    pub(super) fn from_file(slot: PathBuf, path: &Path, encoded: &[u8], rate: u32) -> Self {
        let mut hash = Sha256::new();
        hash.update(rate.to_le_bytes());
        hash_media(&mut hash, path, encoded);
        Self::new(slot, hash.finalize().into())
    }

    pub(super) fn read(&self, buffer: &AudioBuffer) -> Option<Vec<Peaks>> {
        if !owned(self.slot.parent()?) {
            return None;
        }
        let (file, canonical) = open_checked_file(&self.slot).ok()?;
        if canonical != self.slot {
            return None;
        }
        let mut bytes = Vec::new();
        file.take((MAX_ENTRY_BYTES + 1) as u64).read_to_end(&mut bytes).ok()?;
        if bytes.len() > MAX_ENTRY_BYTES {
            return None;
        }
        let (checksum, payload) = bytes.split_at_checked(CHECKSUM_BYTES)?;
        if Sha256::digest(payload)[..] != *checksum {
            return None;
        }
        let entry: Entry = serde_json::from_slice(payload).ok()?;
        (entry.format == FORMAT && entry.content == self.content && matching_shape(&entry.peaks, buffer)).then_some(entry.peaks)
    }

    pub(super) fn write(&self, peaks: &[Peaks]) {
        let mut bytes = BoundedEntry(vec![0; CHECKSUM_BYTES]);
        if serde_json::to_writer(&mut bytes, &EntryRef { format: FORMAT, content: self.content, peaks }).is_err() {
            return;
        }
        let checksum = Sha256::digest(&bytes.0[CHECKSUM_BYTES..]);
        bytes.0[..CHECKSUM_BYTES].copy_from_slice(&checksum);
        let Some(folder) = self.slot.parent() else { return };
        if matches!(create_dir_new(folder), Ok(Ok(()))) {
            let _ = write_new_session_file(&folder.join("owner"), OWNER);
        }
        if owned(folder) {
            let _ = replace_with_owned_temp(&self.slot, &bytes.0);
        }
    }
}

pub(super) fn hash_media(hash: &mut Sha256, path: &Path, encoded: &[u8]) {
    let hint = path.extension().and_then(std::ffi::OsStr::to_str).unwrap_or_default();
    hash.update(hint.len().to_le_bytes());
    hash.update(hint.as_bytes());
    hash.update(encoded.len().to_le_bytes());
    hash.update(encoded);
}

fn owned(folder: &Path) -> bool {
    let marker = folder.join("owner");
    open_checked_file(&marker).is_ok_and(|(file, canonical)| {
        let mut bytes = Vec::with_capacity(OWNER.len() + 1);
        canonical == marker && file.take((OWNER.len() + 1) as u64).read_to_end(&mut bytes).is_ok() && bytes == OWNER
    })
}

fn matching_shape(peaks: &[Peaks], buffer: &AudioBuffer) -> bool {
    peaks.len() == buffer.channels.len()
        && peaks.iter().zip(&buffer.channels).all(|(peaks, samples)| {
            let mut level = samples.len().div_ceil(BLOCK);
            let mut levels = usize::from(level > 0);
            while level > 1 {
                level = level.div_ceil(FANOUT);
                levels += 1;
            }
            peaks.len_samples() == samples.len() && peaks.num_levels() == levels
        })
}

struct BoundedEntry(Vec<u8>);

impl Write for BoundedEntry {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.len() > MAX_ENTRY_BYTES.saturating_sub(self.0.len()) {
            return Err(io::Error::other("peak cache entry is too large"));
        }
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
