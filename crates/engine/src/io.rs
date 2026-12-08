//! Import, export, save/load, rendering helpers (bounce, consolidate, commit) and analysis.

use crate::{Engine, EngineError, Result};
use craft_audio::{AudioBuffer, EncodeOptions};
use serde_json::{Value, json};
use soundcraft_model::FileFormat;
use soundcraft_model::{BusId, ChannelFormat, Clip, ClipContent, Session, Source, SourceAudio, SourceId, TrackId, TrackKind};
use soundcraft_time::{Range, SampleRate, Samples};
use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) mod adm_link;
mod audio_relink;
mod bounce_output;
mod bounce_stems;
mod bundle;
mod cd_image;
mod collect_source;
mod compact_copy;
pub(crate) mod copy_rate;
pub(crate) mod drum_pattern;
mod elastic_copy;
pub(crate) mod field_recorder;
pub(crate) mod freeze;
mod import;
pub(crate) mod import_bwf;
pub(crate) mod import_depth;
#[cfg(not(target_arch = "wasm32"))]
mod local_converter;
mod media_copy;
mod midi;
mod midi_take;
mod missing_plugins;
mod movie_delivery;
pub(crate) mod mxf_export;
mod mxf_import;
pub(crate) mod native_source;
mod pcm_depth;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod ptx;
pub(crate) mod recovery_names;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod rex;
mod sd2_import;
pub(crate) use pcm_depth::CommitPrecision;
pub(crate) mod picture_copy;
mod range_copy;
mod record;
mod recorded_motion;
mod recording_time;
mod render;
mod session;
pub(crate) mod session_peaks;
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) mod session_writer;
pub use session_peaks::{SessionWaveformJob, SessionWaveformResult};
pub(crate) mod sliced_loop;
mod source_folders;
pub(crate) mod split_source;
mod strip;
pub(crate) mod track_bounce;
mod wav_recorded_channels;
mod workspace;
mod workspace_files;

pub use audio_relink::{
    AudioCandidate, AudioCandidateKind, MissingAudioReport, MissingAudioSearch, MissingAudioSource, can_substitute_audio, has_audio_identity,
};
pub(crate) use audio_relink::{confirm_audio_relink, relink_audio_identity, substitute_missing_audio};
pub use bounce_output::{BounceDelivery, BounceFile};
use bounce_output::{BounceSink, CompanionMp3};
pub(crate) use bounce_stems::PackedLayout;
use bundle::BundleLimits;
pub use bundle::{BUNDLE_EXTENSION, open_session_bytes, session_bundle};
pub(crate) use cd_image::import_cd_track;
pub use collect_source::can_collect_audio_source;
pub(crate) use collect_source::collect_audio_source;
pub use field_recorder::{
    FieldRecorderChannel, FieldRecorderCriteria, FieldRecorderMatches, FieldRecorderMetadata, FieldRecorderRecording, FieldRecorderTimecodeTake,
    FieldRecorderTimecodeTakes, field_recorder_matches, field_recorder_matches_with, field_recorder_metadata, field_recorder_timecode_takes,
};
pub(crate) use field_recorder::{expand_field_recorder, expand_field_recorder_takes, replace_field_recorder_channel};
pub(crate) use import::{AudioImportPlacement, MAX_IMPORT_SAMPLES, at_rate, place_decoded, place_transfer_import};
pub use import::{
    DecodedImport, ResampleQuality, add_source, decode_import, decode_import_reinterpreted, decode_import_with_format, decode_import_with_quality,
    import_audio_bytes, load_sampler_bytes, relink_videos,
};
pub use media_copy::{MediaCopyProgress, copy_media_file};
pub(crate) use midi::export_midi_with_format;
pub(crate) use midi::{MidiImportDestination, MidiImportOptions, import_midi, midi_clip_length};
pub use midi::{copy_midi_passage, export_midi, import_midi_bytes};
pub use midi_take::{
    MAX_MIDI_TAKE_EVENTS, MidiMergeRelease, MidiPass, MidiTake, MidiTakeEvent, RECORD_OFFSET_KEY, add_midi_recording, add_midi_recording_from,
    midi_record_inputs, record_offset, records_midi,
};
pub(crate) use missing_plugins::export_missing_plugins;
pub use missing_plugins::{MissingPlugin, missing_plugins};
pub use movie_delivery::{
    DeliveredMovie, MAX_MOVIE_AUDIO_STREAMS, MOVIE_BITRATE_RANGE, MovieAudioCodec, MovieBounce, MovieBounceOptions, MovieColorSpace,
    MoviePictureCodec,
};
pub(crate) use range_copy::{exported_range, splice_automation};
pub use record::{
    INPUT_DELAY_KEY, Recording, Take, add_recording, destructive_overwrite, input_delay, live_span, place_recording, place_recording_with_motion,
    place_recording_with_return_alignment, take_file_samples, take_part,
};
pub use recording_time::{RecordingTime, RecordingVolume, UnavailableRecordingTarget, recording_time};
pub(crate) use render::{CommitAutomation, CommitLayout, CommitOptions, CommitSourceAction, commit_track_with_options, commit_with_plugin_returns};
pub use render::{commit_track, consolidate, refuse_longer, render_clip_gain, render_limit, sanitize_name};
pub(crate) use session::open_session_with_writer;
pub(crate) use session::save_session_with_import_jobs;
pub(crate) use session::{
    DecodedFiles, PortableSessionOptions, create_saved_session, decode_file, load_session_template, open_session_linked, open_transfer_session,
    save_portable_session,
};
pub use session::{open_session, save_copy, save_session, save_session_copy};
pub(crate) use strip::transients_in_band;
pub use strip::{
    StripMode, StripNames, StripScan, TransientBand, bounded_to_track, name_stripped_clips, strip_silence, strip_silence_ranges, transients_in,
};
pub(crate) use wav_recorded_channels::{recorded_channel_names, rename_recorded_channel};
pub use workspace::{
    CatalogAsset, CatalogAudio, CatalogEdit, CatalogFolder, CatalogPlaceholder, CatalogTagQuery, WorkspaceAudioFilter, WorkspaceAudioInspection,
    WorkspaceCatalog, WorkspaceFileVersion, WorkspaceIndexReport, WorkspaceMatches, WorkspaceMetadataCriterion, WorkspaceMetadataField,
    WorkspaceMetadataOperator, WorkspaceProductionCandidate, WorkspaceProductionMatches, WorkspaceSearchFilters, WorkspaceTextMatch,
    can_preview_split_stereo, collect_workspace_catalog, create_workspace_catalog, decode_workspace_preview, decode_workspace_preview_at_tempo,
    decode_workspace_preview_loop, decode_workspace_split_preview, edit_workspace_catalog, inspect_cached_workspace_waveform,
    inspect_workspace_audio, is_workspace_media, open_workspace_catalog, place_catalog_placeholder, refresh_workspace_index, search_track_presets,
    search_workspace, search_workspace_audio, search_workspace_catalog, search_workspace_filtered, search_workspace_indexed,
    search_workspace_library, search_workspace_media, search_workspace_production_channels,
};
pub use workspace::{WorkspaceSpeechIndex, WorkspaceSpeechTranscript, index_workspace_speech, load_workspace_speech, parse_catalog_tags};
pub(crate) use workspace::{create_workspace_catalog_snapshot, decode_stem_file};
pub(crate) use workspace::{edit_workspace_file_comment, read_workspace_file_comment, workspace_file_comment_edit};
pub(crate) use workspace_files::{create_workspace_folder, duplicate_workspace_files, transfer_workspace_file};

pub(crate) const TRACK_PRESET_FORMAT: &str = "soundcraft-track-preset";

// ─── Checked file access ──────────────────────────────────────────────────────────────────────
//
// Every file a command names by path is read and written through the helpers below, so the
// automation roots (`crate::file_access`, `soundcraft-cli mcp --automation-read-root` and
// `--automation-write-root`) are checked in one place. A test in `file_access` keeps the rest of
// the engine from calling `std::fs` itself. Audio is decoded into the session's pool the moment it
// enters it (import, open, sampler load), so playback and bounce read nothing from disk and
// need no check of their own.

/// The bytes of the file at `path`, which must be inside the automation read root when there is
/// one. Only a regular file qualifies: a device or a pipe named by a session or a command would
/// never end or never answer. Errors name the file.
pub fn read_file(path: impl AsRef<Path>) -> Result<Vec<u8>> {
    read_file_within(path.as_ref(), false)
}

struct WorkspaceEntry {
    path: PathBuf,
    directory: bool,
    file: bool,
}

#[derive(Clone)]
pub(crate) struct VideoTiming {
    pub schedule: soundcraft_video::FrameSchedule,
    pub nominal_rate: f64,
}

pub(crate) fn video_timing(path: &str) -> Result<VideoTiming> {
    #[cfg(not(target_arch = "wasm32"))]
    let movie = {
        let (file, _) = open_checked_file(Path::new(path))?;
        soundcraft_video::Movie::open_source(Arc::new(file))
    };
    #[cfg(target_arch = "wasm32")]
    let movie = soundcraft_video::Movie::open(read_file(path)?);
    let movie = movie.map_err(|err| EngineError::Io(format!("{path}: {err}")))?;
    Ok(VideoTiming { schedule: movie.frame_schedule(), nominal_rate: movie.info().frame_rate })
}

/// Enumerate only an authorized directory. Entry kinds come from the directory entry itself,
/// so recursive workspace scans never follow symbolic links below the chosen root.
fn workspace_children(path: &Path) -> Result<impl Iterator<Item = std::io::Result<WorkspaceEntry>> + use<>> {
    crate::file_access::check_read(path).map_err(EngineError::Io)?;
    let children = std::fs::read_dir(path).map_err(|error| EngineError::Io(format!("{}: {error}", path.display())))?;
    Ok(children.map(|entry| {
        let entry = entry?;
        let kind = entry.file_type()?;
        Ok(WorkspaceEntry { path: entry.path(), directory: kind.is_dir(), file: kind.is_file() })
    }))
}

/// Some codecs need the entire compressed stream even when the preview only decodes a prefix.
fn open_workspace_preview(path: &Path, canonical_only: bool) -> Result<craft_audio::ReadSeekSource<std::fs::File>> {
    const MAX_PREVIEW_FILE_BYTES: u64 = 256 * 1024 * 1024;
    let (file, canonical) = open_checked_file(path)?;
    if canonical_only && path != canonical {
        return Err(EngineError::Io(format!("{}: the selected audio file location changed", path.display())));
    }
    // Keep the observed length fixed even if another process appends to the file.
    let source = craft_audio::ReadSeekSource::new(file).map_err(|error| EngineError::Io(format!("{}: {error}", path.display())))?;
    if craft_audio::ByteSource::len(&source) > MAX_PREVIEW_FILE_BYTES {
        return Err(EngineError::Io(format!("{}: file exceeds the 256 MiB Workspace preview limit", path.display())));
    }
    Ok(source)
}

/// [`read_file`]; a `session` file is refused ([`session_size`]) past [`session_limit`].
fn read_file_within(path: &Path, session: bool) -> Result<Vec<u8>> {
    use std::io::Read as _;
    crate::file_access::check_read(path).map_err(EngineError::Io)?;
    let err = |err: std::io::Error| EngineError::Io(format!("{}: {err}", path.display()));
    let meta = std::fs::metadata(path).map_err(err)?;
    if !meta.is_file() {
        return Err(EngineError::Io(format!("{}: not a regular file", path.display())));
    }
    if !session {
        return std::fs::read(path).map_err(err);
    }
    session_size(path.display(), meta.len(), false)?;
    // The file may have grown since: never read more than one byte past the limit.
    let mut data = Vec::new();
    std::fs::File::open(path).map_err(err)?.take(session_limit().saturating_add(1)).read_to_end(&mut data).map_err(err)?;
    session_size(path.display(), data.len() as u64, false)?;
    Ok(data)
}

/// `O_NONBLOCK` of the platforms that have a FIFO to wait on (std has no name for it, and this crate has no unsafe
/// code or libc); 0 elsewhere, where a FIFO open still waits for a writer.
#[cfg(unix)]
const O_NONBLOCK: i32 = if cfg!(all(
    any(target_os = "linux", target_os = "android"),
    not(any(
        target_arch = "mips",
        target_arch = "mips32r6",
        target_arch = "mips64",
        target_arch = "mips64r6",
        target_arch = "sparc",
        target_arch = "sparc64"
    ))
)) {
    0x800
} else if cfg!(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "dragonfly"
)) {
    0x4
} else {
    0
};

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
pub(crate) type SerialDevice = File;

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
pub(crate) fn open_deck_serial(path: &Path) -> io::Result<SerialDevice> {
    use rustix::fs::{Mode, OFlags};
    use std::os::unix::fs::FileTypeExt;
    let check = |path: &Path| {
        crate::file_access::check_read(path)
            .and_then(|()| crate::file_access::check_write(path))
            .map_err(|error| io::Error::new(io::ErrorKind::PermissionDenied, error))
    };
    let not_device = || io::Error::new(io::ErrorKind::InvalidData, "not a serial device");
    check(path)?;
    let canonical = std::fs::canonicalize(path)?;
    check(&canonical)?;
    let before = std::fs::metadata(&canonical)?;
    if !before.file_type().is_char_device() {
        return Err(not_device());
    }
    let flags = OFlags::RDWR | OFlags::NOCTTY | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOFOLLOW;
    let file = File::from(rustix::fs::open(&canonical, flags, Mode::empty())?);
    let opened = file.metadata()?;
    if !opened.file_type().is_char_device() || file_identity(&opened) != file_identity(&before) {
        return Err(not_device());
    }
    Ok(file)
}

struct StagedCopy {
    folder: PathBuf,
    path: PathBuf,
    owns_part: bool,
}

impl StagedCopy {
    fn new(destination: &Path) -> Result<Self> {
        let folder = crate::autosave::create_unique_folder(destination, ".soundcraft-media-copy")
            .map_err(|error| EngineError::Io(format!("{}: {error}", destination.display())))?;
        let path = folder.join("media.part");
        Ok(Self { folder, path, owns_part: false })
    }

    fn open(&mut self) -> Result<std::fs::File> {
        crate::file_access::check_write(&self.path).map_err(EngineError::Io)?;
        let file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&self.path)
            .map_err(|error| EngineError::Io(format!("{}: {error}", self.path.display())))?;
        self.owns_part = true;
        Ok(file)
    }
}

impl Drop for StagedCopy {
    fn drop(&mut self) {
        if self.owns_part {
            let _ = std::fs::remove_file(&self.path);
        }
        let _ = std::fs::remove_dir(&self.folder);
    }
}

fn has_multiple_file_links(metadata: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        metadata.nlink() > 1
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        false
    }
}

/// Open a regular file inside the read scope and verify its identity where the host allows it.
pub(crate) fn open_checked_file(path: &Path) -> Result<(std::fs::File, PathBuf)> {
    open_checked_file_with(path, false)
}

fn open_checked_file_with(path: &Path, writable: bool) -> Result<(std::fs::File, PathBuf)> {
    crate::file_access::check_read(path).map_err(EngineError::Io)?;
    if writable {
        crate::file_access::check_write(path).map_err(EngineError::Io)?;
    }
    let err = |err: std::io::Error| EngineError::Io(format!("{}: {err}", path.display()));
    // opened without waiting for a FIFO's writer (the type is checked on the opened handle, below)
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(writable);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, O_NONBLOCK);
    let file = options.open(path).map_err(err)?;
    if !file.metadata().map_err(err)?.is_file() {
        return Err(EngineError::Io(format!("{}: not a regular file", path.display())));
    }
    let key = canonical_path(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let (a, b) = (file.metadata().map_err(err)?, std::fs::metadata(&key).map_err(err)?);
        if (a.dev(), a.ino()) != (b.dev(), b.ino()) {
            return Err(EngineError::Io(format!("{}: changed while it was opened", path.display())));
        }
    }
    Ok((file, key))
}

/// [`read_file`] for a file that must also resolve inside the canonical folder `root`.
pub(crate) fn read_file_inside(path: &Path, root: &Path) -> Result<Vec<u8>> {
    use std::io::Read;
    let (mut file, key) = open_checked_file(path)?;
    if !key.starts_with(root) {
        return Err(EngineError::Io(format!("{}: outside the folder it must stay in", path.display())));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(|err| EngineError::Io(format!("{}: {err}", path.display())))?;
    Ok(bytes)
}

/// [`read_file`] as UTF-8 text.
pub fn read_text(path: impl AsRef<Path>) -> Result<String> {
    let path = path.as_ref();
    utf8(path, read_file(path)?)
}

/// Read a user-selected, bounded calibration file through the normal checked filesystem path.
pub fn read_headphone_profile(path: &Path) -> Result<soundcraft_model::renderer_monitor::HeadphoneProfile> {
    use std::io::Read;
    const LIMIT: u64 = 4096;
    let (file, _) = open_checked_file(path)?;
    let fail = |error: &dyn std::fmt::Display| EngineError::Io(format!("{}: {error}", path.display()));
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes).map_err(|error| fail(&error))?;
    if bytes.len() as u64 > LIMIT {
        return Err(fail(&"headphone calibration exceeds 4 KiB"));
    }
    let profile: soundcraft_model::renderer_monitor::HeadphoneProfile = serde_json::from_slice(&bytes).map_err(|error| fail(&error))?;
    if !profile.is_valid() {
        return Err(fail(&"expected version 1, interaural delay 100–900 µs, and ear trims between -12 and 12 dB"));
    }
    Ok(profile)
}

fn utf8(path: &Path, bytes: Vec<u8>) -> Result<String> {
    String::from_utf8(bytes).map_err(|err| EngineError::Io(format!("{}: {err}", path.display())))
}

/// The largest session (`.scraft`) SoundCraft opens or saves. A session is read whole and parsed
/// in one go, so a larger one is refused by its size before it is read, and never written (it
/// could not be opened again); real sessions are far smaller.
pub const MAX_SESSION_BYTES: u64 = 256 << 20;

#[cfg(test)]
thread_local! {
    /// A smaller limit than [`MAX_SESSION_BYTES`] for the tests on this thread ([`SessionLimit`]).
    static TEST_SESSION_LIMIT: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// [`MAX_SESSION_BYTES`] (in tests, the limit a [`SessionLimit`] set on this thread).
pub(crate) fn session_limit() -> u64 {
    #[cfg(test)]
    if let Some(limit) = TEST_SESSION_LIMIT.with(std::cell::Cell::get) {
        return limit;
    }
    MAX_SESSION_BYTES
}

/// While it lives, sessions on this thread are opened and saved up to the limit given to
/// [`SessionLimit::set`] instead of [`MAX_SESSION_BYTES`], so tests reach it with small sessions.
#[cfg(test)]
pub(crate) struct SessionLimit;

#[cfg(test)]
impl SessionLimit {
    pub(crate) fn set(limit: u64) -> SessionLimit {
        TEST_SESSION_LIMIT.with(|l| l.set(Some(limit)));
        SessionLimit
    }
}

#[cfg(test)]
impl Drop for SessionLimit {
    fn drop(&mut self) {
        TEST_SESSION_LIMIT.with(|l| l.set(None));
    }
}

/// Refuses the session `name` of `len` bytes when it is larger than [`session_limit`]: too large
/// to open, or, when `saving`, to save.
pub(crate) fn session_size(name: impl std::fmt::Display, len: u64, saving: bool) -> Result<()> {
    craft_scraft_format::check_session_size(&name.to_string(), len, session_limit(), saving).map_err(|error| EngineError::Io(error.to_string()))
}

/// [`read_text`] for a session file: refused, unread, past [`session_limit`].
pub(crate) fn read_session_text(path: impl AsRef<Path>) -> Result<String> {
    let path = path.as_ref();
    craft_scraft_format::read_session_data(&path.display().to_string(), read_file_within(path, true)?, session_limit())
        .map_err(|error| EngineError::Io(error.to_string()))
}

/// A bare `.scraft` handed over as bytes (the browser) as text: refused, uncopied, past
/// [`session_limit`].
pub(crate) fn session_bytes_text(name: &str, bytes: &[u8]) -> Result<String> {
    craft_scraft_format::read_session_bytes(name, bytes, session_limit()).map_err(|error| EngineError::Io(error.to_string()))
}

/// Is there a file at `path` the automation read root lets us see? A path outside the root is
/// reported as not found, so a command can't probe for files beyond it.
pub fn file_found(path: impl AsRef<Path>) -> bool {
    let path = path.as_ref();
    crate::file_access::check_read(path).is_ok() && path.is_file()
}

/// A managed media file already at its destination may be reused only when the file and its
/// managed directory are physical entries. A link pointing back outside is not portable.
fn is_managed_file(path: &Path, dir: &Path) -> bool {
    path.parent() == Some(dir)
        && std::fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir())
        && std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file())
}

