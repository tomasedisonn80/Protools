//! Bounded searches of user-selected media and track preset libraries.

use super::{
    AudioFileProperties, ChannelFormat, EngineError, Path, PathBuf, Result, TRACK_PRESET_FORMAT, WorkspaceEntry, open_checked_file,
    open_workspace_preview, workspace_children,
};
use craft_audio::{AudioBuffer, ByteSource, DecodeOptions, Decoder};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io::{BufReader, Read};

mod cache;
pub use cache::{WorkspaceFileVersion, inspect_cached_workspace_waveform};
mod catalog;
pub(crate) use catalog::create_workspace_catalog_snapshot;
pub use catalog::{
    CatalogAsset, CatalogAudio, CatalogEdit, CatalogFolder, CatalogTagQuery, WorkspaceCatalog, collect_workspace_catalog, create_workspace_catalog,
    edit_workspace_catalog, open_workspace_catalog, parse_catalog_tags,
};
mod placeholder;
pub use placeholder::{CatalogPlaceholder, place_catalog_placeholder};
mod file_comment;
pub(crate) use file_comment::{edit_workspace_file_comment, workspace_file_comment_edit};
mod index;
pub use index::{WorkspaceIndexReport, refresh_workspace_index};
mod metadata;
pub(crate) use metadata::read_workspace_file_comment;
pub use metadata::{WorkspaceMetadataCriterion, WorkspaceMetadataField, WorkspaceMetadataOperator};
mod production;
pub use production::{WorkspaceProductionCandidate, WorkspaceProductionMatches, search_workspace_production_channels};
mod speech;
pub use speech::{WorkspaceSpeechIndex, WorkspaceSpeechTranscript, index_workspace_speech, load_workspace_speech};
mod split_preview;
pub use split_preview::{can_preview_split_stereo, decode_workspace_split_preview};

const MAX_MATCHES: usize = 1_000;
const MAX_ENTRIES: usize = 100_000;
const MAX_DEPTH: usize = 32;
const MAX_PRESET_BYTES: u64 = 16 * 1024 * 1024;
const MAX_METADATA_PROBES: usize = 2_000;
const MAX_PREVIEW_FRAMES: usize = 2_880_000;
const WAVEFORM_COLUMNS: usize = 256;

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceAudioFilter {
    pub channels: Option<u16>,
    pub sample_rate: Option<u32>,
}

impl WorkspaceAudioFilter {
    pub fn active(self) -> bool {
        self.channels.is_some() || self.sample_rate.is_some()
    }
}

#[derive(Debug, Default, Serialize)]
pub struct WorkspaceMatches {
    pub paths: Vec<PathBuf>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub offline: Vec<PathBuf>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub metadata_unavailable: Vec<PathBuf>,
    pub skipped: usize,
    pub limited: bool,
}

/// How the filename field combines its search terms.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceTextMatch {
    #[default]
    Phrase,
    Any,
    All,
}

struct TextQuery {
    text: String,
    mode: WorkspaceTextMatch,
}

impl TextQuery {
    fn new(text: &str, mode: WorkspaceTextMatch) -> Self {
        Self { text: text.trim().to_lowercase(), mode }
    }

    fn matches(&self, path: &Path) -> bool {
        let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        if self.text.is_empty() {
            return true;
        }
        match self.mode {
            WorkspaceTextMatch::Phrase => name.contains(&self.text),
            WorkspaceTextMatch::Any => self.text.split_whitespace().any(|term| name.contains(term)),
            WorkspaceTextMatch::All => self.text.split_whitespace().all(|term| name.contains(term)),
        }
    }
}

/// Search media and session filenames beneath `root`, ignoring case and retaining at most 1,000 hits.
/// `None` means the caller canceled, so any partial results should be discarded.
pub fn search_workspace(root: &Path, query: &str, canceled: impl Fn() -> bool) -> Result<Option<WorkspaceMatches>> {
    search_workspace_filtered(root, query, WorkspaceTextMatch::Phrase, WorkspaceAudioFilter::default(), canceled)
}

/// Search audio headers without decoding audio blocks. Results with unknown properties are
/// reported separately from confirmed matches, and one scan opens at most 2,000 audio files.
pub fn search_workspace_audio(
    root: &Path,
    query: &str,
    filter: WorkspaceAudioFilter,
    canceled: impl Fn() -> bool,
) -> Result<Option<WorkspaceMatches>> {
    search_workspace_filtered(root, query, WorkspaceTextMatch::Phrase, filter, canceled)
}

