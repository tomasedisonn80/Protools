//! Inspect chosen folders without loading media into the session or editing its links.
use super::{parse_fingerprint, pcm_depth};
use crate::io::workspace::{EntryMatch, walk_roots};
use crate::io::{audio_hash, canonical_path, native_source, open_checked_file, probe_audio_file, workspace_children};
use crate::{EngineError, Result};
use serde::Serialize;
use soundcraft_model::{FileFormat, Session, SourceId};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};

const MAX_ROOTS: usize = 16;
const MAX_CANDIDATES: usize = 512;
const MAX_PCM_HEADER: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioCandidateKind {
    ExactIdentity,
    CompatibleSubstitute,
    DifferentIdentity,
    IncompatibleAudio,
}

#[derive(Debug, Serialize)]
pub struct AudioCandidate {
    pub path: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub frames: Option<u64>,
    pub kind: AudioCandidateKind,
    /// Identifies the inspected bytes so approval can validate the selection again.
    pub fingerprint: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct MissingAudioSource {
    pub source: SourceId,
    pub name: String,
    pub stored_path: String,
    pub candidates: Vec<AudioCandidate>,
}

#[derive(Debug, Serialize)]
pub struct MissingAudioReport {
    pub sources: Vec<MissingAudioSource>,
    pub unresolved: Vec<SourceId>,
    pub skipped: usize,
    pub limited: bool,
}

struct Expected {
    row: MissingAudioSource,
    native: Option<String>,
    depth: Option<pcm_depth::Depth>,
    format: FileFormat,
    sample_rate: u32,
    channels: u16,
    frames: u64,
}

/// A snapshot of offline source metadata. A background search never holds the live engine.
pub struct MissingAudioSearch {
    sources: Vec<Expected>,
}

impl MissingAudioSearch {
    pub fn new(session: &Session, source: Option<SourceId>) -> Self {
        let sources = session
            .sources
            .iter()
            .filter(|item| !session.pool.contains(item.id) && source.is_none_or(|id| id == item.id))
            .map(|item| Expected {
                row: MissingAudioSource { source: item.id, name: item.name.clone(), stored_path: item.path.clone(), candidates: Vec::new() },
                native: native_source::digest(session, item.id).map(str::to_owned),
                depth: pcm_depth::get(session, item.id),
                format: item.format,
                sample_rate: item.sample_rate,
                channels: item.channels,
                frames: item.frames,
            })
            .collect();
        Self { sources }
    }

    pub fn scan(mut self, roots: &[PathBuf], canceled: impl Fn() -> bool) -> Result<Option<MissingAudioReport>> {
        let roots = selected_roots(roots)?;
        let mut scan = Scan::new(&mut self.sources);
        let Some(walked) = walk_roots(roots.iter().map(PathBuf::as_path), &canceled, workspace_children, |file| scan.visit(file, &canceled))? else {
            return Ok(None);
        };
        let mut sources: Vec<_> = self.sources.into_iter().map(|expected| expected.row).collect();
        for row in &mut sources {
            row.candidates.sort_by(|a, b| a.kind.cmp(&b.kind).then(a.path.cmp(&b.path)));
        }
        let unresolved = sources
            .iter()
            .filter(|source| !source.candidates.iter().any(|candidate| candidate.fingerprint.is_some()))
            .map(|source| source.source)
            .collect();
        Ok(Some(MissingAudioReport { sources, unresolved, skipped: walked.skipped, limited: walked.limited }))
    }
}

fn selected_roots(roots: &[PathBuf]) -> Result<Vec<PathBuf>> {
    if roots.is_empty() || roots.len() > MAX_ROOTS || roots.iter().any(|root| root.as_os_str().is_empty()) {
        return Err(EngineError::Io(format!("Choose between one and {MAX_ROOTS} search folders")));
    }
    let canonical = roots.iter().map(canonical_path).collect::<Result<BTreeSet<_>>>()?;
    let mut selected = Vec::<PathBuf>::new();
    for root in canonical {
        if !selected.iter().any(|parent| root.starts_with(parent)) {
            selected.push(root);
        }
    }
    Ok(selected)
}

struct Scan<'a> {
    sources: &'a mut [Expected],
    names: BTreeMap<String, Vec<usize>>,
    sizes: BTreeMap<u64, Vec<usize>>,
    remaining: u64,
    count: usize,
}

impl<'a> Scan<'a> {
    fn new(sources: &'a mut [Expected]) -> Self {
        let mut names: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        let mut sizes: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
        for (index, source) in sources.iter().enumerate() {
            if let Some(name) = Path::new(&source.row.stored_path).file_name().and_then(std::ffi::OsStr::to_str) {
                names.entry(name.to_lowercase()).or_default().push(index);
            }
            if let Some((size, _)) = source.native.as_deref().and_then(parse_fingerprint) {
                sizes.entry(size).or_default().push(index);
            }
        }
        Self { sources, names, sizes, remaining: native_source::MAX_NATIVE_BYTES * 2, count: 0 }
    }