/// The file a path stored in the session file `session` refers to, or why it is not opened.
///
/// Every path a session names (audio sources, movies) goes through here before it reaches the
/// file system. A relative path is taken from the session's folder, and only files on this
/// computer or on the network share the session itself is on are opened (`craft_docpath`).
/// Paths the person picks in this session (imports) are not stored paths and skip this.
pub fn stored_path(stored: &str, session: &Path) -> std::result::Result<PathBuf, String> {
    let session = std::path::absolute(session).unwrap_or_else(|_| session.to_path_buf());
    craft_docpath::resolve_absolute(stored, Some(&session)).map_err(|why| format!("not opened: {why}"))
}

/// Locate a source's existing disk file using the session's native media path rules.
pub fn audio_source_file(e: &Engine, id: soundcraft_model::SourceId) -> std::result::Result<PathBuf, String> {
    let s = e.session();
    let source = s.source(id).ok_or_else(|| "Audio source not found".to_string())?;
    let stored = Path::new(&source.path);
    let session = e.path.as_deref().map(PathBuf::from).or_else(|| s.folder.as_ref().map(|folder| folder.join("Session.scraft")));
    if source.path.is_empty() || (!stored.is_absolute() && (session.is_none() || source.unsaved)) {
        return Err(format!("Audio source {} has no saved file", source.name));
    }
    let path = stored_path(&source.path, session.as_deref().unwrap_or(Path::new("Session.scraft")))?;
    if !file_found(&path) {
        return Err(format!("Audio source file is unavailable at {}", path.display()));
    }
    Ok(path)
}

/// Measurements from the disk file before any session sample-rate conversion or clip edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct AudioFileProperties {
    pub sample_rate: u32,
    pub channels: u16,
    pub frames: Option<u64>,
}

/// Inspect a checked regular audio file, without decoding samples to determine its length.
pub fn probe_audio_file_properties(path: &Path) -> Result<AudioFileProperties> {
    let (info, length_known) = probe_audio_file(path)?;
    Ok(AudioFileProperties::from_probe(&info, length_known))
}

impl AudioFileProperties {
    fn from_probe(info: &craft_audio::AudioInfo, length_known: bool) -> Self {
        Self { sample_rate: info.sample_rate, channels: info.channels, frames: length_known.then_some(info.frames) }
    }
}

fn probe_audio_file(path: &Path) -> Result<(craft_audio::AudioInfo, bool)> {
    let error = |message: &dyn std::fmt::Display| EngineError::Io(format!("{}: {message}", path.display()));
    let (file, _) = open_checked_file(path)?;
    // Some decoder fallbacks map the whole encoded file. Keep the probe within the existing
    // in-memory document byte budget, including when a small file grows after it is opened.
    let input = craft_audio::ReadSeekSource::new(file).map_err(|err| error(&err))?;
    if craft_audio::ByteSource::len(&input) > MAX_SESSION_BYTES {
        return Err(error(&"audio file is too large to inspect"));
    }
    let ext = path.extension().and_then(OsStr::to_str);
    let decoder = craft_audio::Decoder::open(input, ext, &craft_audio::DecodeOptions::default()).map_err(|err| error(&err))?;
    Ok((decoder.info().clone(), decoder.length_known()))
}

/// Read ADM metadata and, when requested, PCM through the same checked file handle.
pub(crate) fn read_adm_master(path: &Path, decode_audio: bool) -> Result<crate::adm::Master> {
    let (file, _) = open_checked_file(path)?;
    crate::adm::read(file, decode_audio).map_err(|error| EngineError::Io(format!("{}: {error}", path.display())))
}

/// Read a short mono or stereo impulse response without buffering arbitrary encoded or decoded data.
pub(crate) fn decode_impulse_response(path: &Path, rate: u32) -> Result<(FileFormat, AudioBuffer)> {
    use soundcraft_dsp::plugins::convolution::max_response_frames;

    const MAX_ENCODED_BYTES: u64 = 64 << 20;
    let failed = |message: &dyn std::fmt::Display| EngineError::Io(format!("{}: {message}", path.display()));
    let max_frames = max_response_frames(rate);
    if max_frames == 0 {
        return Err(failed(&"The session sample rate is invalid."));
    }
    let (file, _) = open_checked_file(path)?;
    let source = craft_audio::ReadSeekSource::new(file).map_err(|error| failed(&error))?;
    if craft_audio::ByteSource::len(&source) > MAX_ENCODED_BYTES {
        return Err(failed(&"The impulse response file exceeds 64 MiB."));
    }
    let extension = path.extension().and_then(OsStr::to_str);
    let mut decoder = craft_audio::Decoder::open(source, extension, &craft_audio::DecodeOptions::default()).map_err(|error| failed(&error))?;
    let info = decoder.info();
    let from = info.sample_rate;
    let channels = usize::from(info.channels);
    if from == 0 || !(1..=2).contains(&channels) {
        return Err(failed(&"An impulse response must be mono or stereo audio with a valid sample rate."));
    }
    let format = FileFormat::of(info);
    let duration = max_frames as f64 / f64::from(rate);
    let too_long =
        format!("The impulse response exceeds the supported length of {duration:.2} seconds at this session rate or the source frame limit.");
    let source_limit = (max_frames as u64 * u64::from(from) / u64::from(rate)).min(max_response_frames(from) as u64) as usize;
    if decoder.length_known() && info.frames > source_limit as u64 {
        return Err(failed(&too_long));
    }
    let mut audio = AudioBuffer { sample_rate: from, channels: vec![Vec::new(); channels] };
    while let Some(block) = decoder.next_block().map_err(|error| failed(&error))? {
        if block.sample_rate != from || block.channels.len() != channels {
            return Err(failed(&"The format changes within the impulse response."));
        }
        if audio.frames().saturating_add(block.frames()) > source_limit {
            return Err(failed(&too_long));
        }
        for (dst, src) in audio.channels.iter_mut().zip(block.channels) {
            if src.iter().any(|sample| !sample.is_finite()) {
                return Err(failed(&"The impulse response contains invalid samples."));
            }
            dst.extend(src);
        }
    }
    let audio = at_rate(audio, rate, max_frames * channels).map_err(|error| failed(&error.message(&too_long)))?;
    if audio.frames() == 0 {
        return Err(failed(&"The impulse response has no frames at the session sample rate."));
    }
    Ok((format, audio))
}

/// Create `dir` and its parents, inside the automation write root when there is one. The browser
/// has no folders: there each file is delivered by its name ([`write_file`]) and this does nothing.
pub(crate) fn make_dir(dir: impl AsRef<Path>) -> Result<()> {
    if cfg!(target_arch = "wasm32") {
        return Ok(());
    }
    let dir = dir.as_ref();
    // The empty folder of a bare file name ("t.scraft") is the working directory, which the root
    // check would refuse as an empty path.
    let checked = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
    crate::file_access::check_write(checked).map_err(EngineError::Io)?;
    std::fs::create_dir_all(dir).map_err(|err| EngineError::Io(format!("{}: {err}", dir.display())))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PathKind {
    File,
    Directory,
    Other,
}

/// Inspect an authorized entry without following its final symlink.
pub(crate) fn path_kind(path: &Path) -> io::Result<PathKind> {
    crate::file_access::check_read(path).map_err(io::Error::other)?;
    let kind = std::fs::symlink_metadata(path)?.file_type();
    Ok(if kind.is_file() {
        PathKind::File
    } else if kind.is_dir() {
        PathKind::Directory
    } else {
        PathKind::Other
    })
}

pub(crate) fn read_dir_checked(path: &Path) -> io::Result<std::fs::ReadDir> {
    crate::file_access::check_read(path).map_err(io::Error::other)?;
    std::fs::read_dir(path)
}

/// Sum the sizes of regular entries in one authorized directory without following symlinks.
pub(crate) fn regular_directory_bytes_checked(path: &Path) -> io::Result<u64> {
    read_dir_checked(path)?.try_fold(0u64, |total, entry| {
        let metadata = entry?.metadata()?;
        Ok(if metadata.is_file() { total.saturating_add(metadata.len()) } else { total })
    })
}

/// Claim one directory exclusively within the permitted write scope.
pub(crate) fn create_dir_checked(path: &Path) -> io::Result<()> {
    crate::file_access::check_write(path).map_err(io::Error::other)?;
    std::fs::create_dir(path)
}

/// Claim a directory exclusively with owner-only permissions on Unix.
#[cfg(not(target_arch = "wasm32"))]
fn create_private_dir_checked(path: &Path) -> io::Result<()> {
    crate::file_access::check_write(path).map_err(io::Error::other)?;
    let builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = builder;
        builder.mode(0o700);
        builder
    };
    builder.create(path)
}

/// Create a new checked output without replacing a file or following its final component.
#[cfg(not(target_arch = "wasm32"))]
fn create_new_output_checked(path: &Path) -> io::Result<std::fs::File> {
    crate::file_access::check_write(path).map_err(io::Error::other)?;
    std::fs::OpenOptions::new().write(true).create_new(true).open(path)
}

/// Remove an owned directory and its contents within the permitted write scope.
pub(crate) fn remove_tree_checked(path: &Path) -> io::Result<()> {
    crate::file_access::check_write(path).map_err(io::Error::other)?;
    std::fs::remove_dir_all(path)
}

fn read_entry_exists(path: &Path) -> Result<bool> {
    crate::file_access::check_read(path).map_err(EngineError::Io)?;
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(EngineError::Io(format!("{}: {error}", path.display()))),
    }
}

fn checked_read_metadata(path: &Path) -> Result<Metadata> {
    crate::file_access::check_read(path).map_err(EngineError::Io)?;
    std::fs::metadata(path).map_err(|error| EngineError::Io(format!("{}: {error}", path.display())))
}

fn read_directory_metadata(path: &Path) -> Result<Metadata> {
    let info = checked_read_metadata(path)?;
    if !info.is_dir() {
        return Err(EngineError::Io(format!("{}: select a folder", path.display())));
    }
    Ok(info)
}

fn is_regular_read_entry(path: &Path) -> bool {
    crate::file_access::check_read(path).is_ok() && std::fs::symlink_metadata(path).is_ok_and(|info| info.is_file())
}

fn write_entry_exists(path: &Path) -> Result<bool> {
    let parent = path.parent().ok_or_else(|| EngineError::Io(format!("{}: no parent folder", path.display())))?;
    let parent = if parent.as_os_str().is_empty() { Path::new(".") } else { parent };
    crate::file_access::check_write(parent).map_err(EngineError::Io)?;
    Ok(std::fs::symlink_metadata(path).is_ok())
}

pub(crate) fn remove_file_checked(path: &Path) -> io::Result<()> {
    crate::file_access::check_write(path).map_err(io::Error::other)?;
    std::fs::remove_file(path)
}

fn discard_bounce_part(path: &Path) {
    let _ = remove_file_checked(path);
}

fn create_dir_new(path: &Path) -> Result<io::Result<()>> {
    crate::file_access::check_write(path).map_err(EngineError::Io)?;
    Ok(std::fs::create_dir(path))
}

#[cfg(unix)]
fn file_identity(info: &Metadata) -> (u64, u64, i64, i64) {
    use std::os::unix::fs::MetadataExt;
    (info.dev(), info.ino(), info.ctime(), info.ctime_nsec())
}

/// Release an individually owned empty directory inside the write scope.
pub(crate) fn remove_dir_checked(path: &Path) -> io::Result<()> {
    crate::file_access::check_write(path).map_err(io::Error::other)?;
    std::fs::remove_dir(path)
}

/// A checked advisory lock held for the lifetime of a managed document or cache transaction.
pub(crate) struct CheckedFile {
    _lock: std::fs::File,
}

pub(crate) fn open_usage_lock(path: &Path, exclusive: bool) -> Result<CheckedFile> {
    let fail = |why: &dyn std::fmt::Display| EngineError::Io(format!("{}: {why}", path.display()));
    let existing = || {
        let (file, resolved) = open_checked_file_with(path, exclusive)?;
        if resolved != path {
            return Err(fail(&"expected a regular cache usage lock"));
        }
        Ok(file)
    };
    let file = match path_kind(path) {
        Ok(PathKind::File) => existing()?,
        Ok(_) => return Err(fail(&"expected a regular cache usage lock")),
        Err(why) if why.kind() == io::ErrorKind::NotFound => {
            crate::file_access::check_write(path).map_err(EngineError::Io)?;
            match std::fs::OpenOptions::new().create_new(true).read(true).write(true).open(path) {
                Ok(file) => file,
                Err(why) if why.kind() == io::ErrorKind::AlreadyExists => existing()?,
                Err(why) => return Err(fail(&why)),
            }
        }
        Err(why) => return Err(fail(&why)),
    };
    let result = if exclusive { file.try_lock() } else { file.try_lock_shared() };
    result.map_err(|why| fail(&why))?;
    Ok(CheckedFile { _lock: file })
}

/// A session marker follows the document's real location, including when it is opened through
/// a directory alias. An unsaved path is resolved against its existing parent if possible.
fn session_writer_target(path: &Path) -> Result<Option<PathBuf>> {
    if crate::file_access::check_read(path).is_err() {
        crate::file_access::check_write(path).map_err(EngineError::Io)?;
    }
    let failure = |err: io::Error| EngineError::Io(format!("{}: {err}", path.display()));
    match std::fs::canonicalize(path) {
        Ok(file) => Ok(Some(file)),
        Err(why) if why.kind() == io::ErrorKind::NotFound => {
            let parent = path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."));
            match std::fs::canonicalize(parent) {
                Ok(parent) => Ok(path.file_name().map(|name| parent.join(name))),
                Err(why) if why.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(why) => Err(failure(why)),
            }
        }
        Err(why) => Err(failure(why)),
    }
}

fn create_writer_marker(path: &Path, token: &[u8]) -> io::Result<()> {
    use std::io::Write;
    crate::file_access::check_write(path).map_err(io::Error::other)?;
    let mut marker = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
    if let Err(why) = marker.write_all(token) {
        drop(marker);
        let _ = remove_file_checked(path);
        return Err(why);
    }
    Ok(())
}

/// This only reads a token the writer created, inside its write scope, including write-only
/// automation roots. An unexpected file type or contents fails the ownership check.
fn writer_marker_matches(path: &Path, token: &[u8]) -> bool {
    use std::io::Read;
    if crate::file_access::check_write(path).is_err() || !std::fs::symlink_metadata(path).is_ok_and(|info| info.is_file()) {
        return false;
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, O_NONBLOCK);
    options.open(path).is_ok_and(|file| {
        let mut contents = Vec::new();
        file.metadata().is_ok_and(|info| info.is_file()) && file.take(token.len() as u64 + 1).read_to_end(&mut contents).is_ok() && contents == token
    })
}

/// Move a selected managed folder within the write scope.
pub(crate) fn rename_checked(source: &Path, destination: &Path) -> io::Result<()> {
    crate::file_access::check_write(source).map_err(io::Error::other)?;
    crate::file_access::check_write(destination).map_err(io::Error::other)?;
    std::fs::rename(source, destination)
}

pub(crate) fn with_exclusive_file<T>(path: &Path, write: impl FnOnce() -> Result<T>) -> Result<T> {
    crate::file_access::check_write(path).map_err(EngineError::Io)?;
    let fail = |error: io::Error| EngineError::Io(format!("{}: {error}", path.display()));
    let lock = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path).map_err(fail)?;
    if !lock.metadata().map_err(fail)?.is_file() {
        return Err(EngineError::Io(format!("{}: not a regular file", path.display())));
    }
    lock.try_lock().map_err(|error| EngineError::Io(format!("{}: {error}", path.display())))?;
    write()
}

pub(crate) fn move_file_new(source: &Path, target: &Path) -> Result<io::Result<()>> {
    crate::file_access::check_write(source).map_err(EngineError::Io)?;
    crate::file_access::check_write(target).map_err(EngineError::Io)?;
    Ok(move_new(source, target))
}

#[cfg(unix)]
fn same_volume(file: &File, _source: &Path, _folder: &Path, destination: &Metadata) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    Ok(file.metadata()?.dev() == destination.dev())
}

#[cfg(windows)]
fn same_volume(_file: &File, source: &Path, folder: &Path, _destination: &Metadata) -> io::Result<bool> {
    fn mount(path: &Path) -> io::Result<String> {
        let name = windows_path(path)?;
        winsafe::GetVolumePathName(name).map_err(|error| io::Error::from_raw_os_error(error.raw() as i32))
    }
    Ok(mount(source)?.eq_ignore_ascii_case(&mount(folder)?))
}

#[cfg(not(any(unix, windows)))]
fn same_volume(_file: &File, _source: &Path, _folder: &Path, _destination: &Metadata) -> io::Result<bool> {
    Ok(true)
}

#[cfg(windows)]
fn windows_path(path: &Path) -> io::Result<&str> {
    path.to_str().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "The filename must be valid Unicode"))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn move_new(source: &Path, target: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, source, CWD, target, RenameFlags::NOREPLACE).map_err(|error| io::Error::from_raw_os_error(error.raw_os_error()))
}