/// Match a filename phrase or combine whitespace-separated terms with optional audio properties.
pub fn search_workspace_filtered(
    root: &Path,
    query: &str,
    mode: WorkspaceTextMatch,
    filter: WorkspaceAudioFilter,
    canceled: impl Fn() -> bool,
) -> Result<Option<WorkspaceMatches>> {
    search_workspace_indexed(root, query, mode, filter, None, canceled)
}

/// Search a folder and reuse current metadata from its optional profile index.
pub fn search_workspace_indexed(
    root: &Path,
    query: &str,
    mode: WorkspaceTextMatch,
    filter: WorkspaceAudioFilter,
    cache: Option<&Path>,
    canceled: impl Fn() -> bool,
) -> Result<Option<WorkspaceMatches>> {
    search_workspace_media(root, query, WorkspaceSearchFilters { mode, audio: filter, ..WorkspaceSearchFilters::default() }, cache, canceled)
}

/// Criteria that must all hold for a media search hit.
#[derive(Default)]
pub struct WorkspaceSearchFilters<'a> {
    pub mode: WorkspaceTextMatch,
    pub audio: WorkspaceAudioFilter,
    pub metadata: &'a [WorkspaceMetadataCriterion],
}

struct MediaQuery {
    filename: TextQuery,
    audio: WorkspaceAudioFilter,
    metadata: Vec<WorkspaceMetadataCriterion>,
}

impl MediaQuery {
    fn new(query: &str, filters: WorkspaceSearchFilters<'_>) -> Result<Self> {
        let query = Self { filename: TextQuery::new(query, filters.mode), audio: filters.audio, metadata: metadata::compile(filters.metadata)? };
        if query.filename.text.is_empty() && !query.uses_header() {
            return Err(EngineError::BadParams("workspace.search".into(), "enter a filename or media filter to search for".into()));
        }
        if query.audio.channels == Some(0) || query.audio.sample_rate == Some(0) {
            return Err(EngineError::BadParams("workspace.search".into(), "audio properties must be positive integers".into()));
        }
        Ok(query)
    }

    fn uses_header(&self) -> bool {
        self.audio.active() || !self.metadata.is_empty()
    }

    fn inspect(&self, path: &Path, probes: &mut usize, cached: impl FnOnce() -> Option<metadata::Header>) -> Result<EntryMatch> {
        if !self.uses_header() {
            return media_matches(path, &self.filename).map(EntryMatch::from);
        }
        if !craft_audio::DECODE_EXTENSIONS.contains(&extension(path).as_str()) || !self.filename.matches(path) {
            return Ok(EntryMatch::Excluded);
        }
        crate::file_access::check_read(path).map_err(EngineError::Io)?;
        let header = match cached() {
            Some(header) => header,
            None => {
                if *probes == MAX_METADATA_PROBES {
                    return Ok(EntryMatch::Limit);
                }
                *probes += 1;
                let Ok(header) = metadata::probe(path) else { return Ok(EntryMatch::MetadataUnavailable) };
                header
            }
        };
        Ok(self.header_matches(&header))
    }

    fn header_matches(&self, header: &metadata::Header) -> EntryMatch {
        if self.audio.channels.is_some_and(|channels| channels != header.properties.channels)
            || self.audio.sample_rate.is_some_and(|rate| rate != header.properties.sample_rate)
        {
            return EntryMatch::Excluded;
        }
        metadata::matches(header.text.as_ref(), &self.metadata)
    }
}

/// Find media by filename, audio properties and supported embedded text fields.
pub fn search_workspace_media(
    root: &Path,
    query: &str,
    filters: WorkspaceSearchFilters<'_>,
    cache: Option<&Path>,
    canceled: impl Fn() -> bool,
) -> Result<Option<WorkspaceMatches>> {
    let query = MediaQuery::new(query, filters)?;
    let root = std::path::absolute(root).map_err(|error| EngineError::Io(error.to_string()))?;
    let index = index::MetadataIndex::load(&root, cache.filter(|_| query.uses_header()));
    let mut probes = 0;
    walk(&root, canceled, workspace_children, |path| query.inspect(path, &mut probes, || index.header(&root, path, !query.metadata.is_empty())))
}