    fn visit(&mut self, file: &Path, canceled: &impl Fn() -> bool) -> Result<EntryMatch> {
        let Some(path) = file.to_str() else { return Ok(EntryMatch::Excluded) };
        crate::file_access::check_read(file).map_err(EngineError::Io)?;
        let bytes = std::fs::metadata(file).map_err(|error| EngineError::Io(error.to_string()))?.len();
        let name = file.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        let mut sources: BTreeSet<usize> = self.names.get(&name).into_iter().flatten().copied().collect();
        let mut fingerprint = None;
        if self.sizes.contains_key(&bytes) {
            if bytes > self.remaining {
                return Ok(EntryMatch::Limit);
            }
            fingerprint = Some(self.fingerprint(file, bytes, canceled)?);
            sources.extend(self.sizes[&bytes].iter().copied().filter(|&index| self.sources[index].native == fingerprint));
        }
        if sources.is_empty() {
            return Ok(EntryMatch::Excluded);
        }
        let (info, length_known) = probe_audio_file(file)?;
        let info = CandidateInfo { format: FileFormat::of(&info), info, length_known };
        let needs_depth = sources.iter().any(|&index| info.possible_substitute(&self.sources[index]) && self.sources[index].depth.is_some());
        let depth = if needs_depth { read_pcm_depth(file, info.format)? } else { None };
        self.record_candidates((path, bytes), sources, info, depth, fingerprint, canceled)
    }

    fn fingerprint(&mut self, path: &Path, bytes: u64, canceled: &impl Fn() -> bool) -> Result<String> {
        self.remaining -= bytes;
        audio_hash(path, bytes, canceled).map(|hash| format!("{bytes}:{hash}"))
    }

    fn record_candidates(
        &mut self,
        (path, bytes): (&str, u64),
        sources: BTreeSet<usize>,
        info: CandidateInfo,
        depth: Option<pcm_depth::Depth>,
        mut fingerprint: Option<String>,
        canceled: &impl Fn() -> bool,
    ) -> Result<EntryMatch> {
        for index in sources {
            if self.count == MAX_CANDIDATES {
                return Ok(EntryMatch::Limit);
            }
            let kind = info.classify(&self.sources[index], fingerprint.as_deref(), depth);
            let eligible = matches!(kind, AudioCandidateKind::ExactIdentity | AudioCandidateKind::CompatibleSubstitute);
            if eligible && fingerprint.is_none() {
                if bytes > self.remaining || bytes > native_source::MAX_NATIVE_BYTES {
                    return Ok(EntryMatch::Limit);
                }
                fingerprint = Some(self.fingerprint(Path::new(path), bytes, canceled)?);
            }
            let candidate = AudioCandidate {
                path: path.to_owned(),
                sample_rate: info.info.sample_rate,
                channels: info.info.channels,
                frames: info.length_known.then_some(info.info.frames),
                kind,
                fingerprint: fingerprint.as_ref().filter(|_| eligible).cloned(),
            };
            self.sources[index].row.candidates.push(candidate);
            self.count += 1;
        }
        Ok(EntryMatch::Excluded)
    }
}

struct CandidateInfo {
    info: craft_audio::AudioInfo,
    format: FileFormat,
    length_known: bool,
}

impl CandidateInfo {
    fn possible_substitute(&self, source: &Expected) -> bool {
        source.native.is_none()
            && self.info.codec == craft_audio::CodecId::Pcm
            && self.format == source.format
            && self.info.channels == source.channels
            && self.info.sample_rate == source.sample_rate
            && self.length_known
            && self.info.frames >= source.frames
    }

    fn classify(&self, source: &Expected, fingerprint: Option<&str>, depth: Option<pcm_depth::Depth>) -> AudioCandidateKind {
        if let Some(saved) = source.native.as_deref() {
            return if fingerprint == Some(saved) { AudioCandidateKind::ExactIdentity } else { AudioCandidateKind::DifferentIdentity };
        }
        if self.possible_substitute(source) && source.depth.is_some() && source.depth == depth {
            AudioCandidateKind::CompatibleSubstitute
        } else {
            AudioCandidateKind::IncompatibleAudio
        }
    }
}

fn read_pcm_depth(path: &Path, format: FileFormat) -> Result<Option<pcm_depth::Depth>> {
    let (file, _) = open_checked_file(path)?;
    let mut header = Vec::new();
    file.take(MAX_PCM_HEADER).read_to_end(&mut header).map_err(|error| EngineError::Io(error.to_string()))?;
    Ok(pcm_depth::read(&header, format))
}