#[cfg(windows)]
fn move_new(source: &Path, target: &Path) -> io::Result<()> {
    winsafe::MoveFileEx(windows_path(source)?, Some(windows_path(target)?), winsafe::co::MOVEFILE::WRITE_THROUGH)
        .map_err(|error| io::Error::from_raw_os_error(error.raw() as i32))
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn move_new(source: &Path, target: &Path) -> io::Result<()> {
    std::fs::hard_link(source, target)?;
    if let Err(error) = std::fs::remove_file(source) {
        let _ = std::fs::remove_file(target);
        return Err(error);
    }
    Ok(())
}

/// `path` with its links followed, inside the automation read root when there is one. The root is
/// checked on the path as named (links followed, a missing tail resolved by its nearest folder)
/// before anything is resolved, so a name that leads out of the root is refused the same way
/// whether or not it exists there.
pub(crate) fn canonical_path(path: impl AsRef<Path>) -> Result<PathBuf> {
    let path = path.as_ref();
    let checked = if path.as_os_str().is_empty() { Path::new(".") } else { path };
    crate::file_access::check_read(checked).map_err(EngineError::Io)?;
    std::fs::canonicalize(path).map_err(|err| EngineError::Io(format!("{}: {err}", path.display())))
}

/// Find an exact native-media fingerprint in one user-selected folder. Only regular files of
/// the expected size are hashed, and hashing never allocates a full candidate in memory.
fn find_identified_audio(folder: &Path, bytes: u64, sha256: &str) -> Result<PathBuf> {
    const MAX_ENTRIES: usize = 4096;
    crate::file_access::check_read(folder).map_err(EngineError::Io)?;
    let folder = std::path::absolute(folder).map_err(|error| EngineError::Io(format!("{}: {error}", folder.display())))?;
    let entries = std::fs::read_dir(&folder).map_err(|error| EngineError::Io(format!("{}: {error}", folder.display())))?;
    let mut candidates = Vec::new();
    for (index, entry) in entries.enumerate() {
        if index == MAX_ENTRIES {
            return Err(EngineError::Io("Choose a media folder with fewer entries".into()));
        }
        let entry = entry.map_err(|error| EngineError::Io(format!("{}: {error}", folder.display())))?;
        let file = entry.path();
        if crate::file_access::check_read(&file).is_ok() && entry.metadata().is_ok_and(|info| info.is_file() && info.len() == bytes) {
            candidates.push(file);
        }
    }
    candidates.sort_unstable();
    let mut remaining = native_source::MAX_NATIVE_BYTES * 2;
    for candidate in candidates {
        remaining = remaining.checked_sub(bytes).ok_or_else(|| EngineError::Io("Choose a media folder with fewer same-size candidates".into()))?;
        if audio_hash(&candidate, bytes, &|| false).is_ok_and(|hash| hash == sha256) {
            return Ok(candidate);
        }
    }
    Err(EngineError::Io("No file in the selected folder matches the saved audio identity".into()))
}

fn audio_hash(path: &Path, expected_bytes: u64, canceled: &impl Fn() -> bool) -> Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;

    let (file, _) = open_checked_file(path)?;
    if !file.metadata().is_ok_and(|info| info.len() == expected_bytes) {
        return Err(EngineError::Io(format!("{}: file changed during relink", path.display())));
    }
    let error = |err| EngineError::Io(format!("{}: {err}", path.display()));
    let mut file = file.take(expected_bytes + 1);
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 16384];
    loop {
        if canceled() {
            return Err(EngineError::Io("Audio search canceled".into()));
        }
        let count = file.read(&mut buffer).map_err(error)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    if file.limit() != 1 {
        return Err(EngineError::Io(format!("{}: file size changed during relink", path.display())));
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Write `bytes` to the file at `path`, inside the automation write root when there is one.
pub(crate) fn write_path(path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> Result<()> {
    let path = path.as_ref();
    crate::file_access::check_write(path).map_err(EngineError::Io)?;
    std::fs::write(path, bytes).map_err(|err| EngineError::Io(format!("{}: {err}", path.display())))
}

/// Import a movie: a Video track clip spanning the picture (the movie is referenced by `path`,
/// never copied) plus its audio on a new audio track when it has a usable audio stream. Fails
/// only when the file has neither a readable picture nor audio.
pub fn import_video_bytes(e: &mut Engine, path: &str, bytes: Vec<u8>, at: Samples) -> Result<Value> {
    import_video_with_options(
        e,
        path,
        bytes,
        VideoImportOptions { at, destination: None, import_audio: true, require_picture: false, movie_timecode: false },
    )
}

/// Decode movie audio in picture time. Keep its source origin so a trimmed picture clip can
/// point into the extracted source at the same offset. Pad gaps if part of its interval has audio.
pub(crate) fn movie_audio_for_clip(path: &str, rate: soundcraft_time::SampleRate, offset: Samples, length: Samples) -> Result<AudioBuffer> {
    use soundcraft_video::isobmff::{TrackKind, open};
    let fail = |why: &str| EngineError::Io(format!("{path}: {why}"));
    let bytes = read_file(path)?;
    let movie = open(&bytes).map_err(|err| fail(&err.to_string()))?;
    let track = movie.tracks.iter().find(|track| track.kind == TrackKind::Audio).ok_or_else(|| fail("the movie has no audio track"))?;
    const NORMAL_RATE: i32 = 1 << 16;
    let onset_seconds = match track.edits.as_slice() {
        [] => track.presentation_pts(0).unwrap_or(0) as f64 / f64::from(track.timescale.max(1)),
        [media] if media.media_time >= 0 && media.media_rate == NORMAL_RATE => 0.0,
        [gap, media] if gap.media_time < 0 && media.media_time >= 0 && media.media_rate == NORMAL_RATE => {
            gap.segment_duration as f64 / f64::from(movie.timescale.max(1))
        }
        _ => return Err(fail("the movie uses an unsupported audio edit list")),
    };
    let (_, audio) = craft_audio::decode(&bytes, Path::new(path).extension().and_then(OsStr::to_str)).map_err(|err| fail(&err.to_string()))?;
    let mut audio = at_rate(audio, rate.hz(), MAX_IMPORT_SAMPLES).map_err(|err| fail(&err.message("the movie audio is too large to extract")))?;
    let onset = rate.samples(onset_seconds);
    let end = offset.saturating_add(length);
    let frames = audio.frames();
    let audio_end = onset.saturating_add(i64::try_from(frames).unwrap_or(i64::MAX));
    if frames == 0 || offset < 0 || length <= 0 || end <= onset || offset >= audio_end {
        return Err(fail("the selected picture interval contains no movie audio"));
    }
    let required = usize::try_from(end.max(audio_end)).map_err(|_| fail("the movie audio is too large to extract"))?;
    if required.saturating_mul(audio.channels.len()) > MAX_IMPORT_SAMPLES {
        return Err(fail("the movie audio is too large to extract"));
    }
    for channel in &mut audio.channels {
        channel.truncate(frames);
        if onset > 0 {
            let start = onset as usize;
            channel.resize(required, 0.0);
            channel.copy_within(..frames, start);
            channel[..start].fill(0.0);
        } else if onset < 0 {
            let skip = usize::try_from(onset.unsigned_abs()).unwrap_or(usize::MAX).min(channel.len());
            channel.drain(..skip);
        }
        channel.resize(required, 0.0);
    }
    Ok(audio)
}

pub(crate) fn movie_clip_length(duration: f64, rate: SampleRate) -> Samples {
    let length = (duration * rate.as_f64()).round();
    if length.is_finite() { (length as Samples).clamp(1, Samples::from(rate.hz()) * 3600 * 48) } else { 1 }
}

pub(crate) struct VideoImportOptions {
    pub at: Samples,
    pub destination: Option<TrackId>,
    pub import_audio: bool,
    pub require_picture: bool,
    pub movie_timecode: bool,
}

/// Import picture at a caller-selected destination and include movie audio if requested.
pub(crate) fn import_video_with_options(e: &mut Engine, path: &str, bytes: Vec<u8>, options: VideoImportOptions) -> Result<Value> {
    let VideoImportOptions { mut at, destination, import_audio, require_picture, movie_timecode } = options;
    let stem = Path::new(path).file_stem().and_then(OsStr::to_str).unwrap_or("Video").to_string();
    let ext = Path::new(path).extension().and_then(OsStr::to_str).unwrap_or("mp4").to_ascii_lowercase();
    let bytes: Arc<[u8]> = bytes.into();
    let audio_name = format!("{stem} audio.{}", if ext == "mov" { "mp4" } else { ext.as_str() });
    let import_movie_audio = |e: &mut Engine, at: Samples| import_audio_bytes(e, &audio_name, &bytes, Some(path), None, at);
    let info = match soundcraft_video::Movie::open(Arc::clone(&bytes)) {
        Ok(movie) => {
            if movie_timecode {
                let (frame, config) = movie.start_timecode().map_err(|error| EngineError::Io(format!("{path}: {error}")))?;
                let s = e.session();
                let units = i128::from(frame) * i128::from(config.frame_duration) * i128::from(s.sample_rate.hz());
                let scale = i128::from(config.timescale);
                let position = (units + scale / 2).div_euclid(scale) - i128::from(s.timecode_start);
                at = i64::try_from(position)
                    .ok()
                    .filter(|&sample| (0..=crate::cmd::MAX_POSITION).contains(&sample))
                    .ok_or_else(|| crate::cmd::bad("file.import_video", "the embedded timecode is outside this project timeline"))?;
            }
            movie.info().clone()
        }
        Err(verr) if import_audio && !require_picture && !movie_timecode && destination.is_none() => match import_movie_audio(e, at) {
            Ok(audio) => {
                e.message(format!("{stem}: imported the audio; no picture ({verr})"));
                return Ok(json!({"audio": audio, "video": Value::Null, "video_error": verr.to_string()}));
            }
            Err(aerr) => return Err(EngineError::Io(format!("{path}: {verr}; no usable audio stream ({aerr})"))),
        },
        Err(verr) => return Err(EngineError::Io(format!("{path}: {verr}"))),
    };
    if crate::cmd::matches_picture_import_rate(e.session()) {
        let fps = info.frame_rate;
        if !fps.is_finite() || fps <= 0.0 {
            return Err(crate::cmd::bad("file.import_video", format!("{stem}: the movie does not report a usable picture rate")));
        }
        if let Some(expected) = crate::cmd::picture_import_rate(e.session())
            && (expected - fps).abs() > expected.max(fps) * 1e-9
        {
            return Err(crate::cmd::bad(
                "file.import_video",
                format!("{stem}: the picture rate is {fps:.6} fps, but this project expects {expected:.6} fps"),
            ));
        }
    }
    let len = movie_clip_length(info.duration, e.session().sample_rate);
    let range = Range::new(at, at.saturating_add(len));
    if (require_picture || movie_timecode) && range.end > crate::cmd::MAX_POSITION {
        return Err(crate::cmd::bad("file.import_video", "the picture extends past the timeline limit"));
    }
    if let Some(destination) = destination {
        let track = e.session().track(destination).ok_or_else(|| crate::cmd::bad("file.import_video", "no such destination track"))?;
        if track.kind != TrackKind::Video || track.playlist().is_none() {
            return Err(crate::cmd::bad("file.import_video", format!("`{}` is not a Video track with a playlist", track.name)));
        }
        if track.clips().iter().any(|clip| clip.range().overlaps(&range)) {
            return Err(crate::cmd::bad("file.import_video", format!("`{}` already has video at this position", track.name)));
        }
    }
    let audio = import_audio.then(|| {
        if craft_media::mxf::sniff(&bytes[..bytes.len().min(65_536 + 16)]) {
            import::import_mxf_movie_audio(e, &audio_name, &bytes, at)
        } else {
            import_movie_audio(e, at)
        }
    });
    let abs = std::fs::canonicalize(path).map_or_else(|_| path.to_string(), |p| p.to_string_lossy().into_owned());
    let s = e.session_mut();
    crate::cmd::establish_picture_import_rate(s, info.frame_rate);
    let vid = SourceId(s.alloc());
    s.videos.push(soundcraft_model::VideoSource {
        id: vid,
        name: Path::new(path).file_name().and_then(OsStr::to_str).unwrap_or("movie").to_string(),
        path: abs,
        width: info.width,
        height: info.height,
        frame_rate: info.frame_rate,
        duration: info.duration,
        codec: info.codec.clone(),
        offline: None,
    });
    // An automatic batch needs room on one lane for its entire sequence. A single import can
    // still reuse the first picture lane whenever its own interval is clear.
    let track = destination.unwrap_or_else(|| {
        let existing = if require_picture {
            s.tracks.iter().find(|track| track.kind == TrackKind::Video && track.playlist().is_some() && track.clips().is_empty())
        } else {
            s.tracks
                .iter()
                .find(|track| track.kind == TrackKind::Video)
                .filter(|track| !track.clips().iter().any(|clip| clip.range().overlaps(&range)))
        };
        if let Some(track) = existing {
            return track.id;
        }
        let id = s.add_track(TrackKind::Video, ChannelFormat::Mono, Some(&stem));
        if let Some(i) = s.track_index(id) {
            let track = s.tracks.remove(i);
            s.tracks.insert(0, track);
        }
        id
    });
    let cid = s.new_clip_id();
    crate::edit::place_clip(s, track, Clip::video(cid, stem.clone(), vid, 0, at, len));
    if !info.decodable {
        e.message(format!("{stem}: {} pictures cannot be shown yet; the Video track shows the clip only", info.codec_detail));
    }
    let audio_error = audio.as_ref().and_then(|audio| audio.as_ref().err());
    if let Some(err) = audio_error {
        e.message(format!("{stem}: no usable audio stream ({err})"));
    }
    Ok(json!({
        "video": {"track": track, "clip": cid, "source": vid, "start": at, "length": len, "info": info},
        "audio": audio.as_ref().and_then(|audio| audio.as_ref().ok()),
        "audio_error": audio_error.map(ToString::to_string),
    }))
}

/// A bounce of the main mix, or of one bus, over a range, written to its file block by block so no
/// bounce has to fit in memory, and rendered a slice at a time ([`Bounce::step`]) so a UI can show
/// progress. The file appears at its path only once complete; a bounce that fails, or is dropped
/// unfinished, leaves any older file there alone.
pub struct Bounce {
    realtime: Option<RealtimeBounce>,
    session: Arc<Session>,
    span: BounceSpan,
    leading_silence: Samples,
    bus: Option<BusId>,
    fold_from: Option<ChannelFormat>,
    sum_mono: bool,
    normalize: bool,
    /// Measuring the peak to normalize to, the first of two passes.
    measuring: bool,
    render: BounceRender,
    packed: Option<PackedLayout>,
    block: Vec<Vec<f32>>,
    done: usize,
    gain: f32,
    peak: f32,
    output_rate: SampleRate,
    integer: bool,
    resample: Option<soundcraft_dsp::offline::StreamingResample>,
    master: BounceSink,
    split_right: Option<BounceSink>,
    companion: Option<CompanionMp3>,
}

struct RealtimeBounce {
    deadline: web_time::Instant,
    trailing: Samples,
    graph_done: bool,
}

impl RealtimeBounce {
    fn wait(&self) -> std::time::Duration {
        self.deadline.saturating_duration_since(web_time::Instant::now())
    }

    fn advance(&mut self, frames: usize, rate: SampleRate, started: web_time::Instant) {
        let period = std::time::Duration::from_secs_f64(frames as f64 / rate.as_f64());
        // A briefly late UI tick can keep the sample clock. After a long stall, reschedule
        // instead of flooding the playback-mode graph with a burst of missed callbacks.
        if started.saturating_duration_since(self.deadline) > period {
            self.deadline = started;
        }
        self.deadline += period;
    }
}

enum BounceRoute {
    Single { bus: Option<BusId>, fold: BounceFoldDown },
    Packed(PackedLayout),
}

enum BounceRender {
    Single(Box<soundcraft_mix::RangeRender>),
    Packed(bounce_stems::PackedRenderer),
}

impl BounceRender {
    fn new(session: &Session, bus: Option<BusId>, span: BounceSpan, packed: Option<&PackedLayout>, realtime: bool) -> Self {
        match packed {
            Some(packed) => Self::Packed(packed.renderer(session, span)),
            None => {
                let range = if realtime {
                    soundcraft_mix::RangeRender::new_realtime(session, bus, span.audio, BOUNCE_BLOCK_FRAMES)
                } else {
                    soundcraft_mix::RangeRender::new(session, bus, span.audio, BOUNCE_BLOCK_FRAMES)
                };
                Self::Single(Box::new(range))
            }
        }
    }
}

/// The Broadcast Wave stamp of timeline position `at`: the session's timecode start plus `at`, in
/// samples since midnight (`bext` TimeReference; 0 before midnight).
fn time_stamp(s: &Session, at: Samples, output_rate: SampleRate) -> craft_audio::BwfInfo {
    let offset = u128::from(u64::try_from(s.timecode_start.saturating_add(at)).unwrap_or(0));
    let from = u128::from(s.sample_rate.hz());
    let stamp = (offset * u128::from(output_rate.hz()) + from / 2) / from;
    craft_audio::BwfInfo::default().with_time_reference(u64::try_from(stamp).unwrap_or(u64::MAX))
}

/// A finished bounce: the size of its file and its levels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounced {
    pub bytes: u64,
    pub peak_db: f32,
    pub lufs: f32,
    pub true_peak_db: f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BounceFoldDown {
    None,
    Stereo,
    Mono,
}

pub(crate) struct BounceOutput<'a> {
    pub options: &'a EncodeOptions,
    pub sample_rate: SampleRate,
    pub companion_mp3: bool,
    pub realtime: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct BounceSpan {
    pub audio: Range,
    pub delivery: Range,
}

impl BounceSpan {
    pub fn new(audio: Range, session: &Session, pad_to_frame: bool) -> Self {
        let mut delivery = audio;
        if pad_to_frame && !audio.is_empty() {
            let origin = session.timecode_start;
            let rate = session.frame_rate;
            let sample_rate = session.sample_rate;
            let first = rate.frames_at(audio.start.saturating_add(origin), sample_rate);
            let last = rate.frames_at((audio.end - 1).saturating_add(origin), sample_rate);
            let start = rate.samples_at_frame(first, sample_rate).saturating_sub(origin);
            let end = rate.samples_at_frame(last.saturating_add(1), sample_rate).saturating_sub(origin);
            delivery = Range::new(start.min(audio.start), end.max(audio.end));
        }
        Self { audio, delivery }
    }

    pub(crate) fn leading(self) -> Samples {
        self.audio.start.saturating_sub(self.delivery.start)
    }

    pub(crate) fn trailing(self) -> Samples {
        self.delivery.end.saturating_sub(self.audio.end)
    }
}

impl Bounce {
    /// Starts a bounce of `s`'s main mix, or of `bus`, over `r` to `path`: every channel (SMPTE/WAV
    /// order, with the WAV speaker mask of its format), or an ITU stereo fold-down when
    /// `fold_stereo`, peak-normalized to -0.1 dBFS when `normalize` (which renders twice).
    pub fn new(
        s: Arc<Session>,
        path: &Path,
        r: Range,
        opts: &EncodeOptions,
        bus: Option<BusId>,
        normalize: bool,
        fold_stereo: bool,
    ) -> Result<Bounce> {
        let fold = if fold_stereo { BounceFoldDown::Stereo } else { BounceFoldDown::None };
        let span = BounceSpan::new(r, &s, false);
        let output = BounceOutput { options: opts, sample_rate: s.sample_rate, companion_mp3: false, realtime: false };
        Self::new_with_fold(s, path, span, output, bus, normalize, fold)
    }

    pub(crate) fn new_with_fold(
        s: Arc<Session>,
        path: &Path,
        span: BounceSpan,
        output: BounceOutput<'_>,
        bus: Option<BusId>,
        normalize: bool,
        fold: BounceFoldDown,
    ) -> Result<Bounce> {
        Self::open(s, path, span, output, normalize, BounceRoute::Single { bus, fold }, false)
    }

    /// Starts a stereo fold-down written as two mono files: `<stem> L.<ext>` and `<stem> R.<ext>`.
    pub(crate) fn new_split_mono(
        s: Arc<Session>,
        path: &Path,
        span: BounceSpan,
        output: BounceOutput<'_>,
        bus: Option<BusId>,
        normalize: bool,
    ) -> Result<Bounce> {
        Self::open(s, path, span, output, normalize, BounceRoute::Single { bus, fold: BounceFoldDown::Stereo }, true)
    }

    pub(crate) fn new_packed(
        s: Arc<Session>,
        path: &Path,
        span: BounceSpan,
        output: BounceOutput<'_>,
        normalize: bool,
        layout: PackedLayout,
    ) -> Result<Bounce> {
        Self::open(s, path, span, output, normalize, BounceRoute::Packed(layout), false)
    }

    fn open(
        s: Arc<Session>,
        path: &Path,
        span: BounceSpan,
        output: BounceOutput<'_>,
        normalize: bool,
        route: BounceRoute,
        split_mono: bool,
    ) -> Result<Bounce> {
        let (bus, fold, packed) = match route {
            BounceRoute::Single { bus, fold } => (bus, if split_mono { BounceFoldDown::Stereo } else { fold }, None),
            BounceRoute::Packed(layout) => (None, BounceFoldDown::None, Some(layout)),
        };
        if output.realtime && (cfg!(target_arch = "wasm32") || normalize || packed.is_some()) {
            return Err(EngineError::BadParams(
                "file.bounce_mix".into(),
                "real-time bounce requires a desktop single-pass render without packed stems".into(),
            ));
        }
        if split_mono && (packed.is_some() || output.companion_mp3) {
            return Err(EngineError::BadParams("file.bounce_mix".into(), "split mono cannot be packed or carry a companion MP3".into()));
        }
        if !s.sample_rate.is_supported() || !output.sample_rate.is_supported() {
            return Err(EngineError::BadParams("file.bounce_mix".into(), "the session and output sample rates must be supported".into()));
        }
        if span.delivery.len() > s.sample_rate.samples(MAX_BOUNCE_SECS) {
            return Err(EngineError::BadParams("file.bounce_mix".into(), "bounces are limited to 4 hours".into()));
        }
        let (fmt, channels, fold_from, sum_mono) = bounce_layout(&s, bus, fold);
        let channels = packed.as_ref().map_or(channels, |layout| usize::from(layout.channels));
        // A WAV bounce says where it starts on the session's timecode, as other DAWs' bounces do,
        // so post and broadcast tools can place it (only WAV has a `bext` chunk to say it in).
        let mut opts = output.options.clone();
        let output_rate = output.sample_rate;
        let from = s.sample_rate.hz();
        let to = output_rate.hz();
        let output_frames = soundcraft_dsp::offline::resampled_frames(span.delivery.len() as u64, from, to);
        let stamp = opts.bwf.get_or_insert_with(|| time_stamp(&s, span.delivery.start, output_rate));
        if let Some(layout) = &packed {
            stamp.description.clone_from(&layout.description);
            stamp.originator = "SoundCraft".into();
        }
        // The speakers of the format's channels (none for Ambisonics), for the WAV speaker mask.
        let wide = u16::try_from(channels).unwrap_or(u16::MAX);
        let mask = if packed.is_some() { 0 } else { fmt.channel_mask() };
        let opts = &opts.with_layout(craft_audio::ChannelLayout::from_mask_and_channels(mask, wide));
        let (master_path, right_path) = if split_mono {
            if channels != 2 {
                return Err(EngineError::BadParams("file.bounce_mix".into(), "split mono needs a stereo mix".into()));
            }
            split_mono_paths(path, &opts)
        } else {
            (path.to_path_buf(), None)
        };
        let mono_opts;
        let mono_layout = if split_mono {
            mono_opts = opts.clone().with_layout(craft_audio::ChannelLayout::from_mask_and_channels(0, 1));
            &mono_opts
        } else {
            opts
        };
        let mut master = BounceSink::open(&master_path, mono_layout, to, if split_mono { 1 } else { wide }, output_frames);
        let mut split_right = match right_path {
            Some(path) => Some(BounceSink::open(&path, mono_layout, to, 1, output_frames)),
            None => None,
        };
        let companion = output.companion_mp3.then(|| CompanionMp3::open(path, fmt, channels, to, output_frames));
        if companion.is_none() && split_right.is_none() {
            master.require_open()?;
        } else if companion.is_none() {
            master.require_open()?;
            if let Some(right) = &mut split_right {
                right.require_open()?;
            }
        }
        let render = BounceRender::new(&s, bus, span, packed.as_ref(), output.realtime);
        let resample = soundcraft_dsp::offline::StreamingResample::new(from, to, channels);
        Ok(Bounce {
            realtime: output.realtime.then(|| RealtimeBounce { deadline: web_time::Instant::now(), trailing: span.trailing(), graph_done: false }),
            session: s,
            span,
            leading_silence: span.leading(),
            bus,
            fold_from,
            sum_mono,
            normalize,
            measuring: normalize,
            render,
            packed,
            block: vec![Vec::new(); channels],
            done: 0,
            gain: 1.0,
            peak: 0.0,
            output_rate,
            integer: opts.bit_depth != craft_audio::BitDepth::Float32,
            resample,
            master,
            split_right,
            companion,
        })
    }

    pub fn path(&self) -> &Path {
        &self.master.path
    }

    pub fn range(&self) -> Range {
        self.span.delivery
    }

    pub fn output_sample_rate(&self) -> SampleRate {
        self.output_rate
    }

    pub fn output_frames(&self) -> u64 {
        self.master.frames
    }

    pub fn has_companion(&self) -> bool {
        self.companion.is_some()
    }

    pub fn source_bus(&self) -> Option<BusId> {
        self.bus
    }

    pub fn source_name(&self) -> &str {
        if self.packed.is_some() {
            return "Packed stems";
        }
        self.bus.and_then(|id| self.session.bus(id)).map_or("Main Mix", |bus| bus.name.as_str())
    }

    pub fn is_split_mono(&self) -> bool {
        self.split_right.is_some()
    }

    pub fn split_right_path(&self) -> Option<&Path> {
        self.split_right.as_ref().map(|sink| sink.path.as_path())
    }

    pub(crate) fn span(&self) -> BounceSpan {
        self.span
    }

    /// Until the next playback-rate block may be processed, or zero for an offline render.
    pub fn wait_for_block(&self) -> std::time::Duration {
        self.realtime.as_ref().map_or(std::time::Duration::ZERO, RealtimeBounce::wait)
    }

    /// How far along the bounce is, from 0 to 1.
    pub fn progress(&self) -> f32 {
        if let Some(clock) = &self.realtime {
            let delivered = self.done as i64 + self.span.leading() - self.leading_silence + self.span.trailing() - clock.trailing;
            return (delivered as f64 / self.span.delivery.len().max(1) as f64).min(1.0) as f32;
        }
        let pass = (self.done as f64 / self.span.audio.len().max(1) as f64).min(1.0) as f32;
        match (self.normalize, self.measuring) {
            (false, _) => pass,
            (true, true) => pass / 2.0,
            (true, false) => 0.5 + pass / 2.0,
        }
    }

    /// Renders offline blocks until `more` returns false, or a single clocked block when due.
    /// Returns the finished bounce once its file is complete.
    pub fn step(&mut self, more: impl FnMut() -> bool) -> Result<Option<Bounced>> {
        self.step_delivery(more).map(|delivery| delivery.master.result).transpose()
    }

    /// Render a bounded slice and return independently committed file results at completion.
    pub fn step_delivery(&mut self, mut more: impl FnMut() -> bool) -> Option<BounceDelivery> {
        if self.realtime.is_some() {
            return self.step_realtime();
        }
        loop {
            if self.master.failed() && self.companion.as_ref().is_none_or(|companion| companion.sink.failed()) {
                return Some(self.finish());
            }
            if (!self.measuring || self.resample.is_some()) && self.leading_silence > 0 {
                let leading = std::mem::take(&mut self.leading_silence);
                self.write_silence(leading);
            }
            match self.next_block() {
                Ok(Some(n)) => {
                    self.done += n;
                    self.write_block(n);
                }
                Ok(None) if self.measuring => {
                    if self.resample.is_some() {
                        self.finish_pass();
                        if let Some(resample) = &mut self.resample {
                            resample.reset();
                        }
                        self.leading_silence = self.span.leading();
                    }
                    self.gain = if self.peak > 0.0 { soundcraft_dsp::db_to_gain(-0.1) / self.peak } else { 1.0 };
                    self.peak = 0.0;
                    self.done = 0;
                    self.measuring = false;
                    self.render = BounceRender::new(&self.session, self.bus, self.span, self.packed.as_ref(), false);
                }
                Ok(None) => return Some(self.finish()),
                Err(error) => {
                    self.master.abort(error);
                    return Some(self.finish());
                }
            }
            if !more() {
                return None;
            }
        }
    }

    fn step_realtime(&mut self) -> Option<BounceDelivery> {
        if self.master.failed() && self.companion.as_ref().is_none_or(|companion| companion.sink.failed()) {
            return Some(self.finish());
        }
        let clock = self.realtime.as_mut()?;
        if !clock.wait().is_zero() {
            return None;
        }
        let started = web_time::Instant::now();
        let mut silence = 0;
        let graph_before = match &self.render {
            BounceRender::Single(graph) => graph.processed_frames(),
            BounceRender::Packed(_) => return Some(self.finish()),
        };
        if self.leading_silence > 0 {
            silence = self.leading_silence.min(BOUNCE_BLOCK_FRAMES as Samples);
            self.leading_silence -= silence;
        } else if clock.graph_done && clock.trailing > 0 {
            silence = clock.trailing.min(BOUNCE_BLOCK_FRAMES as Samples);
            clock.trailing -= silence;
        } else if clock.graph_done {
            return Some(self.finish());
        }
        let paced = if silence > 0 {
            self.write_silence(silence);
            silence as usize
        } else {
            match self.next_block() {
                Ok(Some(n)) => {
                    self.done += n;
                    self.write_block(n);
                    match &self.render {
                        BounceRender::Single(graph) => graph.processed_frames().saturating_sub(graph_before),
                        BounceRender::Packed(_) => 0,
                    }
                }
                Ok(None) => {
                    let clock = self.realtime.as_mut()?;
                    clock.graph_done = true;
                    return if clock.trailing == 0 { Some(self.finish()) } else { None };
                }
                Err(error) => {
                    self.master.abort(error);
                    return Some(self.finish());
                }
            }
        };
        self.realtime.as_mut()?.advance(paced, self.session.sample_rate, started);
        None
    }

    fn next_block(&mut self) -> Result<Option<usize>> {
        let gain = if self.resample.is_some() { 1.0 } else { self.gain };
        match &mut self.render {
            BounceRender::Single(render) => Ok(render.next_block(&self.session).map(|(chunk, frames)| {
                fill(&mut self.block, chunk, frames, self.fold_from, self.sum_mono, gain);
                frames
            })),
            BounceRender::Packed(render) => render.next(&self.session, &mut self.block, gain),
        }
    }

    fn write_block(&mut self, frames: usize) {
        if let Some(resample) = &mut self.resample {
            let output = resample.push(&self.block, frames);
            self.write_converted(output);
        } else if self.measuring {
            self.peak = self.peak.max(soundcraft_dsp::offline::peak(&self.block));
        } else if let Some(right) = &mut self.split_right {
            write_split_sinks(&mut self.master, right, &mut self.block, frames, self.integer);
        } else {
            write_sinks(&mut self.master, self.companion.as_mut(), &mut self.block, frames, self.integer);
        }
    }

    fn write_converted(&mut self, mut block: Vec<Vec<f32>>) {
        let frames = block.first().map_or(0, Vec::len);
        if frames == 0 {
            return;
        }
        if self.gain != 1.0 {
            block.iter_mut().flatten().for_each(|sample| *sample *= self.gain);
        }
        if self.measuring {
            self.peak = self.peak.max(soundcraft_dsp::offline::peak(&block));
        } else if let Some(right) = &mut self.split_right {
            write_split_sinks(&mut self.master, right, &mut block, frames, self.integer);
        } else {
            write_sinks(&mut self.master, self.companion.as_mut(), &mut block, frames, self.integer);
        }
    }

    fn write_silence(&mut self, mut frames: Samples) {
        while frames > 0 {
            let n = frames.min(BOUNCE_BLOCK_FRAMES as Samples) as usize;
            for channel in &mut self.block {
                channel.clear();
                channel.resize(n, 0.0);
            }
            self.write_block(n);
            frames -= n as Samples;
        }
    }

    /// Renders the whole bounce (see [`Bounce::step`]).
    pub fn run(mut self) -> Result<Bounced> {
        loop {
            if let Some(done) = self.step(|| true)? {
                return Ok(done);
            }
            self.wait_for_realtime_block();
        }
    }

    pub fn run_delivery(mut self) -> BounceDelivery {
        loop {
            if let Some(delivery) = self.step_delivery(|| true) {
                return delivery;
            }
            self.wait_for_realtime_block();
        }
    }

    pub(crate) fn wait_for_realtime_block(&self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let delay = self.wait_for_block();
            if !delay.is_zero() {
                std::thread::sleep(delay);
            }
        }
    }

    fn finish(&mut self) -> BounceDelivery {
        if !self.master.failed() || self.companion.as_ref().is_some_and(|companion| !companion.sink.failed()) {
            self.finish_pass();
        }
        BounceDelivery {
            master: self.master.finish(),
            split: self.split_right.as_mut().map(BounceSink::finish),
            companion: self.companion.as_mut().map(CompanionMp3::finish),
        }
    }

    fn finish_pass(&mut self) {
        if self.realtime.is_none() {
            self.write_silence(self.span.trailing());
        }
        if let Some(resample) = &mut self.resample {
            let output = resample.finish();
            self.write_converted(output);
        }
    }
}

fn split_mono_paths(path: &Path, opts: &craft_audio::EncodeOptions) -> (PathBuf, Option<PathBuf>) {
    let extension = path.extension().and_then(std::ffi::OsStr::to_str).unwrap_or(opts.format.extension());
    let stem = path.file_stem().and_then(std::ffi::OsStr::to_str).unwrap_or("bounce");
    let left = path.with_file_name(format!("{stem} L.{extension}"));
    let right = path.with_file_name(format!("{stem} R.{extension}"));
    (left, Some(right))
}

fn write_split_sinks(master: &mut BounceSink, right: &mut BounceSink, block: &mut [Vec<f32>], frames: usize, integer: bool) {
    for sample in block.iter_mut().flat_map(|channel| channel.iter_mut().take(frames)) {
        *sample = if sample.is_nan() {
            0.0
        } else if integer || sample.is_infinite() {
            sample.clamp(-1.0, 1.0)
        } else {
            *sample
        };
    }
    let left = [block.first().cloned().unwrap_or_default()];
    let right_channel = [block.get(1).cloned().unwrap_or_else(|| vec![0.0; frames])];
    master.write(&left, frames);
    right.write(&right_channel, frames);
}

fn write_sinks(master: &mut BounceSink, companion: Option<&mut CompanionMp3>, block: &mut [Vec<f32>], frames: usize, integer: bool) {
    if let Some(companion) = companion {
        companion.write(block, frames);
    }
    // Meter the master encoder's input after applying its sample limits. Float audio retains finite headroom.
    for sample in block.iter_mut().flat_map(|channel| channel.iter_mut().take(frames)) {
        *sample = if sample.is_nan() {
            0.0
        } else if integer || sample.is_infinite() {
            sample.clamp(-1.0, 1.0)
        } else {
            *sample
        };
    }
    master.write(block, frames);
}

/// Where a bounce is written: its part file, or memory in the browser, which has no file system.
enum Out {
    File(std::io::BufWriter<std::fs::File>),
    Memory(std::io::Cursor<Vec<u8>>),
}

struct MoviePart(PathBuf);

impl Drop for MoviePart {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl Out {
    fn create(part: &Path) -> std::io::Result<Out> {
        if cfg!(target_arch = "wasm32") {
            return Ok(Out::Memory(std::io::Cursor::new(Vec::new())));
        }
        Ok(Out::File(std::io::BufWriter::with_capacity(1 << 20, create_new(part)?)))
    }

    fn create_exclusive(part: &Path) -> Result<Self> {
        crate::file_access::check_write(part).map_err(EngineError::Io)?;
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(part)
            .map_err(|error| EngineError::Io(format!("{}: {error}", part.display())))?;
        Ok(Self::File(std::io::BufWriter::with_capacity(1 << 20, file)))
    }

    /// Puts the finished file at `path` and returns its size: the part file is synced and renamed
    /// over it; in the browser the bytes are delivered ([`write_file`]).
    fn complete(self, part: &Path, path: &Path) -> Result<u64> {
        match self {
            Out::File(out) => {
                let mut len = 0;
                let synced = out.into_inner().map_err(std::io::IntoInnerError::into_error).and_then(|f| {
                    f.sync_all()?;
                    len = f.metadata()?.len();
                    Ok(())
                });
                replace_with(part, path, synced).map(|()| len)
            }
            Out::Memory(m) => {
                let bytes = m.into_inner();
                write_file(&path.to_string_lossy(), &bytes)?;
                Ok(bytes.len() as u64)
            }
        }
    }

    fn complete_new(self, part: &Path, path: &Path) -> Result<u64> {
        let Self::File(out) = self else { return self.complete(part, path) };
        crate::file_access::check_write(part).map_err(EngineError::Io)?;
        crate::file_access::check_write(path).map_err(EngineError::Io)?;
        let result = (|| {
            let file = out.into_inner().map_err(std::io::IntoInnerError::into_error)?;
            file.sync_all()?;
            let bytes = file.metadata()?.len();
            // Publish the complete staged file atomically without replacing a competing delivery.
            std::fs::hard_link(part, path)?;
            Ok::<_, std::io::Error>(bytes)
        })();
        result.map_err(|err| EngineError::Io(format!("{}: {err}", path.display())))
    }
}

impl std::io::Write for Out {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Out::File(f) => f.write(buf),
            Out::Memory(m) => {
                // A long bounce may not fit in the browser's memory: fail instead of aborting.
                let end = usize::try_from(m.position()).unwrap_or(usize::MAX).saturating_add(buf.len());
                let v = m.get_mut();
                v.try_reserve(end.saturating_sub(v.len())).map_err(|_| std::io::ErrorKind::OutOfMemory)?;
                m.write(buf)
            }
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Out::File(f) => f.flush(),
            Out::Memory(_) => Ok(()),
        }
    }
}

impl std::io::Seek for Out {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        match self {
            Out::File(f) => f.seek(pos),
            Out::Memory(m) => m.seek(pos),
        }
    }
}