/// Search explicitly registered source directories together, within a single scan budget.
pub fn search_workspace_library(
    roots: &BTreeSet<PathBuf>,
    query: &str,
    filters: WorkspaceSearchFilters<'_>,
    canceled: impl Fn() -> bool,
) -> Result<Option<WorkspaceMatches>> {
    let query = MediaQuery::new(query, filters)?;
    let mut probes = 0;
    let mut reported = BTreeSet::new();
    walk_roots_with_policy(roots.iter().map(PathBuf::as_path), canceled, workspace_children, true, |path| {
        if reported.contains(path) {
            return Ok(EntryMatch::Excluded);
        }
        let hit = query.inspect(path, &mut probes, || None)?;
        if matches!(hit, EntryMatch::Confirmed | EntryMatch::MetadataUnavailable) && reported.len() < 2 * MAX_MATCHES {
            reported.insert(path.to_owned());
        }
        Ok(hit)
    })
}

/// Search the remembered assets from all indexed libraries, including disconnected roots.
pub fn search_workspace_catalog(
    cache: &Path,
    query: &str,
    filters: WorkspaceSearchFilters<'_>,
    canceled: impl Fn() -> bool,
) -> Result<Option<WorkspaceMatches>> {
    index::search_catalog(cache, &MediaQuery::new(query, filters)?, canceled)
}

/// Find saved track presets bearing the exact tag, ignoring case and surrounding whitespace.
pub fn search_track_presets(root: &Path, tag: &str, canceled: impl Fn() -> bool) -> Result<Option<WorkspaceMatches>> {
    let tag = tag.trim().to_lowercase();
    if tag.is_empty() {
        return Err(EngineError::BadParams("workspace.search".into(), "enter a preset tag to search for".into()));
    }
    let root = std::path::absolute(root).map_err(|error| EngineError::Io(error.to_string()))?;
    walk(&root, canceled, workspace_children, |path| preset_matches(path, &tag).map(EntryMatch::from))
}

pub(super) enum EntryMatch {
    Excluded,
    Confirmed,
    MetadataUnavailable,
    Limit,
}

impl From<bool> for EntryMatch {
    fn from(matched: bool) -> Self {
        if matched { Self::Confirmed } else { Self::Excluded }
    }
}

fn walk<I>(
    root: &Path,
    canceled: impl Fn() -> bool,
    children: impl FnMut(&Path) -> Result<I>,
    matches: impl FnMut(&Path) -> Result<EntryMatch>,
) -> Result<Option<WorkspaceMatches>>
where
    I: Iterator<Item = std::io::Result<WorkspaceEntry>>,
{
    walk_roots(std::iter::once(root), canceled, children, matches)
}

pub(super) fn walk_roots<'a, I>(
    roots: impl Iterator<Item = &'a Path>,
    canceled: impl Fn() -> bool,
    children: impl FnMut(&Path) -> Result<I>,
    matches: impl FnMut(&Path) -> Result<EntryMatch>,
) -> Result<Option<WorkspaceMatches>>
where
    I: Iterator<Item = std::io::Result<WorkspaceEntry>>,
{
    walk_roots_with_policy(roots, canceled, children, false, matches)
}

fn walk_roots_with_policy<'a, I>(
    mut roots: impl Iterator<Item = &'a Path>,
    canceled: impl Fn() -> bool,
    mut children: impl FnMut(&Path) -> Result<I>,
    skip_unreadable_roots: bool,
    mut matches: impl FnMut(&Path) -> Result<EntryMatch>,
) -> Result<Option<WorkspaceMatches>>
where
    I: Iterator<Item = std::io::Result<WorkspaceEntry>>,
{
    let mut report = WorkspaceMatches::default();
    let mut stack: Vec<I> = Vec::new();
    let mut inspected = 0;
    loop {
        if canceled() {
            return Ok(None);
        }
        let Some(entries) = stack.last_mut() else {
            let Some(root) = roots.next() else { break };
            match children(root) {
                Ok(entries) => stack.push(entries),
                Err(_) if skip_unreadable_roots => report.skipped += 1,
                Err(error) => return Err(error),
            }
            continue;
        };
        let Some(entry) = entries.next() else {
            stack.pop();
            continue;
        };
        if inspected >= MAX_ENTRIES {
            report.limited = true;
            break;
        }
        inspected += 1;
        let Ok(entry) = entry else {
            report.skipped += 1;
            continue;
        };
        let name = entry.path.file_name().unwrap_or_default().to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        if entry.directory {
            if stack.len() >= MAX_DEPTH {
                report.limited = true;
            } else {
                match children(&entry.path) {
                    Ok(entries) => stack.push(entries),
                    Err(_) => report.skipped += 1,
                }
            }
        } else if entry.file {
            match matches(&entry.path) {
                Ok(EntryMatch::Excluded) => {}
                Err(_) => report.skipped += 1,
                Ok(EntryMatch::MetadataUnavailable) => {
                    if report.metadata_unavailable.len() < MAX_MATCHES {
                        report.metadata_unavailable.push(entry.path);
                    } else {
                        report.limited = true;
                    }
                }
                Ok(EntryMatch::Confirmed) if report.paths.len() < MAX_MATCHES => report.paths.push(entry.path),
                Ok(EntryMatch::Confirmed | EntryMatch::Limit) => {
                    report.limited = true;
                    break;
                }
            }
        }
    }
    if canceled() {
        return Ok(None);
    }
    report.paths.sort_by_cached_key(|path| path.to_string_lossy().to_lowercase());
    report.metadata_unavailable.sort_by_cached_key(|path| path.to_string_lossy().to_lowercase());
    Ok(Some(report))
}

fn media_matches(path: &Path, query: &TextQuery) -> Result<bool> {
    if !is_workspace_media(path) || !query.matches(path) {
        return Ok(false);
    }
    crate::file_access::check_read(path).map_err(EngineError::Io)?;
    Ok(true)
}

fn preset_matches(path: &Path, tag: &str) -> Result<bool> {
    if !path.extension().and_then(std::ffi::OsStr::to_str).is_some_and(|extension| extension.eq_ignore_ascii_case("json")) {
        return Ok(false);
    }
    #[derive(Deserialize)]
    struct PresetTags {
        format: String,
        #[serde(default)]
        tags: Vec<String>,
    }
    let (file, _) = open_checked_file(path)?;
    let metadata = file.metadata().map_err(|error| EngineError::Io(error.to_string()))?;
    if metadata.len() > MAX_PRESET_BYTES {
        return Err(EngineError::Io(format!("{}: file exceeds the Workspace preset search limit", path.display())));
    }
    let preset = serde_json::from_reader::<_, PresetTags>(BufReader::new(file.take(MAX_PRESET_BYTES + 1)));
    match preset {
        Ok(preset) => Ok(preset.format == TRACK_PRESET_FORMAT && preset.tags.iter().any(|candidate| candidate.trim().to_lowercase() == tag)),
        Err(error) if error.is_io() => Err(EngineError::Io(error.to_string())),
        Err(_) => Ok(false),
    }
}

/// Whether an unfiltered Workspace file list can open this format.
pub fn is_workspace_media(path: &Path) -> bool {
    let extension = extension(path);
    craft_audio::DECODE_EXTENSIONS.contains(&extension.as_str())
        || ["mid", "midi", "aaf", soundcraft_model::SESSION_EXTENSION].contains(&extension.as_str())
}

fn extension(path: &Path) -> String {
    path.extension().and_then(std::ffi::OsStr::to_str).unwrap_or_default().to_ascii_lowercase()
}

/// Decode only a bounded prefix for Workspace audition. No session sources or tracks are created.
/// The callback can cancel between decoder blocks; compressed fallback input is bounded at open.
pub fn decode_workspace_preview(path: &Path, canceled: impl Fn() -> bool) -> Result<Option<AudioBuffer>> {
    decode_workspace_audio(path, false, &canceled).map(|decoded| decoded.map(|decoded| decoded.audio))
}

/// Decode a bounded complete mono or stereo file without creating any session assets.
pub(crate) fn decode_stem_file(path: &Path, canceled: impl Fn() -> bool) -> Result<Option<AudioBuffer>> {
    let Some(decoded) = decode_workspace_audio_with_layout(path, false, false, 30, MAX_PREVIEW_FRAMES, true, &canceled)? else { return Ok(None) };
    if !decoded.complete() {
        return Err(EngineError::Io("The audio file exceeds the stem analysis limit. Choose a shorter mono or stereo file.".into()));
    }
    Ok(Some(decoded.audio))
}