const MAX_BOUNCE_SECS: f64 = 4.0 * 3600.0;
const BOUNCE_BLOCK_FRAMES: usize = 1024;

/// The output layout, the source layout if stereo folding is needed, and whether to sum L/R.
fn bounce_layout(s: &Session, bus: Option<BusId>, fold: BounceFoldDown) -> (ChannelFormat, usize, Option<ChannelFormat>, bool) {
    let nch = soundcraft_mix::source_channels(s, bus);
    let fmt = match bus {
        Some(id) => s.bus(id).map_or(ChannelFormat::Stereo, |b| b.format),
        None if nch <= 2 => ChannelFormat::Stereo,
        None => s.main_format(),
    };
    let fold_from = (fold != BounceFoldDown::None && nch > 2).then_some(fmt);
    match fold {
        BounceFoldDown::Mono => (ChannelFormat::Mono, 1, fold_from, nch > 1),
        BounceFoldDown::Stereo if fold_from.is_some() => (ChannelFormat::Stereo, 2, fold_from, false),
        _ => (fmt, nch, None, false),
    }
}

/// The first `n` frames of `chunk`, folded as requested and scaled by `gain`.
fn fill(block: &mut Vec<Vec<f32>>, chunk: &[Vec<f32>], n: usize, fold_from: Option<ChannelFormat>, sum_mono: bool, gain: f32) {
    let folded = fold_from.map(|from| soundcraft_mix::fold_down_stereo(from, chunk));
    let src = folded.as_deref().unwrap_or(chunk);
    if sum_mono && let [left, right] = src {
        block.resize_with(1, Vec::new);
        block[0].clear();
        block[0].extend(left.iter().zip(right).take(n).map(|(l, r)| (l * 0.5 + r * 0.5) * gain));
        return;
    }
    block.resize_with(src.len(), Vec::new);
    for (d, c) in block.iter_mut().zip(src) {
        d.clear();
        d.extend(c.iter().take(n).map(|v| v * gain));
    }
}

/// Bounce one file per audio/instrument track (each soloed, so its sends and auxes are included)
/// into `dir`. Returns the written paths.
pub fn bounce_stems(e: &Engine, dir: &str, r: Range, opts: &EncodeOptions) -> Result<Vec<String>> {
    bounce_stems_with(e, dir, r, opts, false)
}

/// [`bounce_stems`] in the main format, or folded down to stereo when `fold_stereo`.
pub fn bounce_stems_with(e: &Engine, dir: &str, r: Range, opts: &EncodeOptions, fold_stereo: bool) -> Result<Vec<String>> {
    let s = e.session();
    if r.len() > s.sample_rate.samples(MAX_BOUNCE_SECS) {
        return Err(EngineError::BadParams("file.bounce_stems".into(), "bounces are limited to 4 hours".into()));
    }
    make_dir(dir)?;
    let ext = opts.format.extension();
    let mut out = Vec::new();
    let stems: Vec<(TrackId, String)> = s
        .tracks
        .iter()
        .filter(|t| matches!(t.kind, TrackKind::Audio | TrackKind::Instrument | TrackKind::Midi) && !t.inactive && !t.mixer.mute)
        .map(|t| (t.id, t.name.clone()))
        .collect();
    for (id, name) in stems {
        let mut solo = s.clone();
        for t in &mut solo.tracks {
            t.mixer.solo = t.id == id;
        }
        let path = Path::new(dir).join(format!("{} - {}.{ext}", sanitize_name(&s.name), sanitize_name(&name)));
        Bounce::new(Arc::new(solo), &path, r, opts, None, false, fold_stereo)?.run()?;
        out.push(path.to_string_lossy().into_owned());
    }
    Ok(out)
}

impl From<StripNames> for soundcraft_model::AutoName {
    fn from(n: StripNames) -> Self {
        Self { name: n.name, number: n.number, zeros: n.zeros, suffix: n.suffix, id: 0 }
    }
}

/// Write each clip as a WAV file named after it into `dir` (in the browser, delivered by name
/// through [`write_file`]). Returns how many were written.
pub fn export_clips(e: &Engine, ids: &[soundcraft_model::ClipId], dir: &str) -> Result<usize> {
    export_clips_with(e, ids, dir, &EncodeOptions::default(), e.session().sample_rate.hz())
}

pub(crate) fn export_clips_with(e: &Engine, ids: &[soundcraft_model::ClipId], dir: &str, options: &EncodeOptions, rate: u32) -> Result<usize> {
    let s = e.session();
    let from = s.sample_rate.hz();
    let extension = options.format.extension();
    make_dir(dir)?;
    let mut names = ClipNames::default();
    for id in ids {
        let Some((t, c)) = s.find_clip(*id) else { continue };
        let rendered = soundcraft_mix::render_clips(s, t, c.range());
        let channels = if from == rate { rendered } else { soundcraft_dsp::offline::resample(&rendered, from, rate) };
        let buf = AudioBuffer { sample_rate: rate, channels };
        let bytes = craft_audio::encode(&buf, options).map_err(|err| EngineError::Io(format!("{}: {err}", c.name)))?;
        let stem = sanitize_name(&c.name);
        if cfg!(target_arch = "wasm32") {
            let path = clip_file(dir, &stem, extension, &mut names, Path::exists)?;
            write_file(&path.to_string_lossy(), &bytes)?;
            continue;
        }
        // The name is taken by creating the file, so whatever entry already has it (a link
        // to elsewhere included) is left alone rather than written through. An occupied name is
        // taken whatever it is (a link whose target is outside the write root too): it is only
        // looked at, never resolved, so the root check does not stop the search for a free name.
        // The folder itself was checked above.
        let (mut file, path) = loop {
            let path = clip_file(dir, &stem, extension, &mut names, |p| std::fs::symlink_metadata(p).is_ok())?;
            crate::file_access::check_write(&path).map_err(EngineError::Io)?;
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(f) => break (f, path),
                // taken since it was looked at: `names` has it now, so the next name is tried
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(EngineError::Io(format!("{}: {err}", path.display()))),
            }
        };
        std::io::Write::write_all(&mut file, &bytes).map_err(|err| EngineError::Io(format!("{}: {err}", path.display())))?;
    }
    Ok(names.taken.len())
}