/// A loop may only repeat a complete file. Normal preview can still audition its bounded prefix.
pub fn decode_workspace_preview_loop(path: &Path, split_stereo: bool, canceled: impl Fn() -> bool) -> Result<Option<AudioBuffer>> {
    let Some(decoded) = decode_workspace_audio(path, false, &canceled)? else { return Ok(None) };
    if !decoded.complete() {
        return Err(EngineError::Io("This file is too long for loop preview. Turn Loop Preview off to audition its beginning.".into()));
    }
    if split_stereo { Ok(split_preview::add_companion(path, decoded.audio, &canceled)) } else { Ok(Some(decoded.audio)) }
}

/// Prepare tagged WAV audio at the selected session tempo. Untagged media uses its original timing.
pub fn decode_workspace_preview_at_tempo(
    path: &Path,
    split_stereo: bool,
    looped: bool,
    bpm: f64,
    canceled: impl Fn() -> bool,
) -> Result<Option<(AudioBuffer, bool)>> {
    let Some(decoded) = decode_workspace_audio(path, true, &canceled)? else { return Ok(None) };
    if (looped || decoded.timing.is_some()) && !decoded.complete() {
        return Err(EngineError::Io(
            "This file is too long for tempo-matched or repeated preview. Audition its beginning at the original tempo.".into(),
        ));
    }
    let timing = decoded.timing;
    let audio = if split_stereo { split_preview::add_companion(path, decoded.audio, &canceled) } else { Some(decoded.audio) };
    let Some(mut audio) = audio else { return Ok(None) };
    if let Some(timing) = timing {
        if !crate::cmd::valid_declared_tempo(bpm) {
            return Err(EngineError::Io("The session tempo is outside the supported audition range.".into()));
        }
        let beats = timing.ticks as f64 / soundcraft_time::TICKS_PER_QUARTER as f64;
        let target = (beats * f64::from(audio.sample_rate) * 60.0 / bpm).round() as usize;
        let ratio = target as f64 / audio.frames() as f64;
        if target > MAX_PREVIEW_FRAMES || !(0.1..=10.0).contains(&ratio) {
            return Err(EngineError::Io("This loop is outside the supported range for tempo-matched preview.".into()));
        }
        if target != audio.frames() && !canceled() {
            audio.channels = soundcraft_dsp::offline::time_stretch(&audio.channels, ratio, audio.sample_rate as f32);
        }
    }
    Ok((!canceled()).then_some((audio, timing.is_some())))
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct WorkspaceAudioInspection {
    pub waveform: Vec<(f32, f32)>,
    pub sample_rate: u32,
    pub preview_frames: usize,
    pub source_frames: Option<u64>,
    pub bpm: Option<f64>,
}

impl WorkspaceAudioInspection {
    pub fn duration_seconds(&self) -> Option<f64> {
        self.source_frames.map(|frames| frames as f64 / f64::from(self.sample_rate))
    }

    pub fn duration_beats(&self) -> Option<f64> {
        Some(self.duration_seconds()? * self.bpm? / 60.0)
    }
}

/// Inspect the original file using the same bounded decoder as audition. Peaks cover the
/// preview interval. The source length is separate and can be unknown for a longer stream.
pub fn inspect_workspace_audio(path: &Path, analyze_tempo: bool, canceled: impl Fn() -> bool) -> Result<Option<WorkspaceAudioInspection>> {
    let Some(DecodedAudio { audio, source_frames, .. }) = decode_workspace_audio(path, false, &canceled)? else { return Ok(None) };
    let preview_frames = audio.frames();
    let columns = preview_frames.min(WAVEFORM_COLUMNS);
    let mut waveform = vec![(0.0_f32, 0.0_f32); columns];
    for channel in &audio.channels {
        let peaks = craft_audio::peaks::Peaks::build(channel);
        for (column, (low, high)) in waveform.iter_mut().enumerate() {
            let (a, b) = peaks.minmax(channel, column * preview_frames / columns, (column + 1) * preview_frames / columns);
            *low = low.min(a.clamp(-1.0, 1.0));
            *high = high.max(b.clamp(-1.0, 1.0));
        }
    }
    let bpm = if analyze_tempo && !canceled() { crate::cmd::workspace_source_tempo(&audio) } else { None };
    Ok((!canceled()).then_some(WorkspaceAudioInspection { waveform, sample_rate: audio.sample_rate, preview_frames, source_frames, bpm }))
}

struct DecodedAudio {
    audio: AudioBuffer,
    source_frames: Option<u64>,
    timing: Option<super::import::LoopTiming>,
}

impl DecodedAudio {
    fn complete(&self) -> bool {
        self.source_frames == Some(self.audio.frames() as u64)
    }
}

/// Read the loop descriptor from the same bounded file handle used by the decoder.
fn workspace_loop_timing(file: &impl ByteSource, canceled: &impl Fn() -> bool) -> Option<super::import::LoopTiming> {
    let [(offset, size)] = wave_chunks(file, [b"acid"], canceled)?;
    if size < 24 {
        return None;
    }
    let mut descriptor = [0; 24];
    file.read_at(offset, &mut descriptor).ok()?;
    super::import::wave_loop_descriptor(&descriptor)
}

fn wave_chunks<const N: usize>(file: &impl ByteSource, wanted: [&[u8; 4]; N], canceled: &impl Fn() -> bool) -> Option<[(u64, u64); N]> {
    let mut header = [0; 12];
    file.read_at(0, &mut header).ok()?;
    let rf64 = &header[..4] == b"RF64";
    if (&header[..4] != b"RIFF" && !rf64) || &header[8..12] != b"WAVE" {
        return None;
    }
    let mut position = 12;
    let end = if rf64 { file.len() } else { (u64::from(u32::from_le_bytes(header[4..8].try_into().ok()?)) + 8).min(file.len()) };
    let mut data_size = None;
    let mut chunks = [(0, 0); N];
    let mut remaining = N;
    for _ in 0..4096 {
        if canceled() || position + 8 > end {
            break;
        }
        let mut chunk = [0; 8];
        file.read_at(position, &mut chunk).ok()?;
        let kind = &chunk[..4];
        let size = u64::from(u32::from_le_bytes(chunk[4..8].try_into().ok()?));
        let size = if rf64 && kind == b"data" && size == u64::from(u32::MAX) { data_size? } else { size };
        let body = position + 8;
        let tail = body.checked_add(size)?;
        if tail > end {
            return None;
        }
        if let Some(index) = wanted.iter().position(|target| kind == *target)
            && chunks[index].0 == 0
        {
            chunks[index] = (body, size);
            remaining -= 1;
            if remaining == 0 {
                return Some(chunks);
            }
        }
        if rf64 && kind == b"ds64" && size >= 16 {
            let mut bytes = [0; 8];
            file.read_at(body + 8, &mut bytes).ok()?;
            data_size = Some(u64::from_le_bytes(bytes));
        }
        position = tail + (size & 1);
    }
    None
}

fn decode_workspace_audio(path: &Path, inspect_loop: bool, canceled: &impl Fn() -> bool) -> Result<Option<DecodedAudio>> {
    decode_workspace_audio_bounded(path, inspect_loop, false, 30, MAX_PREVIEW_FRAMES, canceled)
}

fn decode_workspace_audio_bounded(
    path: &Path,
    inspect_loop: bool,
    canonical_only: bool,
    seconds: usize,
    max_frames: usize,
    canceled: &impl Fn() -> bool,
) -> Result<Option<DecodedAudio>> {
    decode_workspace_audio_with_layout(path, inspect_loop, canonical_only, seconds, max_frames, false, canceled)
}

fn decode_workspace_audio_with_layout(
    path: &Path,
    inspect_loop: bool,
    canonical_only: bool,
    seconds: usize,
    max_frames: usize,
    strict_channels: bool,
    canceled: &impl Fn() -> bool,
) -> Result<Option<DecodedAudio>> {
    if canceled() {
        return Ok(None);
    }
    let file = open_workspace_preview(path, canonical_only)?;
    let timing = inspect_loop.then(|| workspace_loop_timing(&file, canceled)).flatten();
    let ext = path.extension().and_then(std::ffi::OsStr::to_str);
    let failed = |error: craft_audio::AudioError| EngineError::Io(format!("{}: {error}", path.display()));
    let mut decoder = Decoder::open(file, ext, &DecodeOptions::default()).map_err(failed)?;
    let mut source_frames = decoder.length_known().then(|| decoder.info().frames);
    let mut audio = AudioBuffer { sample_rate: 0, channels: Vec::new() };
    while !canceled() {
        let Some(block) = decoder.next_block().map_err(failed)? else {
            source_frames = Some(audio.frames() as u64);
            break;
        };
        if block.frames() == 0 {
            continue;
        }
        let channels = if block.channels.len() <= 2 {
            block.channels
        } else if strict_channels {
            return Err(EngineError::Io("Stem separation requires a mono or stereo audio file.".into()));
        } else {
            soundcraft_mix::fold_down_stereo(ChannelFormat::for_channels(block.channels.len()), &block.channels)
        };
        if audio.channels.is_empty() {
            audio.sample_rate = block.sample_rate;
            audio.channels.resize_with(channels.len(), Vec::new);
        }
        if block.sample_rate != audio.sample_rate || channels.len() != audio.channels.len() {
            return Err(EngineError::Io(format!("{}: audio format changes during the preview", path.display())));
        }
        // Avoid a large preview allocation even at high source sample rates.
        let limit = (audio.sample_rate as usize).saturating_mul(seconds).min(max_frames);
        let left = limit.saturating_sub(audio.frames());
        for (dst, src) in audio.channels.iter_mut().zip(channels) {
            dst.extend(src.into_iter().take(left));
        }
        if audio.frames() >= limit {
            break;
        }
    }
    if canceled() {
        return Ok(None);
    }
    if audio.frames() == 0 {
        return Err(EngineError::Io(format!("{}: no audio to preview", path.display())));
    }
    Ok(Some(DecodedAudio { audio, source_frames, timing }))
}

#[cfg(test)]
mod tests {
    use super::{
        EngineError, MAX_MATCHES, MAX_PRESET_BYTES, Path, WorkspaceEntry, decode_workspace_preview, media_matches, search_track_presets,
        search_workspace, walk, workspace_children,
    };
    use crate::file_access::{AutomationRoots, confine};

    #[test]
    fn workspace_filename_search_finds_nested_media_and_skips_an_unreadable_folder() {
        let root = crate::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Search").unwrap();
        for folder in ["First", "Second/Deeper", "Unavailable", ".Hidden"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        let expected = [root.join("First/Harp.wav"), root.join("Second/Deeper/HARP.aiff")];
        for path in expected.iter().cloned().chain([
            root.join("First/Harp.txt"),
            root.join("Second/Violin.wav"),
            root.join("Unavailable/Harp.wav"),
            root.join(".Hidden/Harp.wav"),
        ]) {
            // The search reads names and types only; no audio decoder is involved.
            std::fs::write(path, []).unwrap();
        }
        let report = walk(
            &root,
            || false,
            |path| {
                if path.ends_with("Unavailable") { Err(EngineError::Io("permission denied".into())) } else { workspace_children(path) }
            },
            |path| media_matches(path, &super::TextQuery::new("harp", super::WorkspaceTextMatch::Phrase)).map(super::EntryMatch::from),
        )
        .unwrap()
        .unwrap();
        assert_eq!(report.paths, expected);
        assert_eq!(report.skipped, 1);
        assert!(!report.limited);
        let roots = AutomationRoots::new(&[&root.join("First")], &[]).unwrap().unwrap();
        assert!(confine(Some(&roots), || search_workspace(&root, "harp", || false)).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn workspace_filename_search_is_bounded_and_cancellation_discards_partial_results() {
        let root = Path::new(".");
        let children = |_: &Path| {
            Ok((0..MAX_MATCHES + 2).map(move |i| Ok(WorkspaceEntry { path: root.join(format!("Tone {i}.wav")), directory: false, file: true })))
        };
        let matches =
            |path: &Path| media_matches(path, &super::TextQuery::new("tone", super::WorkspaceTextMatch::Phrase)).map(super::EntryMatch::from);
        let report = walk(root, || false, children, matches).unwrap().unwrap();
        assert_eq!(report.paths.len(), MAX_MATCHES);
        assert!(report.limited);
        let checks = std::cell::Cell::new(0);
        let canceled = || {
            let count = checks.get();
            checks.set(count + 1);
            count > 3
        };
        assert!(walk(root, canceled, children, matches).unwrap().is_none());
    }

    #[test]
    fn workspace_combines_audio_properties_and_reports_unknown_metadata_separately() {
        let root = crate::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Audio-Properties").unwrap();
        std::fs::create_dir(root.join("Nested")).unwrap();
        for (path, sample_rate, channels) in [("Nested/Match.wav", 48_000, 2), ("Wrong Rate.wav", 44_100, 2), ("Wrong Width.wav", 48_000, 1)] {
            let audio = craft_audio::AudioBuffer { sample_rate, channels: vec![vec![0.25; 96]; channels] };
            let bytes = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap();
            std::fs::write(root.join(path), bytes).unwrap();
        }
        std::fs::write(root.join("Broken.wav"), b"not a WAV file").unwrap();
        std::fs::write(root.join("Legacy.mid"), b"not audio").unwrap();

        let filter = super::WorkspaceAudioFilter { channels: Some(2), sample_rate: Some(48_000) };
        let report = super::search_workspace_audio(&root, "", filter, || false).unwrap().unwrap();
        assert_eq!(report.paths, [root.join("Nested/Match.wav")]);
        assert_eq!(report.metadata_unavailable, [root.join("Broken.wav")]);
        assert!(super::search_workspace_audio(&root, "match", filter, || false).unwrap().unwrap().metadata_unavailable.is_empty());
        assert!(super::search_workspace_audio(&root, "", filter, || true).unwrap().is_none());
        let roots = AutomationRoots::new(&[&root.join("Nested")], &[]).unwrap().unwrap();
        assert!(confine(Some(&roots), || super::search_workspace_audio(&root, "", filter, || false)).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn workspace_preset_tags_search_exact_metadata_within_the_read_scope() {
        use serde_json::json;

        let root = crate::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Presets").unwrap();
        let library = root.join("Library");
        std::fs::create_dir_all(library.join("Nested")).unwrap();
        let first = library.join("One.json");
        let second = library.join("Nested/Two.JSON");
        let tagged = json!({"format": super::TRACK_PRESET_FORMAT, "tags": ["Dialogue", "Voice"]});
        for path in [&first, &second, &root.join("Outside.json")] {
            std::fs::write(path, tagged.to_string()).unwrap();
        }
        std::fs::write(library.join("dialogue.json"), json!({"format": super::TRACK_PRESET_FORMAT, "tags": ["Dialogue Bus"]}).to_string()).unwrap();
        std::fs::write(library.join("Unrelated.json"), json!({"format": "unrelated", "tags": ["Dialogue"]}).to_string()).unwrap();
        std::fs::File::create(library.join("Oversized.json")).unwrap().set_len(MAX_PRESET_BYTES + 1).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("Outside.json"), library.join("Outside.json")).unwrap();
        let roots = AutomationRoots::new(&[&library], &[]).unwrap().unwrap();
        confine(Some(&roots), || {
            assert!(search_track_presets(&root, "dialogue", || false).is_err());
            assert!(search_track_presets(&library, "dialogue", || true).unwrap().is_none());
            let report = search_track_presets(&library, " DiALoGuE ", || false).unwrap().unwrap();
            assert_eq!(report.paths, [second, first]);
            assert_eq!(report.skipped, 1);
        });
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn workspace_preview_decodes_a_bounded_prefix_and_requires_read_access() {
        let root = crate::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Workspace-Preview").unwrap();
        let path = root.join("Preview.wav");
        let unrelated = root.join("Unrelated");
        std::fs::create_dir(&unrelated).unwrap();
        let sample_rate = 8_000;
        let audio = craft_audio::AudioBuffer { sample_rate, channels: vec![vec![0.5; 8_000 * 31]] };
        let bytes = craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap();
        std::fs::write(&path, bytes).unwrap();

        assert!(decode_workspace_preview(&path, || true).unwrap().is_none());
        let report = decode_workspace_preview(&path, || false).unwrap().unwrap();
        assert_eq!(report.sample_rate, sample_rate);
        assert_eq!(report.frames(), 8_000 * 30);
        assert!(report.channels[0].iter().all(|sample| (*sample - 0.5).abs() < 0.000_1));
        let roots = AutomationRoots::new(&[&unrelated], &[]).unwrap().unwrap();
        assert!(confine(Some(&roots), || decode_workspace_preview(&path, || false)).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