/// The files an export has named so far, and for each name the suffix to try next, so a run of
/// same-named clips doesn't count up from 2 again for every clip.
#[derive(Default)]
struct ClipNames {
    taken: std::collections::HashSet<PathBuf>,
    next: std::collections::HashMap<String, u32>,
}

/// The first available file named for the clip and format in `dir`, considering `on_disk` and
/// names already reserved by this export. The browser has no disk to look at, so same-named
/// clips are kept apart by `names`.
fn clip_file(dir: &str, stem: &str, extension: &str, names: &mut ClipNames, on_disk: impl Fn(&Path) -> bool) -> Result<PathBuf> {
    let file = |k: u32| Path::new(dir).join(if k < 2 { format!("{stem}.{extension}") } else { format!("{stem}-{k}.{extension}") });
    let mut k = names.next.get(stem).copied().unwrap_or(1);
    let mut path = file(k);
    while on_disk(&path) || names.taken.contains(&path) {
        k = k.saturating_add(1);
        if k > 10_000 {
            return Err(EngineError::Io(format!("{dir}: too many files named {stem}")));
        }
        path = file(k);
    }
    names.next.insert(stem.to_owned(), k.saturating_add(1));
    names.taken.insert(path.clone());
    Ok(path)
}

/// Write `session` to `path`; returns the session with updated media paths, the number of audio
/// files written and the final path.
fn write_session(
    session: &Session,
    path: &str,
    overwrite: bool,
    keep_backups: usize,
    owner: Option<&session_writer::Writer>,
) -> Result<(Session, usize, PathBuf)> {
    let pictures = !overwrite && session.edit.flag(picture_copy::PORTABLE_PICTURE);
    write_session_files(session, path, SaveOptions { overwrite, pictures, keep_backups: Some(keep_backups), owner, ..Default::default() })
}

#[derive(Default)]
struct SaveOptions<'a> {
    owner: Option<&'a session_writer::Writer>,
    overwrite: bool,
    exclusive: bool,
    exclusive_file: bool,
    pictures: bool,
    complete_audio: bool,
    preserve_compatible: bool,
    preserve_folders: bool,
    rebuilt_audio: std::collections::BTreeSet<SourceId>,
    recovery_stems: std::collections::BTreeMap<SourceId, String>,
    keep_backups: Option<usize>,
    audio: Option<EncodeOptions>,
}

struct PendingAudio {
    stem: String,
    audio: Arc<SourceAudio>,
    format: craft_audio::EncodeFormat,
    compatible_source: Option<PathBuf>,
    bwf_time: Option<u64>,
    import_bwf: Option<craft_audio::BwfInfo>,
    precision: Option<CommitPrecision>,
    folder: PathBuf,
    sources: Vec<usize>,
}

/// Files created while saving a new or portable project. Failure removes only entries claimed
/// by this write, leaving all existing media untouched.
#[derive(Default)]
pub(crate) struct MediaWrites {
    dirs: Vec<PathBuf>,
    files: Vec<PathBuf>,
}

impl MediaWrites {
    fn mkdir(&mut self, dir: &Path, exclusive: bool) -> Result<()> {
        crate::file_access::check_write(dir).map_err(EngineError::Io)?;
        match std::fs::create_dir(dir) {
            Ok(()) => self.dirs.push(dir.to_owned()),
            Err(err)
                if !exclusive
                    && err.kind() == std::io::ErrorKind::AlreadyExists
                    && std::fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir()) => {}
            Err(err) => return Err(EngineError::Io(format!("{}: {err}", dir.display()))),
        }
        Ok(())
    }

    pub(crate) fn commit(mut self) {
        self.files.clear();
        self.dirs.clear();
    }
}

impl Drop for MediaWrites {
    fn drop(&mut self) {
        for file in &self.files {
            if crate::file_access::check_write(file).is_ok() {
                let _ = std::fs::remove_file(file);
            }
        }
        for dir in self.dirs.iter().rev() {
            if crate::file_access::check_write(dir).is_ok() {
                let _ = std::fs::remove_dir(dir);
            }
        }
    }
}

/// Publish the interchange file last. Failure removes newly created companions and leaves prior files intact.
pub(crate) fn write_linked_audio_export(
    path: &Path,
    data: &[u8],
    sources: Vec<crate::aaf::LinkedAudio>,
    manifest: Option<(PathBuf, Vec<u8>)>,
) -> Result<Vec<PathBuf>> {
    crate::file_access::check_write(path).map_err(EngineError::Io)?;
    if std::fs::symlink_metadata(path).is_ok() {
        return Err(EngineError::Io(format!("{} already exists; choose a new export file", path.display())));
    }
    let parent = path.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let opts = EncodeOptions::new(craft_audio::EncodeFormat::Wav).with_bit_depth(craft_audio::BitDepth::Int24);
    let mut created = MediaWrites::default();
    for (name, audio) in sources {
        let target = parent.join(&name);
        let bytes = craft_audio::encode(&audio.buffer, &opts).map_err(|error| EngineError::Io(format!("{name}: {error}")))?;
        write_new_session_file(&target, &bytes)?;
        created.files.push(target);
    }
    let published = created.files.clone();
    if let Some((path, bytes)) = manifest {
        write_new_session_file(&path, &bytes)?;
        created.files.push(path);
    }
    write_new_session_file(path, data)?;
    created.commit();
    Ok(published)
}

/// Commit all the new re-renders and their ADM master, removing this job's files on failure.
pub(crate) fn write_adm_delivery(path: &Path, wave: &[u8], renders: Vec<(PathBuf, Vec<u8>, usize)>) -> Result<()> {
    let mut created = MediaWrites::default();
    for (path, bytes, _) in renders {
        write_new_session_file(&path, &bytes)?;
        created.files.push(path);
    }
    write_new_session_file(path, wave)?;
    created.commit();
    Ok(())
}

/// A file can stay put for all the sources that name it, unless their audio differs.
fn divergent_source_paths(session: &Session) -> Vec<bool> {
    use std::collections::{HashMap, HashSet};
    let mut audio_by_path: HashMap<&str, HashSet<Option<*const SourceAudio>>> = HashMap::new();
    for source in &session.sources {
        audio_by_path.entry(&source.path).or_default().insert(session.pool.get(source.id).map(Arc::as_ptr));
    }
    session.sources.iter().map(|source| audio_by_path.get(source.path.as_str()).is_some_and(|audio| audio.len() > 1)).collect()
}

fn configure_converted_session(session: &mut Session, encoding: &EncodeOptions, pictures: bool) {
    native_source::clear(session);
    CommitPrecision::clear(session);
    import_depth::clear(session);
    session.bit_depth = match encoding.bit_depth {
        craft_audio::BitDepth::Int16 => soundcraft_model::BitDepthSetting::Int16,
        craft_audio::BitDepth::Float32 => soundcraft_model::BitDepthSetting::Float32,
        _ => soundcraft_model::BitDepthSetting::Int24,
    };
    session.edit.set_flag(picture_copy::PORTABLE_PICTURE, pictures && !session.videos.is_empty());
}

/// Prepare a configured bounce folder without following symlinks below the project root.
pub(crate) fn with_project_bounce_folder<T>(root: &Path, folder: &Path, start: impl FnOnce() -> Result<T>) -> Result<T> {
    let mut created = MediaWrites::default();
    let mut destination = root.to_path_buf();
    for segment in folder.components() {
        let std::path::Component::Normal(name) = segment else {
            return Err(EngineError::Io("The bounce folder must stay within the project".into()));
        };
        destination.push(name);
        created.mkdir(&destination, false)?;
    }
    let job = start()?;
    created.commit();
    Ok(job)
}

fn source_encode_format(source: &Source, requested: craft_audio::EncodeFormat, convert: bool) -> craft_audio::EncodeFormat {
    // A take stored as AIFF keeps that container when the project is saved at the session rate.
    if !convert && source.format == FileFormat::Aiff { craft_audio::EncodeFormat::Aiff } else { requested }
}

fn write_session_files(session: &Session, path: &str, options: SaveOptions<'_>) -> Result<(Session, usize, PathBuf)> {
    use craft_audio::EncodeFormat;
    use std::collections::HashMap;
    let p = session_file(path);
    // Before any audio is written: a session saved outside the write root changes nothing.
    crate::file_access::check_write(&p).map_err(EngineError::Io)?;
    let _writer = if cfg!(target_arch = "wasm32") { None } else { session_writer::for_save(&p, options.owner)? };
    let dir = p.parent().map(Path::to_path_buf).unwrap_or_default();
    let audio_dir = dir.join("Audio Files");
    let mut s = session.clone();
    if options.complete_audio
        && let Some(src) = s.sources.iter().find(|src| !s.pool.contains(src.id))
    {
        return Err(EngineError::Io(format!("{}: audio is offline", src.name)));
    }
    let mut media = MediaWrites::default();
    let folders = if options.preserve_folders { source_folders::plan(session) } else { Default::default() };
    let split_sources: HashMap<_, _> = s.sources.iter().filter_map(|src| split_source::channel_paths(&s, src).map(|paths| (src.id, paths))).collect();
    let native: HashMap<_, _> =
        s.sources.iter().filter_map(|src| native_source::digest(&s, src.id).map(|digest| (src.id, digest.to_owned()))).collect();
    let track_created = options.exclusive
        || options.pictures
        || options.complete_audio
        || options.preserve_compatible
        || !split_sources.is_empty()
        || !native.is_empty();
    let convert = options.audio.is_some();
    let encoding = options.audio.unwrap_or_else(|| EncodeOptions::new(EncodeFormat::Wav).with_bit_depth(craft_audio::BitDepth::Float32));
    if convert {
        configure_converted_session(&mut s, &encoding, options.pictures);
    }
    let from = s.folder.clone();
    let precision: HashMap<_, _> = s.sources.iter().filter_map(|src| CommitPrecision::get(&s, src.id).map(|depth| (src.id, depth))).collect();
    let import_depths: HashMap<_, _> =
        s.sources.iter().filter_map(|src| import_depth::get(session, src.id).map(|storage| (src.id, storage))).collect();
    let same_dir = from.as_deref().is_some_and(|f| same_path(f, &dir));
    let shared_paths = divergent_source_paths(&s);
    // Files for audio in this save: sources playing the same audio share one. The files still to
    // write (their stem, audio and the sources naming them) are written once the size is checked.
    let mut files = HashMap::new();
    let mut queued = HashMap::<_, usize>::new();
    let mut pending = Vec::<PendingAudio>::new();
    let mut pending_split = Vec::new();
    let mut pending_native = Vec::new();
    let mut split_links = Vec::new();
    let retain_links = !convert && !options.complete_audio && !options.preserve_compatible;
    let deferred = elastic_copy::sources(session);
    for (i, src) in s.sources.iter_mut().enumerate().filter(|(_, source)| !deferred.contains_key(&source.id)) {
        let folder = folders.get(&src.id).map(PathBuf::as_path).unwrap_or(Path::new(""));
        let recovery_stem = options.recovery_stems.get(&src.id).map(String::as_str);
        let stem = || recovery_stem.map_or_else(|| copy_stem(&src.name, options.preserve_folders), str::to_owned);
        let adm = adm_link::stored(session, src.id).is_some();
        let external = native.contains_key(&src.id) && native_source::is_external_link(session, src.id);
        if retain_links && (external || adm) {
            stored_path(&src.path, &p).map_err(|why| EngineError::Io(format!("{}: {why}", src.path)))?;
            continue;
        }
        if !convert && let Some(digest) = native.get(&src.id) {
            let from_doc = from.as_deref().unwrap_or(Path::new(".")).join("session.scraft");
            let file = stored_path(&src.path, &from_doc).map_err(|why| EngineError::Io(format!("{}: {why}", src.path)))?;
            let keep_offline = retain_links && !s.pool.contains(src.id);
            let reuse_managed = !external && !options.complete_audio && !src.unsaved;
            if let Some(path) = retained_native_link(&src.path, &file, &audio_dir, same_dir, keep_offline, reuse_managed)? {
                src.path = path;
                continue;
            }
            let extension =
                native_source::extension(src.format).ok_or_else(|| EngineError::Io(format!("{}: unsupported native file format", src.name)))?;
            let stem = stem();
            src.path = source_folders::audio_path(folder, &format!("{stem}_9999.{extension}"));
            src.unsaved = false;
            pending_native.push((i, file, stem, extension, digest, folder.to_owned()));
            continue;
        }
        if let Some(paths) = split_sources.get(&src.id) {
            let from_doc = from.as_deref().unwrap_or(Path::new(".")).join("session.scraft");
            let format = source_encode_format(src, encoding.format, convert);
            let reuse = same_dir && !options.complete_audio && !src.unsaved;
            let destination = SplitDestination { audio_dir: &audio_dir, folder, reuse, format, stem: stem() };
            let (paths, planned) = plan_split_source(src, &from_doc, destination, s.pool.get(src.id).cloned(), paths)?;
            pending_split.extend(planned);
            split_links.push((src.id, paths));
            continue;
        }
        if !same_dir
            && s.pool.get(src.id).is_none()
            && Path::new(&src.path).is_relative()
            && let Some(f) = &from
        {
            src.path = f.join(&src.path).to_string_lossy().into_owned();
        }
        let exists_rel = same_dir && !Path::new(&src.path).is_absolute() && file_found(dir.join(&src.path));
        let shared = shared_paths.get(i).copied().unwrap_or(false);
        if !adm && !options.complete_audio && exists_rel && !src.unsaved && !shared {
            continue;
        }
        let in_folder = Path::new(&src.path).strip_prefix(&audio_dir).ok().and_then(Path::to_str).map(str::to_string);
        if let Some(f) = in_folder.filter(|_| !adm && !options.complete_audio && !src.unsaved && file_found(&src.path)) {
            src.path = format!("Audio Files/{f}");
            continue;
        }
        let Some(audio) = s.pool.get(src.id) else {
            if adm {
                return Err(EngineError::Io(format!("Restore the original ADM master before collecting {}", src.name)));
            }
            continue;
        };
        let encode_format = source_encode_format(src, encoding.format, convert);
        let extension = encode_format.extension();
        let format = if encode_format == EncodeFormat::Aiff { FileFormat::Aiff } else { FileFormat::Wav };
        let bwf_time = (encode_format == EncodeFormat::Wav && import_bwf::marked(session, src.id)).then_some(src.time_reference);
        let imported = import_depths.get(&src.id);
        let import_bwf = if encode_format == EncodeFormat::Wav {
            imported.and_then(|storage| storage.bwf.clone()).map(|bwf| bwf.with_time_reference(src.time_reference))
        } else {
            None
        };
        let compatible_source = if options.preserve_compatible
            && bwf_time.is_none()
            && imported.is_none()
            && !convert
            && native_source::extension(src.format).is_some()
            && !options.rebuilt_audio.contains(&src.id)
        {
            let from_doc = from.as_deref().unwrap_or(Path::new(".")).join("session.scraft");
            stored_path(&src.path, &from_doc).ok().filter(|path| file_found(path.as_path()))
        } else {
            None
        };
        let precision = precision.get(&src.id).copied().or_else(|| imported.filter(|_| !convert).map(|storage| storage.depth));
        let key = (
            Arc::as_ptr(audio),
            encode_format,
            compatible_source.clone(),
            bwf_time,
            precision,
            import_bwf.as_ref().map(|_| src.id),
            folder,
            recovery_stem,
        );
        if let Some(path) = files.get(&key) {
            src.path.clone_from(path);
            src.unsaved = false;
            src.format = format;
            continue;
        }
        if let Some(item) = queued.get(&key).and_then(|&k| pending.get_mut(k)) {
            // As long as any name the file can get, so the size checked is an upper bound.
            src.path = source_folders::audio_path(folder, &format!("{}_9999.{extension}", item.stem));
            src.unsaved = false;
            src.format = format;
            item.sources.push(i);
            continue;
        }
        let mut stem = stem();
        if options.overwrite {
            // One file per source id so autosaves never collide or pile up.
            // (With only an automation write root, `file_found` cannot read an existing file, so each save
            // writes a new numbered file: reuse never reads a file the roots do not allow, which keeps a save
            // from revealing whether an unreadable file matches the audio.)
            stem = format!("{stem}_{}", src.id.0);
            if file_found(audio_dir.join(format!("{stem}.{extension}"))) {
                src.path = format!("Audio Files/{stem}.{extension}");
                src.unsaved = false;
                src.format = format;
                files.insert(key, src.path.clone());
                continue;
            }
        }
        src.path = source_folders::audio_path(folder, &format!("{stem}_9999.{extension}"));
        src.unsaved = false;
        src.format = format;
        queued.insert(key, pending.len());
        pending.push(PendingAudio {
            stem,
            audio: Arc::clone(audio),
            format: encode_format,
            compatible_source,
            bwf_time,
            import_bwf,
            precision,
            folder: folder.to_owned(),
            sources: vec![i],
        });
    }
    for (source, paths) in split_links {
        split_source::set_paths(&mut s, source, &paths)?;
    }
    // Reserve the exact metadata field length before the document-size check. Byte-preserving
    // copies fill in the original width once the bytes are read for writing.
    for item in &pending {
        let depth = item.precision.map_or(encoding.bit_depth, CommitPrecision::bit_depth);
        for &index in &item.sources {
            let source = s.sources[index].id;
            pcm_depth::set(&mut s, source, pcm_depth::for_encoding(depth));
        }
    }
    if !retain_links {
        for source in &session.sources {
            if adm_link::stored(session, source.id).is_some() && s.pool.contains(source.id) {
                adm_link::remove(&mut s, source.id);
            }
        }
    }
    let picture_links = picture_copy::copy_pictures(&mut s, &dir, options.pictures, options.exclusive, &mut media)?;
    s.folder = Some(dir.clone());
    if !options.overwrite
        && !options.exclusive
        && let Some(stem) = p.file_stem().and_then(OsStr::to_str)
    {
        s.name = stem.to_string();
    }
    // Before any audio is written: a session too large to open again is not saved (#892). With no
    // audio to write, the text checked is the text saved.
    let audio_pending = !(pending.is_empty() && pending_split.is_empty() && pending_native.is_empty());
    let checked = if !audio_pending {
        let label = p.display().to_string();
        let text = craft_scraft_format::write_session_named(&s, &label, session_limit()).map_err(|error| EngineError::Io(error.to_string()))?;
        Some(text)
    } else {
        let size = craft_scraft_format::session_json_len(&s).map_err(|error| EngineError::Io(error.to_string()))?;
        session_size(p.display(), size, true)?;
        None
    };
    let mut written = 0;
    if audio_pending {
        if track_created {
            make_dir(&dir)?;
            media.mkdir(&audio_dir, options.exclusive)?;
        } else {
            make_dir(&audio_dir)?;
        }
    }
    written += write_interleaved_audio(&mut s, &audio_dir, &encoding, track_created, &mut media, pending)?;
    for planned in pending_split {
        written += write_split_audio(&mut s, &audio_dir, &encoding, &mut media, planned)?;
    }
    for (i, file, stem, extension, digest, folder) in pending_native {
        let bytes = native_source::verified_bytes(&file, digest)?;
        let (path, new) = write_managed_audio(&audio_dir, &folder, &stem, extension, &bytes, true, &mut media)?;
        written += usize::from(new);
        s.sources[i].path = path;
        let source = session.sources[i].id;
        if native_source::is_external_link(session, source) {
            native_source::set_digest(&mut s, source, digest);
        }
    }
    if written > 0 {
        sync_dir(&audio_dir);
    }
    let publication = SessionPublication {
        exclusive: options.exclusive || options.exclusive_file,
        overwrite: options.overwrite,
        track_created,
        keep_backups: options.keep_backups.unwrap_or(DEFAULT_SESSION_BACKUP_LIMIT),
    };
    finish_session_file(&s, &p, &dir, checked, publication)?;
    for (video, link) in s.videos.iter_mut().zip(picture_links) {
        video.path = link;
        video.offline = None;
    }
    media.commit();
    Ok((s, written, p))
}

fn write_interleaved_audio(
    session: &mut Session,
    audio_dir: &Path,
    encoding: &EncodeOptions,
    tracked: bool,
    media: &mut MediaWrites,
    pending: Vec<PendingAudio>,
) -> Result<usize> {
    use craft_audio::EncodeFormat;

    let mut written = 0;
    for item in pending {
        let file_format = if item.format == EncodeFormat::Aiff { FileFormat::Aiff } else { FileFormat::Wav };
        let compatible = item.compatible_source.as_deref().and_then(|path| native_source::compatible_bytes(path, file_format, &item.audio.buffer));
        let bytes = if let Some(bytes) = compatible {
            bytes
        } else {
            let depth = item.precision.map_or(encoding.bit_depth, CommitPrecision::bit_depth);
            let mut opts = encoding.clone().with_format(item.format).with_bit_depth(depth);
            if let Some(bwf) = item.import_bwf {
                opts.bwf.get_or_insert(bwf);
            }
            if let Some(time_reference) = item.bwf_time {
                opts.bwf.get_or_insert_with(|| import_bwf::metadata(time_reference));
            }
            craft_audio::encode(&item.audio.buffer, &opts).map_err(|err| EngineError::Io(format!("{}: {err}", item.stem)))?
        };
        let (path, new) = write_managed_audio(audio_dir, &item.folder, &item.stem, item.format.extension(), &bytes, tracked, media)?;
        let depth = pcm_depth::read(&bytes, file_format);
        for i in item.sources {
            let source = &mut session.sources[i];
            source.path.clone_from(&path);
            let id = source.id;
            pcm_depth::set(session, id, depth);
        }
        written += usize::from(new);
    }
    Ok(written)
}

struct SessionPublication {
    exclusive: bool,
    overwrite: bool,
    track_created: bool,
    keep_backups: usize,
}

fn finish_session_file(session: &Session, path: &Path, dir: &Path, checked: Option<String>, publication: SessionPublication) -> Result<()> {
    let SessionPublication { exclusive, overwrite, track_created, keep_backups } = publication;
    let text = match checked {
        Some(text) => text,
        None => {
            let label = path.display().to_string();
            craft_scraft_format::write_session_named(session, &label, session_limit()).map_err(|error| EngineError::Io(error.to_string()))?
        }
    };
    make_dir(dir)?;
    if exclusive {
        write_new_session_file(path, text.as_bytes())?;
    } else {
        // Atomic-ish write: temp file then rename.
        let tmp = path.with_extension("scraft.tmp");
        if !overwrite && read_file(path).is_ok_and(|old| old != text.as_bytes()) {
            back_up(path, keep_backups);
        }
        if track_created {
            replace_with_owned_temp(path, text.as_bytes())?;
        } else {
            replace_file(&tmp, path, text.as_bytes())?;
        }
    }
    Ok(())
}

struct SplitDestination<'a> {
    audio_dir: &'a Path,
    folder: &'a Path,
    reuse: bool,
    format: craft_audio::EncodeFormat,
    stem: String,
}

struct SplitWrite {
    id: SourceId,
    names: Vec<String>,
    folder: PathBuf,
    audio: Arc<SourceAudio>,
    format: craft_audio::EncodeFormat,
}

fn plan_split_source(
    source: &mut Source,
    document: &Path,
    destination: SplitDestination<'_>,
    audio: Option<Arc<SourceAudio>>,
    paths: &[String],
) -> Result<(Vec<String>, Option<SplitWrite>)> {
    let SplitDestination { audio_dir, folder, reuse, format, stem } = destination;
    let files = split_source::resolve(paths, document)?;
    if reuse && let Some(retained) = files.iter().map(|file| managed_audio_path(file, audio_dir)).collect::<Option<Vec<_>>>() {
        source.path.clone_from(&retained[0]);
        return Ok((retained, None));
    }
    let Some(audio) = audio else {
        let resolved: Vec<_> = files.iter().map(|file| file.to_string_lossy().into_owned()).collect();
        source.path.clone_from(&resolved[0]);
        return Ok((resolved, None));
    };
    let channels = audio.buffer.channels.len();
    if channels != paths.len() {
        return Err(EngineError::Io(format!("{}: split take channel count changed", source.name)));
    }
    let extension = format.extension();
    let names = split_output_names(&stem, extension, channels);
    let placeholders: Vec<_> = names.iter().map(|name| source_folders::audio_path(folder, &format!("{name}_9999.{extension}"))).collect();
    source.path.clone_from(&placeholders[0]);
    source.unsaved = false;
    source.format = if format == craft_audio::EncodeFormat::Aiff { FileFormat::Aiff } else { FileFormat::Wav };
    Ok((placeholders, Some(SplitWrite { id: source.id, names, folder: folder.to_owned(), audio, format })))
}

fn write_split_audio(session: &mut Session, audio_dir: &Path, encoding: &EncodeOptions, media: &mut MediaWrites, write: SplitWrite) -> Result<usize> {
    let SplitWrite { id, names, folder, audio, format } = write;
    let opts = encoding.clone().with_format(format);
    let mut paths = Vec::with_capacity(names.len());
    let mut written = 0;
    for (stem, samples) in names.iter().zip(&audio.buffer.channels) {
        let mono = AudioBuffer { sample_rate: audio.buffer.sample_rate, channels: vec![samples.clone()] };
        let bytes = craft_audio::encode(&mono, &opts).map_err(|err| EngineError::Io(format!("{stem}: {err}")))?;
        let (path, new) = write_managed_audio(audio_dir, &folder, stem, format.extension(), &bytes, true, media)?;
        written += usize::from(new);
        paths.push(path);
    }
    if let Some(src) = session.sources.iter_mut().find(|src| src.id == id) {
        src.path.clone_from(&paths[0]);
    }
    split_source::set_paths(session, id, &paths)?;
    Ok(written)
}

fn copy_stem(name: &str, portable: bool) -> String {
    if portable { source_folders::portable_component(name) } else { sanitize_name(name) }
}

fn write_managed_audio(
    audio_dir: &Path,
    folder: &Path,
    stem: &str,
    extension: &str,
    bytes: &[u8],
    tracked: bool,
    media: &mut MediaWrites,
) -> Result<(String, bool)> {
    let dir = source_folders::make_subfolder(audio_dir, folder, media)?;
    let (name, new) = store_audio(&dir, stem, extension, bytes)?;
    if new && tracked {
        media.files.push(dir.join(&name));
    }
    if new && !folder.as_os_str().is_empty() {
        sync_dir(&dir);
    }
    Ok((source_folders::audio_path(folder, &name), new))
}

fn split_output_names(stem: &str, extension: &str, channels: usize) -> Vec<String> {
    let base = PathBuf::from(format!("{stem}.{extension}"));
    (0..channels)
        .map(|channel| {
            let file = soundcraft_model::recording::split_channel_path(&base, channel, channels);
            file.file_stem().and_then(OsStr::to_str).unwrap_or(stem).to_owned()
        })
        .collect()
}

fn retained_native_link(
    stored: &str,
    original: &Path,
    audio_dir: &Path,
    same_dir: bool,
    keep_offline: bool,
    reuse_managed: bool,
) -> Result<Option<String>> {
    // Retain an unresolved native link while the user repairs the session in stages.
    if keep_offline {
        let path = if same_dir { Some(stored) } else { original.to_str() };
        return path.map(|path| Some(path.to_owned())).ok_or_else(|| EngineError::Io("The audio path must be valid Unicode".into()));
    }
    Ok(reuse_managed.then(|| managed_audio_path(original, audio_dir)).flatten())
}

fn managed_audio_path(path: &Path, audio_dir: &Path) -> Option<String> {
    let dir = std::path::absolute(audio_dir).ok()?;
    let relative = path.strip_prefix(&dir).ok()?;
    if !file_found(path) || !std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file()) {
        return None;
    }
    for parent in path.parent()?.ancestors().take_while(|parent| parent.starts_with(&dir)) {
        if crate::file_access::check_read(parent).is_err() || !std::fs::symlink_metadata(parent).is_ok_and(|metadata| metadata.is_dir()) {
            return None;
        }
    }
    Some(source_folders::audio_path(relative.parent()?, relative.file_name()?.to_str()?))
}

/// Portable writes may share a directory with other projects. Claim a fresh temporary name
/// rather than deleting an existing entry to make room for it.
pub(crate) fn replace_with_owned_temp(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    replace_with_owned_temp_using(path, |file| file.write_all(bytes), || Ok(()))
}

/// Atomically edit a selected regular file while retaining its contents on a failed write.
pub(crate) fn rewrite_checked_file<T>(
    path: &Path,
    expected: Option<&WorkspaceFileVersion>,
    plan: impl FnOnce(&mut std::fs::File) -> Result<T>,
    copy: impl FnOnce(&mut std::fs::File, &mut std::fs::File, &T) -> io::Result<()>,
) -> Result<T> {
    let fail = |why: io::Error| EngineError::Io(format!("{}: {why}", path.display()));
    if !is_regular_read_entry(path) {
        return Err(EngineError::Io(format!("{}: select a regular file", path.display())));
    }
    let (mut source, target) = open_checked_file_with(path, true)?;
    source.try_lock().map_err(|why| EngineError::Io(format!("{}: {why}", path.display())))?;
    let initial = source.metadata().map_err(fail)?;
    let revision = WorkspaceFileVersion::from_metadata(&initial);
    let changed = || io::Error::other("the original file changed before replacement");
    if expected.is_some_and(|expected| expected != &revision) || WorkspaceFileVersion::read(&target)? != revision {
        return Err(fail(changed()));
    }
    if initial.permissions().readonly() {
        return Err(fail(io::Error::other("the selected file is read-only")));
    }
    if has_multiple_file_links(&initial) {
        return Err(fail(io::Error::other("the selected file has hard links; edit a standalone copy")));
    }
    let planned = plan(&mut source)?;
    replace_with_owned_temp_using(
        &target,
        |staged| {
            copy(&mut source, staged, &planned)?;
            staged.set_permissions(initial.permissions())
        },
        || {
            if is_regular_read_entry(&target) && WorkspaceFileVersion::read(&target).is_ok_and(|current| current == revision) {
                Ok(())
            } else {
                Err(changed())
            }
        },
    )?;
    Ok(planned)
}

fn replace_with_owned_temp_using(
    path: &Path,
    write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
    verify: impl FnOnce() -> std::io::Result<()>,
) -> Result<()> {
    publish_from_owned_temp(path, write, verify, replace_with)
}

fn publish_from_owned_temp(
    path: &Path,
    write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
    verify: impl FnOnce() -> std::io::Result<()>,
    publish: impl FnOnce(&Path, &Path, std::io::Result<()>) -> Result<()>,
) -> Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    crate::file_access::check_write(path).map_err(EngineError::Io)?;
    for _ in 0..1_000 {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_file_name(format!(".soundcraft-{}-{id}.scraft.tmp", std::process::id()));
        crate::file_access::check_write(&tmp).map_err(EngineError::Io)?;
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(mut file) => {
                let result = write(&mut file).and_then(|()| file.sync_all());
                drop(file);
                return publish(&tmp, path, result.and_then(|()| verify()));
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(EngineError::Io(format!("{}: {err}", path.display()))),
        }
    }
    Err(EngineError::Io(format!("{}: no free temporary file name", path.display())))
}

pub(crate) fn write_new_session_file(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    crate::file_access::check_write(path).map_err(EngineError::Io)?;
    let mut file =
        std::fs::OpenOptions::new().write(true).create_new(true).open(path).map_err(|err| EngineError::Io(format!("{}: {err}", path.display())))?;
    let result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(err) = result {
        let _ = std::fs::remove_file(path);
        return Err(EngineError::Io(format!("{}: {err}", path.display())));
    }
    sync_dir(path.parent().unwrap_or(Path::new("")));
    Ok(())
}

/// Write `bytes` to `tmp`, flush it to disk and rename it over `file`, so `file` holds either the
/// old or the new contents, never a mix.
pub fn replace_file(tmp: &Path, file: &Path, bytes: &[u8]) -> Result<()> {
    crate::file_access::check_write(file).map_err(EngineError::Io)?;
    crate::file_access::check_write(tmp).map_err(EngineError::Io)?;
    replace_with(tmp, file, write_synced(tmp, bytes))
}

/// Renames `tmp` over `file` once it is `written`, or removes it when writing or renaming failed.
/// The caller has checked both paths ([`crate::file_access::check_write`]).
fn replace_with(tmp: &Path, file: &Path, written: std::io::Result<()>) -> Result<()> {
    if let Err(err) = written.and_then(|()| std::fs::rename(tmp, file)) {
        let _ = std::fs::remove_file(tmp);
        return Err(EngineError::Io(format!("{}: {err}", file.display())));
    }
    sync_dir(file.parent().unwrap_or(Path::new("")));
    Ok(())
}

pub(crate) fn sync_dir(dir: &Path) {
    let dir = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
    let _ = std::fs::File::open(dir).and_then(|d| d.sync_all());
}

fn write_synced(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = create_new(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

/// Creates `path` as a new file. A leftover of that name (a part file from an interrupted write)
/// is removed first, but an existing entry is never opened: a link planted at a predictable name
/// in the destination folder can't redirect the write elsewhere.
fn create_new(path: &Path) -> std::io::Result<std::fs::File> {
    match std::fs::remove_file(path) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err),
        _ => {}
    }
    std::fs::OpenOptions::new().write(true).create_new(true).open(path)
}

/// Copies `from` to `to`, which must not exist yet; an existing entry, even a link, is never followed.
fn copy_new(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut src = std::fs::File::open(from)?;
    copy_open_file_new(&mut src, to)
}

fn copy_open_file_new(src: &mut std::fs::File, to: &Path) -> std::io::Result<()> {
    let mut dst = std::fs::OpenOptions::new().write(true).create_new(true).open(to)?;
    if let Err(err) = std::io::copy(src, &mut dst).and_then(|_| dst.sync_all()) {
        #[cfg(not(target_arch = "wasm32"))]
        drop(dst);
        let _ = std::fs::remove_file(to);
        return Err(err);
    }
    Ok(())
}

/// Numbered save backups kept per file when the host has no custom setting.
pub const DEFAULT_SESSION_BACKUP_LIMIT: usize = 10;

/// Highest supported value for the installed backup retention preference.
pub const MAX_SESSION_BACKUP_LIMIT: usize = 999;

/// Copy the session file about to be replaced to `Backups/<name> backup <n>.<ext>`.
fn back_up(file: &Path, keep: usize) {
    let (Some(dir), Some(stem), Some(ext)) = (file.parent(), file.file_stem().and_then(OsStr::to_str), file.extension().and_then(OsStr::to_str))
    else {
        return;
    };
    let backups = dir.join("Backups");
    if let Err(err) = crate::file_access::check_write(&backups) {
        log::warn!("no backup of {}: {err}", file.display());
        return;
    }
    let prefix = format!("{stem} backup ");
    let suffix = format!(".{ext}");
    let mut entries: Vec<_> = std::fs::read_dir(&backups)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let digits = name.to_str()?.strip_prefix(&prefix)?.strip_suffix(&suffix)?;
            let number: u32 = digits.parse().ok()?;
            let managed = digits == number.to_string() && entry.file_type().is_ok_and(|ty| ty.is_file());
            Some((number, managed))
        })
        .collect();
    entries.sort_unstable_by_key(|&(n, _)| std::cmp::Reverse(n));
    let Some(next) = entries.first().map_or(Some(1), |(n, _)| n.checked_add(1)) else {
        log::warn!("no backup of {}: backup numbers are exhausted", file.display());
        return;
    };
    let dest = backups.join(format!("{prefix}{next}{suffix}"));
    if let Err(err) = crate::file_access::check_write(&dest) {
        log::warn!("no backup of {}: {err}", file.display());
        return;
    }
    if let Err(err) = std::fs::create_dir_all(&backups).and_then(|()| copy_new(file, &dest)) {
        log::warn!("no backup of {}: {err}", file.display());
        return;
    }
    let keep_previous = keep.clamp(1, MAX_SESSION_BACKUP_LIMIT) - 1;
    for (n, _) in entries.into_iter().filter(|&(_, managed)| managed).skip(keep_previous) {
        let old = backups.join(format!("{prefix}{n}{suffix}"));
        if crate::file_access::check_write(&old).is_ok() {
            let _ = std::fs::remove_file(old);
        }
    }
}

/// The file a session saved to `path` goes to: `path`, with `.scraft` added when it has no
/// extension and isn't an existing file.
pub fn session_file(path: &str) -> PathBuf {
    let p = PathBuf::from(path);
    // Only a path the write root allows is probed, so a refused one can't be used to test for files.
    let is_file = crate::file_access::check_write(&p).is_ok() && p.is_file();
    if p.extension().is_none() && !is_file { p.with_extension(soundcraft_model::SESSION_EXTENSION) } else { p }
}

/// Whether writing the existing file requires explicit confirmation. Saving a session over its
/// current file is routine.
pub fn replaces(e: &Engine, command: &str, file: &Path) -> bool {
    match command {
        "session.save" | "session.save_as" | "session.save_copy" => {
            file.exists() && !e.path.as_deref().is_some_and(|own| same_path(Path::new(own), file))
        }
        "session.save_template"
        | "file.export_selected_tracks_as_session"
        | "file.export_session_text"
        | "file.bounce_movie"
        | "track.bounce"
        | "clip.save_effects_preset" => file.exists(),
        _ => false,
    }
}

pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    let full = |p: &Path| if p.as_os_str().is_empty() { Path::new(".").canonicalize() } else { p.canonicalize() };
    a == b || matches!((full(a), full(b)), (Ok(x), Ok(y)) if x == y)
}

/// Store `bytes` as the first of `<stem>.<ext>`, `<stem>_01.<ext>`, … in `dir` that is free or already
/// holds exactly these bytes, so saving never replaces audio; returns the name and whether it was
/// written. Where the automation roots allow writing in `dir` but not reading (only a write root),
/// an existing file is never compared, so each save writes a new numbered file.
fn store_audio(dir: &Path, stem: &str, ext: &str, bytes: &[u8]) -> Result<(String, bool)> {
    use std::io::Write;
    for k in 0..10_000u32 {
        let name = if k == 0 { format!("{stem}.{ext}") } else { format!("{stem}_{k:02}.{ext}") };
        let path = dir.join(&name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                if let Err(err) = f.write_all(bytes).and_then(|()| f.sync_all()) {
                    drop(f);
                    let _ = std::fs::remove_file(&path);
                    return Err(EngineError::Io(format!("{}: {err}", path.display())));
                }
                mark_support_folder(dir);
                return Ok((name, true));
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                // Reused only when it may be read: whether it equals the audio must not be
                // learnt about a file the roots allow writing beside but not reading.
                if crate::file_access::check_read(&path).is_ok()
                    && std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && m.len() == bytes.len() as u64)
                    && std::fs::read(&path).is_ok_and(|b| b == bytes)
                {
                    mark_support_folder(dir);
                    return Ok((name, false));
                }
            }
            Err(err) => return Err(EngineError::Io(format!("{}: {err}", path.display()))),
        }
    }
    Err(EngineError::Io(format!("{}: no free file name for {stem}", dir.display())))
}

/// The project-root manifest of support folders this application created, so closing a session can
/// remove its own empty folders without touching folders the user made.
pub(crate) const SESSION_FOLDER_MARKER: &str = ".soundcraft-owned-folders";

pub(crate) fn is_support_folder_name(name: &str) -> bool {
    matches!(name, "Audio Files" | "Video Files" | "Movies" | "Clip Groups" | "Session File Backups")
}

/// Record that this application wrote into a top-level support folder. The manifest lives in the
/// project root, so it does not change the contents of the audio folder.
fn mark_support_folder(dir: &Path) {
    let mut current = dir;
    while let Some(parent) = current.parent() {
        if current.file_name().and_then(OsStr::to_str).is_some_and(is_support_folder_name) {
            let marker = parent.join(SESSION_FOLDER_MARKER);
            let mut names = std::fs::read_to_string(&marker).unwrap_or_default();
            let name = current.file_name().and_then(OsStr::to_str).unwrap_or_default();
            if !names.lines().any(|line| line == name) {
                names.push_str(name);
                names.push('\n');
                let _ = std::fs::write(marker, names);
            }
            return;
        }
        if parent == current {
            break;
        }
        current = parent;
    }
}

/// Remove empty support folders this application created, when the preference is on. A folder not
/// in the ownership manifest, or with any file, is left exactly as found.
pub fn cleanup_empty_support_folders(session_path: Option<&Path>, enabled: bool) {
    if !enabled {
        return;
    }
    let Some(project) = session_path.and_then(Path::parent) else { return };
    let marker = project.join(SESSION_FOLDER_MARKER);
    let names = std::fs::read_to_string(&marker).unwrap_or_default();
    for name in names.lines().filter(|name| is_support_folder_name(name)) {
        let folder = project.join(name);
        if !folder.is_dir() {
            continue;
        }
        if std::fs::read_dir(&folder).is_ok_and(|mut entries| entries.next().is_none()) {
            let _ = std::fs::remove_dir(&folder);
        }
    }
    let _ = std::fs::remove_file(marker);
}

/// Audio files decoded so far, by path: a session may name one file thousands of times.
/// The one name of the file at `p` (links followed), so the same file named two ways is read once.
pub(crate) fn file_key(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// Hands a finished file (name, bytes) to the person on a host without a filesystem: the web app
/// installs one that starts a download. Native builds write files and never install it.
pub type DeliverHook = fn(&str, &[u8]) -> std::result::Result<(), String>;

static DELIVER: std::sync::OnceLock<DeliverHook> = std::sync::OnceLock::new();

/// Install the delivery hook (once, at start-up of the web app).
pub fn set_deliver(h: DeliverHook) {
    let _ = DELIVER.set(h);
}

/// Publish a new preset without replacing an existing entry unless requested.
pub(crate) fn write_preset_file(path: &str, bytes: &[u8], replace: bool) -> Result<()> {
    if cfg!(target_arch = "wasm32") || replace {
        return write_file(path, bytes);
    }
    use std::io::Write;
    let target = Path::new(path);
    let publish = |temp: &Path, destination: &Path, written: io::Result<()>| {
        let result = written
            .map_err(|error| EngineError::Io(format!("{path}: {error}")))
            .and_then(|()| move_file_new(temp, destination)?.map_err(|error| EngineError::Io(format!("{path}: {error}"))));
        if result.is_err() {
            discard_bounce_part(temp);
        }
        result
    };
    publish_from_owned_temp(target, |file| file.write_all(bytes), || Ok(()), publish)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn write_score_print_pdf(path: &Path, bytes: &[u8]) -> Result<()> {
    crate::file_access::check_write(path).map_err(EngineError::Io)?;
    if path.extension().and_then(OsStr::to_str).is_none_or(|ext| !ext.eq_ignore_ascii_case("pdf")) {
        return Err(EngineError::Io("Choose a PDF filename.".into()));
    }
    replace_with_owned_temp(path, bytes)
}

/// Write one output file: to `path` natively; in the browser, delivered under its file name.
/// Without this, every export on the web failed with «operation not supported on this platform».
pub fn write_file(path: &str, bytes: &[u8]) -> Result<()> {
    if cfg!(target_arch = "wasm32") {
        let deliver = DELIVER.get().ok_or_else(|| EngineError::Io("saving files is not available in this build".into()))?;
        let name = Path::new(path).file_name().and_then(OsStr::to_str).filter(|n| !n.is_empty()).unwrap_or("Untitled");
        return deliver(name, bytes).map_err(EngineError::Io);
    }
    crate::file_access::check_write(path).map_err(EngineError::Io)?;
    // Follow existing symlinks, and refuse dangling links even without automation roots.
    let named = Path::new(path);
    let path = match std::fs::symlink_metadata(named) {
        Ok(m) if m.file_type().is_symlink() => std::fs::canonicalize(named).map_err(|err| EngineError::Io(format!("{path}: {err}")))?,
        Ok(_) => named.to_path_buf(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => named.to_path_buf(),
        Err(err) => return Err(EngineError::Io(format!("{path}: {err}"))),
    };
    crate::file_access::check_write(&path).map_err(EngineError::Io)?;
    let metadata = match std::fs::metadata(&path) {
        Ok(m) if m.is_file() => Some(m),
        Ok(_) => return Err(EngineError::Io(format!("{}: not a regular file", path.display()))),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => return Err(EngineError::Io(format!("{}: {err}", path.display()))),
    };
    let err = |err: std::io::Error| EngineError::Io(format!("{}: {err}", path.display()));
    if metadata.as_ref().is_some_and(|m| m.permissions().readonly()) {
        return Err(err(std::io::ErrorKind::PermissionDenied.into()));
    }
    write_export_checked(&path, bytes).map_err(err)
}

/// Keep the original file and its security metadata. Refuse hard links before truncation: a
/// link inside an automation root can name a file outside it (#1359).
#[cfg(unix)]
fn write_export_checked(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
    let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(false).mode(0o600).open(path)?;
    let opened = file.metadata()?;
    if !opened.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    if opened.nlink() > 1 {
        return Err(hard_link_export_error());
    }
    file.set_len(0)?;
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(any(unix, windows))]
fn hard_link_export_error() -> std::io::Error {
    std::io::Error::other("refusing to overwrite a hard-linked file; choose a new export path")
}

#[cfg(not(any(unix, windows)))]
fn write_export_checked(_path: &Path, _bytes: &[u8]) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// Windows' stable std metadata API does not expose the link count. Use a safe kernel wrapper
/// and the same handle for the check and write; no replacement means the destination DACL stays.
#[cfg(windows)]
fn write_export_checked(path: &Path, mut bytes: &[u8]) -> std::io::Result<()> {
    use winsafe::{HFILE, co};
    // Let std retain its Windows filename normalization and create missing destinations without
    // truncation. Canonicalization then supplies a verbatim path, including long and UNC paths,
    // to the raw Win32 wrapper. The handle below is checked before any existing bytes change.
    let _opened = std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(path)?;
    let absolute = std::fs::canonicalize(path)?;
    let path = absolute.to_str().filter(|p| !p.contains('\0')).ok_or(std::io::ErrorKind::InvalidInput)?;
    let io_error = |err: winsafe::co::ERROR| std::io::Error::other(err.to_string());
    let (file, _) = HFILE::CreateFile(
        path,
        co::GENERIC::WRITE,
        Some(co::FILE_SHARE::READ | co::FILE_SHARE::WRITE | co::FILE_SHARE::DELETE),
        None,
        co::DISPOSITION::OPEN_EXISTING,
        co::FILE_ATTRIBUTE::NORMAL,
        Some(co::FILE_FLAG::WRITE_THROUGH),
        None,
        None,
    )
    .map_err(io_error)?;
    if file.GetFileType().map_err(io_error)? != co::FILE_TYPE::DISK {
        return Err(std::io::Error::other("not a regular file"));
    }
    match file.GetFileInformationByHandle().map_err(io_error)?.nNumberOfLinks {
        1 => {}
        0 => return Err(std::io::ErrorKind::Unsupported.into()),
        _ => return Err(hard_link_export_error()),
    }
    file.SetEndOfFile().map_err(io_error)?;
    while !bytes.is_empty() {
        // Win32 takes a DWORD length. Small bounded writes also handle short writes correctly.
        let count = file.WriteFile(&bytes[..bytes.len().min(64 * 1024)]).map_err(io_error)? as usize;
        if count == 0 {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        bytes = &bytes[count..];
    }
    Ok(())
}

/// Unpack a bundle: the one `.scraft` at its top level and the files beside it, by relative path.
fn read_bundle(bytes: &[u8], limits: BundleLimits) -> Result<(String, std::collections::HashMap<String, Vec<u8>>)> {
    craft_scraft_format::read_bundle(
        bytes,
        craft_scraft_format::BundleLimits { entries: limits.entries, bytes: limits.bytes, session_bytes: session_limit() },
    )
    .map_err(|error| EngineError::Io(error.to_string()))
}

/// The configured recording folder override for the session or for one audio track.
pub fn recording_folder(s: &Session, track: Option<TrackId>) -> Option<&str> {
    let prefix = track.map_or_else(|| "disk.root=".to_string(), |id| format!("disk.track.{}=", id.0));
    s.edit.flags.range(prefix.clone()..).next()?.strip_prefix(&prefix).filter(|path| !path.is_empty())
}

pub(crate) fn set_recording_folder(s: &mut Session, track: Option<TrackId>, folder: Option<&str>) {
    let prefix = track.map_or_else(|| "disk.root=".to_string(), |id| format!("disk.track.{}=", id.0));
    s.edit.flags.retain(|flag| !flag.starts_with(&prefix));
    if let Some(folder) = folder.filter(|path| !path.is_empty()) {
        s.edit.flags.insert(format!("{prefix}{folder}"));
    }
}

fn recording_directory(s: &Session, track: TrackId, document: &Path) -> Result<PathBuf> {
    let Some(folder) = allocated_recording_folder(s, track) else {
        return Ok(document.with_file_name("Audio Files"));
    };
    let path = stored_path(folder, document).map_err(EngineError::Io)?;
    existing_recording_folder(&path)
}

fn allocated_recording_folder(s: &Session, track: TrackId) -> Option<&str> {
    recording_folder(s, Some(track)).or_else(|| recording_folder(s, None)).filter(|folder| *folder != "Audio Files")
}

/// Resolve a chosen capture directory without creating or redirecting it.
pub fn existing_recording_folder(path: &Path) -> Result<PathBuf> {
    crate::file_access::check_write(path).map_err(EngineError::Io)?;
    let present = canonical_path(path)?;
    if !std::fs::metadata(&present).is_ok_and(|meta| meta.is_dir()) {
        return Err(EngineError::Io(format!("{}: recording allocation must be a folder", path.display())));
    }
    // Use the spelling understood by the workspace's document-path resolver on Windows.
    Ok(crate::file_access::plain(present))
}

#[derive(Clone)]
struct VolumeSpace {
    key: String,
    available_bytes: u64,
}

/// The default Audio Files directory may not exist yet. Ask its nearest existing ancestor's volume.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd", windows))]
fn probe_directory(path: &Path) -> std::io::Result<PathBuf> {
    crate::file_access::check_write(path).map_err(std::io::Error::other)?;
    crate::file_access::check_read(path).map_err(std::io::Error::other)?;
    let path = std::path::absolute(path)?;
    for ancestor in path.ancestors() {
        match std::fs::metadata(ancestor) {
            Ok(meta) if meta.is_dir() => return std::fs::canonicalize(ancestor),
            Ok(_) => return Err(std::io::ErrorKind::NotADirectory.into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && !ancestor.is_symlink() => {}
            Err(error) => return Err(error),
        }
    }
    Err(std::io::ErrorKind::NotFound.into())
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
fn volume_space(path: &Path) -> std::io::Result<VolumeSpace> {
    use std::os::unix::fs::MetadataExt;
    let path = probe_directory(path)?;
    let stat = rustix::fs::statvfs(&path)?;
    if stat.f_flag.contains(rustix::fs::StatVfsMountFlags::RDONLY) {
        return Err(std::io::ErrorKind::ReadOnlyFilesystem.into());
    }
    let key = std::fs::metadata(path)?.dev().to_string();
    Ok(VolumeSpace { key, available_bytes: stat.f_bavail.saturating_mul(stat.f_frsize) })
}

#[cfg(windows)]
fn volume_space(path: &Path) -> std::io::Result<VolumeSpace> {
    let path = probe_directory(path)?;
    let path = path.to_str().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "recording folder is not Unicode"))?;
    let io_error = |error: winsafe::co::ERROR| std::io::Error::other(error.to_string());
    let key = winsafe::GetVolumePathName(path).map_err(io_error)?;
    let mut available_bytes = 0;
    let directory = if path.ends_with('\\') { path.to_owned() } else { format!("{path}\\") };
    winsafe::GetDiskFreeSpaceEx(Some(&directory), Some(&mut available_bytes), None, None).map_err(io_error)?;
    Ok(VolumeSpace { key: key.to_lowercase(), available_bytes })
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "freebsd", windows)))]
fn volume_space(_path: &Path) -> std::io::Result<VolumeSpace> {
    Err(std::io::ErrorKind::Unsupported.into())
}

fn take_inputs(session: &soundcraft_model::Session, track: &soundcraft_model::Track, input_channels: usize) -> Result<Vec<usize>> {
    if soundcraft_model::renderer_returns::is_return(&track.mixer.input) {
        let feed = soundcraft_model::renderer_returns::live(session, track)
            .ok_or_else(|| EngineError::Io("The renderer return is offline or does not match the track format.".into()))?;
        let span = feed.span();
        if span.end > input_channels {
            return Err(EngineError::Io(format!("{}: renderer return needs device inputs {}–{}", feed.name, span.start + 1, span.end)));
        }
        return Ok(span.collect());
    }
    if track.mixer.input == soundcraft_model::Route::None {
        return Ok(vec![crate::no_input::NO_INPUT_CHANNEL; track.channels()]);
    }
    if let soundcraft_model::Route::Hardware(name) = &track.mixer.input
        && let Some(path) = soundcraft_model::io_paths::find_input(&soundcraft_model::io_paths::input_paths(&session.edit), name)
    {
        let first = usize::from(path.first_channel);
        let width = usize::from(path.channels);
        if input_channels == 0 {
            return Err(EngineError::Io(format!("{}: no audio inputs are available for `{}`", track.name, path.name)));
        }
        if track.channels() > width {
            return Err(EngineError::Io(format!(
                "{}: the input path `{}` is {} channel(s) wide; choose a path at least {} wide",
                track.name,
                path.name,
                width,
                track.channels()
            )));
        }
        if input_channels > 0 && first + track.channels() > input_channels {
            return Err(EngineError::Io(format!(
                "{}: the input path `{}` needs device channels {}-{} but the device has {}",
                track.name,
                path.name,
                first + 1,
                first + track.channels(),
                input_channels
            )));
        }
        return Ok((0..track.channels()).map(|k| first.saturating_add(k) % input_channels.max(1)).collect());
    }
    let first = match &track.mixer.input {
        soundcraft_model::Route::Hardware(h) => {
            h.trim_start_matches("In ").split(['-', ' ']).next().and_then(|n| n.parse::<usize>().ok()).map_or(0, |n| n.saturating_sub(1))
        }
        _ => 0,
    };
    Ok((0..track.channels()).map(|k| first.saturating_add(k) % input_channels.max(1)).collect())
}

pub type PlannedTake = (TrackId, Vec<usize>, PathBuf);

pub struct ReadyTakes {
    pub takes: Vec<PlannedTake>,
    pub bus_inputs: std::collections::HashMap<TrackId, soundcraft_model::BusId>,
    default_folder: Option<PathBuf>,
}

impl ReadyTakes {
    /// Only the project/default capture directory may be created. Missing allocated folders
    /// must stay missing so an unmounted volume cannot silently turn into a local directory.
    pub fn prepare_default_folder(&self, unsaved: bool) -> Result<()> {
        let Some(path) = &self.default_folder else { return Ok(()) };
        crate::file_access::check_write(path).map_err(EngineError::Io)?;
        let creating = if unsaved { crate::autosave::create_folder(path) } else { std::fs::create_dir(path) };
        match creating {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && path.is_dir() => Ok(()),
            Err(error) => Err(EngineError::Io(format!("{}: {error}", path.display()))),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TakePlanError {
    #[error("a recording allocation is unavailable")]
    Unavailable(Vec<UnavailableRecordingTarget>),
    #[error(transparent)]
    Other(#[from] EngineError),
}

/// A one-pass approval for specific tracks whose configured destination is unavailable.
pub struct RecordingFallback<'a> {
    pub tracks: &'a [TrackId],
    pub directory: &'a Path,
}

fn recording_tracks(s: &Session) -> impl Iterator<Item = &soundcraft_model::Track> {
    s.tracks.iter().filter(|track| track.mixer.record_arm && can_capture_audio(s, track))
}

fn can_capture_audio(s: &Session, track: &soundcraft_model::Track) -> bool {
    !crate::record_safe(&s.edit, track.id)
        && track.kind == TrackKind::Audio
        && !track.inactive
        && !soundcraft_model::inactive_inputs(&s.edit).any(|id| id == track.id)
}

pub fn records_audio(e: &Engine) -> bool {
    recording_tracks(e.session()).next().is_some()
}

/// Record-enabled audio tracks, their device input channels and a fresh take path in their
/// allocated folder. The default is the project's Audio Files folder, or the unsaved take folder.
pub fn plan_takes(e: &Engine, unsaved_dir: &Path, input_channels: usize) -> Result<Vec<PlannedTake>> {
    match plan_takes_with_fallback(e, unsaved_dir, input_channels, None) {
        Ok(plan) => Ok(plan.takes),
        Err(TakePlanError::Unavailable(failures)) => {
            let errors = failures.iter().map(|failure| format!("{}: {}", failure.name, failure.error)).collect::<Vec<_>>();
            Err(EngineError::Io(errors.join("\n")))
        }
        Err(TakePlanError::Other(error)) => Err(error),
    }
}

pub fn plan_takes_with_fallback(
    e: &Engine,
    unsaved_dir: &Path,
    input_channels: usize,
    fallback: Option<RecordingFallback<'_>>,
) -> std::result::Result<ReadyTakes, TakePlanError> {
    plan_capture_tracks(e, unsaved_dir, input_channels, fallback, recording_tracks(e.session()))
}

/// Plan an independent rolling take using the track's normal disk allocation and input route.
pub fn plan_track_punch(e: &Engine, track: TrackId, unsaved_dir: &Path, input_channels: usize) -> std::result::Result<ReadyTakes, TakePlanError> {
    let s = e.session();
    let audio = s.track(track).filter(|track| can_capture_audio(s, track)).ok_or_else(|| EngineError::Io("track cannot record audio".into()))?;
    plan_capture_tracks(e, unsaved_dir, input_channels, None, std::iter::once(audio))
}

fn plan_capture_tracks<'a>(
    e: &Engine,
    unsaved_dir: &Path,
    input_channels: usize,
    fallback: Option<RecordingFallback<'_>>,
    tracks: impl Iterator<Item = &'a soundcraft_model::Track>,
) -> std::result::Result<ReadyTakes, TakePlanError> {
    let scratch_document = unsaved_dir.join("session.scraft");
    let document = e.path.as_deref().map_or(scratch_document.as_path(), Path::new);
    let s = e.session();
    let alternate = fallback.map(|choice| existing_recording_folder(choice.directory).map(|directory| (choice.tracks, directory))).transpose()?;
    let mut failures = Vec::new();
    let mut needs_confirmation = false;
    let mut default_folder = None;
    let mut destinations = Vec::new();
    for track in tracks {
        match recording_directory(s, track.id, document) {
            Ok(directory) => {
                if allocated_recording_folder(s, track.id).is_none() {
                    default_folder = Some(directory.clone());
                }
                destinations.push((track, directory));
            }
            Err(error) => {
                failures.push(UnavailableRecordingTarget { track: track.id, name: track.name.clone(), error: error.to_string() });
                if let Some((tracks, directory)) = &alternate
                    && tracks.contains(&track.id)
                {
                    destinations.push((track, directory.clone()));
                } else {
                    needs_confirmation = true;
                }
            }
        }
    }
    if needs_confirmation {
        return Err(TakePlanError::Unavailable(failures));
    }
    let mut bus_inputs = std::collections::HashMap::new();
    for (track, _) in &destinations {
        if let soundcraft_model::Route::Bus(id) = track.mixer.input {
            let bus = s.bus(id).ok_or_else(|| EngineError::Io(format!("{}: the recording input bus is missing", track.name)))?;
            if bus.format != track.format {
                return Err(EngineError::Io(format!(
                    "{}: the recording input bus has layout {}; choose a {} bus",
                    track.name,
                    bus.format.label(),
                    track.format.label()
                ))
                .into());
            }
            bus_inputs.insert(track.id, id);
        }
    }
    let takes = take_paths(s, destinations, input_channels)?;
    Ok(ReadyTakes { takes, bus_inputs, default_folder })
}

fn take_paths(s: &Session, destinations: Vec<(&soundcraft_model::Track, PathBuf)>, input_channels: usize) -> Result<Vec<PlannedTake>> {
    let extension = soundcraft_model::recording::RecordingFormat::of(s).extension();
    let split_mono = soundcraft_model::recording::split_mono(s);
    let take_no = s.sources.len() + 1;
    let mut reserved = std::collections::HashSet::new();
    destinations
        .into_iter()
        .map(|(track, dir)| {
            let stem = sanitize_name(&track.name);
            for number in take_no..take_no + 1_000 {
                let path = dir.join(format!("{stem}_{number:02}.{extension}"));
                let take = Take { track: track.id, path, channels: track.channels(), split_mono };
                let files = take.paths(1);
                for file in &files {
                    crate::file_access::check_write(file).map_err(EngineError::Io)?;
                }
                if files.iter().all(|file| {
                    !reserved.contains(file) && (crate::file_access::check_read(file).is_err() || std::fs::symlink_metadata(file).is_err())
                }) {
                    reserved.extend(files);
                    return Ok((track.id, take_inputs(s, track, input_channels)?, take.path));
                }
            }
            Err(EngineError::Io(format!("{}: no unused recording file name in {}", track.name, dir.display())))
        })
        .collect()
}

/// Checks that `path` is a file directly inside the media folder `media_dir` once both are
/// canonical (symlinks resolved), so a plan handed to an import cannot name media elsewhere.
pub(crate) fn check_in_media_dir(path: &Path, media_dir: &Path) -> Result<()> {
    let dir = std::fs::canonicalize(media_dir).map_err(|e| EngineError::Io(format!("media folder {}: {e}", media_dir.display())))?;
    let file = std::fs::canonicalize(path).map_err(|e| EngineError::Io(format!("{}: {e}", path.display())))?;
    if file.parent() != Some(dir.as_path()) {
        return Err(EngineError::Io(format!("{} is outside the media folder {}", path.display(), dir.display())));
    }
    Ok(())
}

/// Bounded, root-checked media read for interchange imports.
pub(crate) fn read_interchange_file(path: &Path, limit: u64) -> Result<Vec<u8>> {
    use std::io::Read;
    crate::file_access::check_read(path).map_err(EngineError::Io)?;
    let meta = std::fs::metadata(path).map_err(|e| EngineError::Io(e.to_string()))?;
    if !meta.is_file() || meta.len() > limit {
        return Err(EngineError::Io(format!("{}: not a regular file or exceeds import byte limit", path.display())));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path).and_then(|f| f.take(limit.saturating_add(1)).read_to_end(&mut bytes)).map_err(|e| EngineError::Io(e.to_string()))?;
    if bytes.len() as u64 > limit {
        return Err(EngineError::Io("media exceeds import byte limit".into()));
    }
    Ok(bytes)
}

/// Opens a checked AAF once, confining linked media to the explicit folder or the AAF's folder.
/// Preview supplies an empty key set and reads slice metadata only.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read_aaf_plan(
    path: &str,
    media_dir: Option<&str>,
    composition: Option<&str>,
    effect_media: soundcraft_interchange::aaf::EffectMedia,
    embedded_keys: &std::collections::HashSet<String>,
    accept: impl FnMut(
        &soundcraft_interchange::Media,
        soundcraft_interchange::aaf::Essence,
    ) -> std::result::Result<(), soundcraft_interchange::ImportError>,
) -> Result<soundcraft_interchange::Plan> {
    use soundcraft_interchange::aaf::{AafOptions, read_aaf_embedded};
    crate::file_access::check_read(path).map_err(EngineError::Io)?;
    let aaf = std::fs::canonicalize(path).map_err(|e| EngineError::Io(e.to_string()))?;
    let base = aaf.parent().unwrap_or(Path::new("."));
    let stem = aaf.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let folder = match media_dir.filter(|dir| !dir.is_empty()) {
        None => base.to_path_buf(),
        Some(dir) => {
            crate::file_access::check_read(dir).map_err(EngineError::Io)?;
            std::fs::canonicalize(dir).map_err(|error| EngineError::Io(format!("media folder {dir}: {error}")))?
        }
    };
    if !folder.is_dir() {
        return Err(EngineError::Io("choose a directory for linked AAF media".into()));
    }
    let check_file = |meta: std::fs::Metadata| {
        if meta.is_file() && meta.len() <= 512 * 1024 * 1024 {
            Ok(())
        } else {
            Err(EngineError::Io("choose a regular AAF file (at most 512 MiB)".into()))
        }
    };
    check_file(std::fs::metadata(&aaf).map_err(|e| EngineError::Io(e.to_string()))?)?;
    let file = std::fs::File::open(&aaf).map_err(|e| EngineError::Io(e.to_string()))?;
    check_file(file.metadata().map_err(|e| EngineError::Io(e.to_string()))?)?;
    let options = AafOptions { effect_media, composition, base_dir: base, default_name: &stem };
    read_aaf_embedded(std::io::BufReader::new(file), &options, &mut LocalMedia { media_dir: Some(folder) }, embedded_keys, accept)
        .map_err(|e| EngineError::Io(e.to_string()))
}

/// Resolves AAF locators to local WAV files, optionally relinking by exact file name.
#[cfg(not(target_arch = "wasm32"))]
pub struct LocalMedia {
    /// Canonical relink folder. `None` keeps the locator's own path.
    pub media_dir: Option<PathBuf>,
}

#[cfg(not(target_arch = "wasm32"))]
impl soundcraft_interchange::aaf::MediaResolver for LocalMedia {
    fn resolve(&mut self, locator: &Path) -> std::result::Result<soundcraft_interchange::aaf::MediaInfo, soundcraft_interchange::aaf::MediaError> {
        use soundcraft_interchange::aaf::{MediaError, MediaInfo, wav_info};
        let source = lenient_canonical(locator);
        let (path, relinked_from) = match &self.media_dir {
            None => (source, None),
            Some(dir) => {
                let name = source.file_name().ok_or_else(|| MediaError::Invalid(format!("Locator has no file name: {}", source.display())))?;
                let chosen = dir.join(name);
                let resolved = lenient_canonical(&chosen);
                if resolved.parent() != Some(dir.as_path()) {
                    return Err(MediaError::Invalid(format!("Relink escapes media directory: {}", chosen.display())));
                }
                let from = (chosen != source).then(|| source.display().to_string());
                (resolved, from)
            }
        };
        if !path.is_file() {
            return Err(MediaError::Missing(path.display().to_string()));
        }
        crate::file_access::check_read(&path).map_err(MediaError::Invalid)?;
        let file = std::fs::File::open(&path).map_err(|e| MediaError::Invalid(format!("{}: {e}", path.display())))?;
        let info = wav_info(std::io::BufReader::new(file)).map_err(|e| MediaError::Invalid(format!("{}: {e}", path.display())))?;
        Ok(MediaInfo { path: path.display().to_string(), relinked_from, channels: info.channels, frames: info.frames, sample_rate: info.sample_rate })
    }
}

/// `realpath` without requiring the path to exist: the longest existing prefix is canonical
/// (symlinks resolved) and the remaining components are appended after lexical `.`/`..` handling.
#[cfg(not(target_arch = "wasm32"))]
fn lenient_canonical(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut lexical = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                lexical.pop();
            }
            other => lexical.push(other),
        }
    }
    let mut tail = Vec::new();
    let mut prefix = lexical.as_path();
    loop {
        if let Ok(real) = std::fs::canonicalize(prefix) {
            return tail.iter().rev().fold(real, |acc: PathBuf, part| acc.join(part));
        }
        match (prefix.parent(), prefix.file_name()) {
            (Some(parent), Some(name)) => {
                tail.push(name.to_os_string());
                prefix = parent;
            }
            _ => return lexical,
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn read_aaf_plan(
    _: &str,
    _: Option<&str>,
    _: Option<&str>,
    _: soundcraft_interchange::aaf::EffectMedia,
    _: &std::collections::HashSet<String>,
    _: impl FnMut(&soundcraft_interchange::Media, soundcraft_interchange::aaf::Essence) -> std::result::Result<(), soundcraft_interchange::ImportError>,
) -> Result<soundcraft_interchange::Plan> {
    Err(EngineError::Io("AAF import needs the desktop app: its media files are read from a local folder".into()))
}

// Every test here plants a link, so the module and its helper are Unix-only. `cfg(test)` stays an
// attribute of its own: clippy allows `unwrap` in tests only under a plain `#[cfg(test)]`.
#[cfg(test)]
#[cfg(unix)]
mod exclusive_tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("soundcraft-io-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn a_planted_link_at_the_part_name_is_not_written_through() {
        let dir = scratch("part-link");
        let (target, part) = (dir.join("elsewhere"), dir.join("session.scraft.tmp"));
        std::os::unix::fs::symlink(&target, &part).unwrap();
        write_synced(&part, b"new").unwrap();
        assert!(!target.exists(), "the link's target was created");
        assert_eq!(std::fs::read(&part).unwrap(), b"new", "the link itself was replaced by the file");
        // A leftover regular part file is still replaced.
        write_synced(&part, b"newer").unwrap();
        assert_eq!(std::fs::read(&part).unwrap(), b"newer");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_file_read_within_a_root_must_resolve_inside_it() {
        let dir = scratch("within");
        let (inside, outside) = (dir.join("group"), dir.join("elsewhere"));
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(inside.join("a.wav"), b"a").unwrap();
        std::fs::write(outside.join("b.wav"), b"b").unwrap();
        std::os::unix::fs::symlink(outside.join("b.wav"), inside.join("link.wav")).unwrap();
        let root = canonical_path(&inside).unwrap();
        assert_eq!(read_file_inside(&inside.join("a.wav"), &root).unwrap(), b"a");
        assert!(read_file_inside(&inside.join("link.wav"), &root).is_err());
        // a FIFO with no writer is refused, not waited on (Linux: the coreutils tool makes it)
        #[cfg(target_os = "linux")]
        if std::process::Command::new("mkfifo").arg(inside.join("pipe.wav")).status().is_ok_and(|s| s.success()) {
            let err = read_file_inside(&inside.join("pipe.wav"), &root).unwrap_err().to_string();
            assert!(err.contains("not a regular file"), "{err}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn export_skips_a_name_held_by_a_dangling_link() {
        let dir = scratch("export-link");
        let e = crate::demo::demo_engine();
        let (t, c) = e.session().tracks.iter().find_map(|t| t.clips().iter().find(|c| c.is_audio()).map(|c| (t.id, c.clone()))).unwrap();
        let _ = t;
        let target = dir.join("elsewhere.wav");
        std::os::unix::fs::symlink(&target, dir.join(format!("{}.wav", sanitize_name(&c.name)))).unwrap();
        assert_eq!(export_clips(&e, &[c.id], &dir.to_string_lossy()).unwrap(), 1);
        assert!(!target.exists(), "the export followed the link");
        assert!(dir.join(format!("{}-2.wav", sanitize_name(&c.name))).is_file(), "the next free name was used");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// With a write root, a link out of it that holds the name is still just an occupied name.
    #[cfg(unix)]
    #[test]
    fn export_skips_a_link_out_of_the_write_root_too() {
        let dir = scratch("export-root-link");
        let e = crate::demo::demo_engine();
        let c = e.session().tracks.iter().find_map(|t| t.clips().iter().find(|c| c.is_audio()).cloned()).unwrap();
        let elsewhere = scratch("export-root-elsewhere");
        let target = elsewhere.join("target.wav");
        std::os::unix::fs::symlink(&target, dir.join(format!("{}.wav", sanitize_name(&c.name)))).unwrap();
        let roots = crate::file_access::AutomationRoots::new(&[], &[&dir]).unwrap().unwrap();
        let n = crate::file_access::confine(Some(&roots), || export_clips(&e, &[c.id], &dir.to_string_lossy())).unwrap();
        assert_eq!(n, 1);
        assert!(!target.exists(), "the export followed the link out of the root");
        assert!(dir.join(format!("{}-2.wav", sanitize_name(&c.name))).is_file(), "the next free name was used");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&elsewhere);
    }
}

#[cfg(test)]
mod stem_tests {
    #[test]
    fn stems_one_file_per_track() {
        let mut e = crate::demo::demo_engine();
        let dir = std::env::temp_dir().join(format!("soundcraft-stems-{}", std::process::id()));
        let r = e
            .execute("file.bounce_stems", &serde_json::json!({"dir": dir.to_string_lossy(), "start": {"seconds": 10.0}, "end": {"seconds": 11.0}}))
            .unwrap();
        let n = r["files"].as_array().map_or(0, Vec::len);
        assert_eq!(n, 7, "{r}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The largest gap between the 16-bit stem in `dir16` and the 32-bit float one in `dir32`, in LSBs.
    fn max_error_lsb(dir16: &std::path::Path, dir32: &std::path::Path) -> f64 {
        let mut worst = 0.0f64;
        let mut names: Vec<_> = std::fs::read_dir(dir32).unwrap().map(|f| f.unwrap().file_name()).collect();
        names.sort();
        assert!(!names.is_empty());
        for name in names {
            let (_, float) = craft_audio::decode(&std::fs::read(dir32.join(&name)).unwrap(), None).unwrap();
            let (_, int) = craft_audio::decode(&std::fs::read(dir16.join(&name)).unwrap(), None).unwrap();
            for (f, i) in float.channels.iter().zip(&int.channels) {
                for (a, b) in f.iter().zip(i) {
                    worst = worst.max((f64::from(a.clamp(-1.0, 1.0)) - f64::from(*b)).abs() * 32768.0);
                }
            }
        }
        worst
    }

    #[test]
    fn stems_dither_only_when_asked() {
        let mut e = crate::demo::demo_engine();
        let root = std::env::temp_dir().join(format!("soundcraft-stems-dither-{}", std::process::id()));
        let mut bounce = |name: &str, extra: serde_json::Value| {
            let dir = root.join(name);
            let mut p = serde_json::json!({"dir": dir.to_string_lossy(), "start": {"seconds": 10.0}, "end": {"seconds": 10.5}});
            for (k, v) in extra.as_object().unwrap() {
                p[k] = v.clone();
            }
            e.execute("file.bounce_stems", &p).unwrap();
            dir
        };
        let float = bounce("float", serde_json::json!({"bit_depth": "32f"}));
        let plain = bounce("plain", serde_json::json!({"bit_depth": "16", "dither": false}));
        let dithered = bounce("dithered", serde_json::json!({"bit_depth": "16"}));
        // Without dither every sample is the float one rounded to the nearest step; TPDF dither of
        // ±1 LSB moves some of them further than half a step.
        let plain_error = max_error_lsb(&plain, &float);
        let dithered_error = max_error_lsb(&dithered, &float);
        assert!(plain_error <= 0.5 + 1e-3, "{plain_error}");
        assert!(dithered_error > 0.6, "{dithered_error}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
#[cfg(test)]
mod export_replacement_tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::{PermissionsExt, symlink};
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("soundcraft-export-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
    #[test]
    fn export_refuses_hard_links_before_truncating_and_refuses_nonfiles() {
        let dir = scratch("hard-links");
        let original = dir.join("original.mid");
        let write_root = dir.join("write");
        std::fs::create_dir(&write_root).unwrap();
        let destination = write_root.join("export.mid");
        std::fs::write(&original, b"old").unwrap();
        std::fs::hard_link(&original, &destination).unwrap();
        for confined in [false, true] {
            let roots = if confined { crate::file_access::AutomationRoots::new(&[], &[&write_root]).unwrap() } else { None };
            let result = crate::file_access::confine(roots.as_ref(), || write_file(destination.to_str().unwrap(), b"new"));
            assert!(result.unwrap_err().to_string().contains("hard-linked"));
        }
        assert_eq!(std::fs::read(&original).unwrap(), b"old");
        assert_eq!(std::fs::read(&destination).unwrap(), b"old");
        let folder = dir.join("folder");
        std::fs::create_dir(&folder).unwrap();
        assert!(write_file(folder.to_str().unwrap(), b"new").is_err());
        assert!(folder.is_dir());
        assert!(!std::fs::read_dir(&dir).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().starts_with(".soundcraft-")));
        let _ = std::fs::remove_dir_all(dir);
    }
    #[cfg(windows)]
    #[test]
    fn export_supports_paths_longer_than_max_path() {
        let root = scratch("long-path");
        let mut dir = root.clone();
        while dir.as_os_str().len() < 280 {
            dir.push("long-folder-component");
        }
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("export.mid");
        write_file(path.to_str().unwrap(), b"new").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        write_file(path.to_str().unwrap(), b"replacement").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"replacement");
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn export_writes_all_chunks_and_truncates_an_existing_file() {
        let dir = scratch("chunks");
        let path = dir.join("export.mid");
        let bytes = vec![0x5a; 128 * 1024 + 17];
        write_file(path.to_str().unwrap(), &bytes).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        write_file(path.to_str().unwrap(), b"").unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn export_refuses_readonly_files_without_changing_their_bytes() {
        let dir = scratch("readonly");
        let path = dir.join("readonly.mid");
        std::fs::write(&path, b"old contents").unwrap();
        let original = std::fs::metadata(&path).unwrap().permissions();
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        std::fs::set_permissions(&path, readonly).unwrap();
        let result = write_file(path.to_str().unwrap(), b"new");
        let bytes = std::fs::read(&path).unwrap();
        std::fs::set_permissions(&path, original).unwrap();
        assert!(result.is_err());
        assert_eq!(bytes, b"old contents");
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[cfg(any(unix, windows))]
    #[test]
    fn export_preserves_the_existing_file_identity_and_security_metadata() {
        let dir = scratch("identity");
        let path = dir.join("existing.mid");
        std::fs::write(&path, b"long old contents").unwrap();
        #[cfg(unix)]
        let identity = |p: &Path| {
            use std::os::unix::fs::MetadataExt as _;
            let m = std::fs::metadata(p).unwrap();
            (m.dev(), m.ino(), m.uid(), m.gid())
        };
        #[cfg(windows)]
        let identity = |p: &Path| {
            use winsafe::{HFILE, co};
            let (file, _) = HFILE::CreateFile(
                p.to_str().unwrap(),
                co::GENERIC::READ,
                None,
                None,
                co::DISPOSITION::OPEN_EXISTING,
                co::FILE_ATTRIBUTE::NORMAL,
                None,
                None,
                None,
            )
            .unwrap();
            let i = file.GetFileInformationByHandle().unwrap();
            (i.dwVolumeSerialNumber, i.nFileIndex())
        };
        let before = identity(&path);
        write_file(path.to_str().unwrap(), b"new").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        // No inode/file-record replacement: owner, group and access-control lists stay attached
        // to the same file rather than being inherited anew from the parent directory.
        assert_eq!(identity(&path), before);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn export_replacement_preserves_existing_permissions_and_new_files_are_private() {
        let dir = scratch("permissions");
        for mode in [0o600, 0o640] {
            let path = dir.join(format!("{mode:o}.mid"));
            std::fs::write(&path, b"old").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            write_file(path.to_str().unwrap(), b"new").unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), b"new");
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, mode);
        }
        let path = dir.join("new.mid");
        write_file(path.to_str().unwrap(), b"new").unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
        let _ = std::fs::remove_dir_all(dir);
    }
    #[cfg(unix)]
    #[test]
    fn export_replacement_preserves_a_symlink_and_refuses_a_dangling_one() {
        let dir = scratch("symlinks");
        let target = dir.join("target.mid");
        let link = dir.join("link.mid");
        std::fs::write(&target, b"old").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
        symlink("target.mid", &link).unwrap();
        for confined in [false, true] {
            let roots = if confined { crate::file_access::AutomationRoots::new(&[], &[&dir]).unwrap() } else { None };
            crate::file_access::confine(roots.as_ref(), || write_file(link.to_str().unwrap(), b"new")).unwrap();
            assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
            assert_eq!(std::fs::read(&target).unwrap(), b"new");
            assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let missing = dir.join("missing.mid");
        let dangling = dir.join("dangling.mid");
        symlink(&missing, &dangling).unwrap();
        assert!(write_file(dangling.to_str().unwrap(), b"new").is_err());
        assert!(std::fs::symlink_metadata(&dangling).unwrap().file_type().is_symlink());
        assert!(!missing.exists());
        assert!(!std::fs::read_dir(&dir).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().starts_with(".soundcraft-")));
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod clip_tests {
    /// The browser has no disk to find earlier files on: same-named clips get their own names
    /// from the export itself, as they do from the folder natively (#1409).
    #[test]
    fn same_named_clips_get_their_own_names_with_nothing_on_disk() {
        let dir = std::env::temp_dir().join(format!("sc-clip-names-{}", std::process::id()));
        let mut names = super::ClipNames::default();
        for want in ["Take.wav", "Take-2.wav", "Take-3.wav"] {
            let path = super::clip_file(&dir.to_string_lossy(), "Take", "wav", &mut names, std::path::Path::exists).unwrap();
            assert_eq!(path, dir.join(want));
        }
        assert!(!dir.exists());
    }

    /// A file already in the folder is still skipped, and a run of same-named clips picks up where
    /// the last one left off instead of looking at every earlier name again for each clip.
    #[test]
    fn same_named_clips_skip_files_on_disk_and_do_not_count_up_from_the_start_each_time() {
        let dir = std::env::temp_dir().join(format!("sc-clip-disk-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Take-2.wav"), b"").unwrap();
        let looked = std::cell::Cell::new(0usize);
        let on_disk = |p: &std::path::Path| {
            looked.set(looked.get() + 1);
            p.exists()
        };
        let mut names = super::ClipNames::default();
        for want in ["Take.wav", "Take-3.wav", "Take-4.wav"] {
            let path = super::clip_file(&dir.to_string_lossy(), "Take", "wav", &mut names, on_disk).unwrap();
            assert_eq!(path, dir.join(want));
        }
        let before = looked.get();
        for _ in 0..1_000 {
            super::clip_file(&dir.to_string_lossy(), "Take", "wav", &mut names, on_disk).unwrap();
        }
        assert_eq!(looked.get() - before, 1_000);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
