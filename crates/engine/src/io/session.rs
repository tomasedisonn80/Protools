use super::bundle::save_session_bundle;
#[cfg(test)]
use super::import::add_source;
use super::import::{MAX_IMPORT_SAMPLES, at_rate, relink_videos};
use super::session_peaks::{PeakCacheKey, PeakLoad, SessionPeakCache};
use super::session_writer::{self, Writer};
use super::{
    Arc, Engine, EngineError, MediaWrites, OsStr, Path, PathBuf, Result, SaveOptions, Session, SourceAudio, file_key, picture_copy, read_file,
    read_session_text, same_path, session_file, stored_path, write_session, write_session_files,
};

/// Save the session to `path` (a `.scraft` file). Audio that only exists in memory is written
/// as 32-bit float WAV (or AIFF when its source was AIFF) in the project’s `Audio Files` folder.
/// Returns how many audio files were written.
///
/// In the browser there are no folders: the session and all its audio go out as one bundle file
/// (`<name>.scraftz`, see [`session_bundle`]) through the host's delivery hook ([`set_deliver`]).
pub fn save_session(e: &mut Engine, path: &str) -> Result<usize> {
    save_session_with_import_jobs(e, path, None)
}

pub(crate) fn save_session_with_import_jobs(e: &mut Engine, path: &str, pending_param: Option<&serde_json::Value>) -> Result<usize> {
    if cfg!(target_arch = "wasm32") {
        return save_session_bundle(e, path);
    }
    let explicit = pending_param
        .map(|value| serde_json::from_value::<Vec<crate::PendingAudioImport>>(value.clone()))
        .transpose()
        .map_err(|error| EngineError::Io(format!("invalid pending audio imports: {error}")))?;
    let pending = explicit.as_deref().unwrap_or(&e.pending_audio_imports);
    let mut document = std::borrow::Cow::Borrowed(e.session());
    if !pending.is_empty() {
        crate::pending_audio_imports::put(document.to_mut(), pending)?;
    }
    let file = session_file(path);
    e.refuse_detached_writer_path(&file)?;
    let retain_writer = e.session_writer.as_ref().map(|writer| writer.matches(&file)).transpose()?.unwrap_or(false);
    let (mut fresh, written, p) = write_session(&document, path, false, e.session_backup_limit, e.session_writer.as_ref())?;
    if !retain_writer {
        e.session_writer = None;
    }
    e.detached_writer_path = None;
    // Persistent queue state lives beside the saved edit, outside its undoable document.
    if !pending.is_empty() {
        crate::pending_audio_imports::take(&mut fresh);
    }
    // Keep the in-memory document in sync (paths, unsaved flags) without an undo step.
    *e.session_mut() = fresh;
    if explicit.is_some() {
        e.pending_audio_imports.clear();
    }
    e.path = Some(p.to_string_lossy().into_owned());
    e.mark_clean();
    Ok(written)
}

/// Claim a new project folder and save before replacing the current document.
pub(crate) fn create_saved_session(e: &mut Engine, session: Session, root: &str) -> Result<()> {
    if cfg!(target_arch = "wasm32") {
        return Err(EngineError::Io("Session folders are unavailable in the browser".into()));
    }
    if root.trim().is_empty() {
        return Err(EngineError::Io("Choose a project folder location".into()));
    }
    let root = std::path::absolute(root).map_err(|err| EngineError::Io(format!("{root}: {err}")))?;
    let name = super::sanitize_name(&session.name);
    let dir = root.join(&name);
    let path = dir.join(format!("{name}.{}", soundcraft_model::SESSION_EXTENSION));
    crate::file_access::check_write(&dir).map_err(EngineError::Io)?;
    crate::file_access::check_write(&path).map_err(EngineError::Io)?;
    let path = path.to_str().ok_or_else(|| EngineError::Io("The project path must be valid Unicode".into()))?;
    // create_dir is exclusive and requires the selected root to exist. Another creation or an
    // existing project using this name gets an error before any files can be overwritten.
    let mut project = MediaWrites::default();
    project.mkdir(&dir, true)?;
    let pictures = session.edit.flag(picture_copy::PORTABLE_PICTURE);
    let (saved, _, path) = match write_session_files(&session, path, SaveOptions { exclusive: true, pictures, ..Default::default() }) {
        Ok(written) => written,
        Err(error) => {
            // The folder ownership manifest is written before the first audio file exists; remove
            // it so a failed first save also removes the project folder it created.
            let _ = super::remove_file_checked(&dir.join(super::SESSION_FOLDER_MARKER));
            return Err(error);
        }
    };
    project.commit();
    e.replace_session(saved);
    e.path = path.to_str().map(str::to_owned);
    Ok(())
}

#[derive(Default)]
pub(crate) struct PortableSessionOptions {
    pub replace: bool,
    pub pictures: bool,
    pub audio: Option<craft_audio::EncodeOptions>,
    pub preserve_folders: bool,
    pub range: Option<soundcraft_time::Range>,
    pub active_playlists_only: bool,
    pub compact_handles: Option<soundcraft_time::Samples>,
    pub omit_elastic_renders: bool,
    pub sample_rate: Option<soundcraft_time::SampleRate>,
    /// Mark the copy as carrying its editable Sketch beside it.
    pub attach_sketch: bool,
}

pub(crate) struct PortableSessionSave {
    pub audio_files_written: usize,
    pub path: PathBuf,
    pub compaction: Option<(usize, u64)>,
    pub omitted_elastic_renders: usize,
}

/// Write a template or session copy with self-contained audio and optional picture, without
/// retargeting the open project. Media does not replace existing files under the destination.
pub(crate) fn save_portable_session(e: &Engine, path: &str, options: PortableSessionOptions) -> Result<PortableSessionSave> {
    if cfg!(target_arch = "wasm32") {
        return Err(EngineError::Io("Saving a portable copy requires the desktop filesystem".into()));
    }
    let file = session_file(path);
    crate::file_access::check_write(&file).map_err(EngineError::Io)?;
    if e.path.as_deref().is_some_and(|open| same_path(Path::new(open), &file)) {
        return Err(EngineError::Io("Choose a different file for the portable copy".into()));
    }
    let source = e.session();
    let converted_rate = options.sample_rate.filter(|rate| *rate != source.sample_rate);
    if options.omit_elastic_renders && (options.audio.is_some() || converted_rate.is_some()) {
        return Err(EngineError::Io("Keeping the original audio format and sample rate is required to regenerate matching Elastic renders".into()));
    }
    let mut filtered = super::range_copy::copy_filtered(source, options.range, options.active_playlists_only);
    if options.attach_sketch {
        filtered.get_or_insert_with(|| source.clone()).edit.set_flag(crate::scene_sketch::ATTACHED_FLAG, true);
    }
    let (compaction, rebuilt_audio) = match options.compact_handles {
        Some(handles) => {
            let report = super::compact_copy::compact(filtered.get_or_insert_with(|| source.clone()), handles)?;
            (Some((report.sources_compacted, report.source_frames_removed)), report.rebuilt_audio)
        }
        None => (None, Default::default()),
    };
    if let Some(rate) = converted_rate {
        super::copy_rate::convert(filtered.get_or_insert_with(|| source.clone()), rate)?;
    }
    let omitted_elastic_renders =
        if options.omit_elastic_renders { super::elastic_copy::omit_equivalent_renders(filtered.get_or_insert_with(|| source.clone())) } else { 0 };
    let settings = SaveOptions {
        pictures: options.pictures
            || options.range.is_some()
            || ((options.active_playlists_only || options.compact_handles.is_some()) && source.edit.flag(picture_copy::PORTABLE_PICTURE)),
        preserve_compatible: options.audio.is_none() && converted_rate.is_none(),
        audio: options.audio,
        complete_audio: true,
        exclusive_file: !options.replace,
        preserve_folders: options.preserve_folders,
        rebuilt_audio,
        ..Default::default()
    };
    let (_, audio_files_written, path) = write_session_files(filtered.as_ref().unwrap_or(source), path, settings)?;
    Ok(PortableSessionSave { audio_files_written, path, compaction, omitted_elastic_renders })
}

/// Read a reusable document without binding the new session to the template's file.
pub(crate) fn load_session_template(path: &str) -> Result<Session> {
    let path = Path::new(path);
    let (mut session, missing) = read_linked_session(path, path)?;
    if let Some(problem) = missing.first() {
        return Err(EngineError::Io(format!("Template media is unavailable: {problem}")));
    }
    if !session.videos.is_empty() {
        session.edit.set_flag(picture_copy::PORTABLE_PICTURE, true);
    }
    Ok(session)
}

/// Write a copy of the session (and any audio it needs) without touching the open document —
/// used for autosave / crash recovery. Audio already written for a source is reused.
pub fn save_copy(e: &Engine, path: &str) -> Result<usize> {
    write_session(e.session(), path, true, e.session_backup_limit, None).map(|(_, n, _)| n)
}

/// File › Save Session Copy In: a normal session folder that does not rename, retarget or
/// clean the session that stays open.
pub fn save_session_copy(e: &Engine, path: &str) -> Result<usize> {
    let pictures = e.session().edit.flag(picture_copy::PORTABLE_PICTURE);
    write_session_files(
        e.session(),
        path,
        SaveOptions { pictures, preserve_compatible: true, keep_backups: Some(e.session_backup_limit), ..Default::default() },
    )
    .map(|(_, n, _)| n)
}

/// Open a `.scraft` session and decode its audio files (missing files are reported, not fatal).
/// Numbered backups resolve media against their original project and open as a separate document.
pub fn open_session(e: &mut Engine, path: impl AsRef<Path>) -> Result<Vec<String>> {
    open_session_with_writer(e, path.as_ref(), false)
}

pub(crate) fn open_session_with_writer(e: &mut Engine, path: &Path, protect: bool) -> Result<Vec<String>> {
    load_session(e, path, None, protect)
}

/// Open a session from transfer storage only after a self-contained playback copy is written.
pub(crate) fn open_transfer_session(e: &mut Engine, source: &Path, playback_root: &Path) -> Result<PathBuf> {
    if cfg!(target_arch = "wasm32") {
        return Err(EngineError::Io("Transferring a session requires the desktop filesystem.".into()));
    }
    let source = super::canonical_path(source)?;
    let playback_root = super::canonical_path(playback_root)?;
    let source_parent = source.parent().ok_or_else(|| EngineError::Io("Choose a session in a transfer folder.".into()))?;
    if playback_root.starts_with(source_parent) {
        return Err(EngineError::Io("Choose playback storage outside the source session folder.".into()));
    }
    let name = source.file_stem().and_then(OsStr::to_str).ok_or_else(|| EngineError::Io("Choose a named session file.".into()))?;
    let name = super::sanitize_name(name);
    let folder = playback_root.join(&name);
    let output = folder.join(format!("{name}.{}", soundcraft_model::SESSION_EXTENSION));
    let path = output.to_str().ok_or_else(|| EngineError::Io("The playback path must be valid Unicode.".into()))?;

    let mut donor = Engine::default();
    let missing = open_session(&mut donor, &source)?;
    if let Some(first_missing) = missing.first() {
        return Err(EngineError::Io(format!("Could not copy the session with missing media: {first_missing}")));
    }

    let mut created = MediaWrites::default();
    created.mkdir(&folder, true)?;
    let settings = SaveOptions { pictures: true, preserve_compatible: true, complete_audio: true, exclusive_file: true, ..Default::default() };
    let (session, _, ready) = write_session_files(donor.session(), path, settings)?;
    created.commit();
    e.replace_session(session);
    e.path = ready.to_str().map(str::to_owned);
    e.mark_clean();
    Ok(ready)
}

/// [`open_session`], following the media paths in it as if they were stored in the session file
/// `links` (crash recovery: the session written beside the autosave, its paths from the original).
pub(crate) fn open_session_linked(e: &mut Engine, path: &Path, links: &Path) -> Result<Vec<String>> {
    load_session(e, path, Some(links), false)
}

/// Numbered backups are verbatim copies of a previous save, under its project's Backups folder.
/// Match the file layout and saved name so other sessions in that folder open normally.
fn numbered_backup_origin(file: &Path, session_name: &str) -> Option<PathBuf> {
    let backups = file.parent()?;
    if backups.file_name()? != "Backups" {
        return None;
    }
    let (stem, digits) = file.file_stem()?.to_str()?.rsplit_once(" backup ")?;
    let number: u32 = digits.parse().ok()?;
    if stem != session_name || number == 0 || digits != number.to_string() {
        return None;
    }
    let ext = file.extension()?.to_str()?;
    Some(backups.parent()?.join(format!("{stem}.{ext}")))
}

fn load_session(e: &mut Engine, path: &Path, links: Option<&Path>, protect: bool) -> Result<Vec<String>> {
    let native = links.is_none() && !cfg!(target_arch = "wasm32");
    if protect && !native {
        return Err(EngineError::Io("Writer protection requires a shared desktop filesystem.".into()));
    }
    // Never probe the marker of a session outside the read scope.
    if native {
        crate::file_access::check_read(path).map_err(EngineError::Io)?;
    }
    let retain = native && e.session_writer.as_ref().map(|writer| writer.matches(path)).transpose()?.unwrap_or(false);
    let owner = if protect && !retain { Writer::acquire(path)? } else { None };
    let busy = native && !retain && owner.is_none() && (protect || session_writer::has_writer(path)?);
    let lease = if links.is_none() { crate::shared_project::lease_working_document(path)? } else { None };
    let text = read_session_text(path)?;
    let s = Session::from_json(&text).map_err(|err| EngineError::Io(err.to_string()))?;
    let backup = if links.is_none() { numbered_backup_origin(path, &s.name) } else { None };
    let links = links.or(backup.as_deref()).unwrap_or(path);
    let mut peaks = PeakLoad::new(if busy { None } else { SessionPeakCache::new(links) }, e.progressive_waveforms);
    let (mut session, missing) = load_session_media(s, backup.as_deref().unwrap_or(path), links, &mut peaks);
    let attached_sketch = session.edit.flag(crate::scene_sketch::ATTACHED_FLAG);
    let detached_path = if busy && backup.is_none() {
        detach_writer_session(&mut session, links);
        Some(super::canonical_path(path)?)
    } else {
        None
    };
    let owner = if retain { e.session_writer.take() } else { owner };
    e.replace_session(session);
    if backup.is_none() {
        e.session_writer = owner;
    }
    if attached_sketch {
        let mut sketch_path = path.to_path_buf();
        sketch_path.set_extension(crate::scene_sketch::EXTENSION);
        match super::read_file(&sketch_path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()) {
            Some(sketch) => e.set_sketch(sketch, detached_path.is_none().then_some(sketch_path)),
            None => e.message(format!("the attached Sketch is missing or invalid: {}", sketch_path.display())),
        }
    }
    e.shared_cache_lease = lease;
    e.session_waveforms = peaks.waveforms.unwrap_or_default();
    if let Some(trace) = peaks.cache.as_ref().and_then(SessionPeakCache::trace) {
        log::trace!("{trace}");
        e.message(trace);
    }
    // A backup is read as a new document, leaving the current project and the snapshot intact.
    // Names which aren't Unicode also need a new save location because engine paths are text.
    e.path = if backup.is_some() || detached_path.is_some() { None } else { path.to_str().map(str::to_owned) };
    e.detached_writer_path = detached_path;
    for m in &missing {
        e.message(format!("missing media: {m}"));
    }
    Ok(missing)
}

// Save As must not use the original project's support folders, but its already loaded media
// remains playable and saved sources keep their resolved, rather than newly relative, paths.
pub(super) fn detach_writer_session(session: &mut Session, links: &Path) {
    use super::split_source;
    let split: Vec<_> = session
        .sources
        .iter()
        .filter_map(|source| {
            let paths = split_source::channel_paths(session, source)?;
            let resolved = split_source::resolve(&paths, links).ok()?;
            Some((source.id, resolved.into_iter().map(|path| path.to_string_lossy().into_owned()).collect::<Vec<_>>()))
        })
        .collect();
    for (source, paths) in split {
        let _ = split_source::set_paths(session, source, &paths);
    }
    for source in &mut session.sources {
        if let Ok(path) = stored_path(&source.path, links)
            && let Some(path) = path.to_str()
        {
            source.path = path.to_owned();
        }
    }
    session.folder = None;
}

pub(super) fn read_linked_session(path: &Path, links: &Path) -> Result<(Session, Vec<String>)> {
    let text = read_session_text(path)?;
    let session = Session::from_json(&text).map_err(|err| EngineError::Io(err.to_string()))?;
    Ok(load_session_media(session, path, links, &mut PeakLoad::new(None, false)))
}

fn load_session_media(mut s: Session, path: &Path, links: &Path, peaks: &mut PeakLoad) -> (Session, Vec<String>) {
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut missing = Vec::new();
    let mut files = DecodedFiles::new();
    let mut adm = super::adm_link::DecodeCache::default();
    let deferred = super::elastic_copy::sources(&s);
    for src in &s.sources {
        if deferred.contains_key(&src.id) {
            continue;
        }
        let decoded = if let Some(channels) = super::adm_link::stored(&s, src.id) {
            adm.load(channels, src, links)
        } else if let Some(digest) = super::native_source::digest(&s, src.id) {
            stored_path(&src.path, links).map_err(|why| format!("{}: {why}", src.path)).and_then(|path| {
                let bytes = super::native_source::verified_bytes(&path, digest).map_err(|error| error.to_string())?;
                decode_with_peaks(&bytes, &path, s.sample_rate.hz(), peaks).map_err(|why| format!("{}: {why}", path.display()))
            })
        } else if let Some(paths) = super::split_source::channel_paths(&s, src) {
            super::split_source::resolve(&paths, links)
                .and_then(|paths| decode_split_with_peaks(&paths, s.sample_rate.hz(), peaks))
                .map_err(|error| error.to_string())
        } else {
            stored_path(&src.path, links)
                .map_err(|why| format!("{}: {why}", src.path))
                .and_then(|p| decode_file_with_peaks(&mut files, &p, s.sample_rate.hz(), peaks))
        };
        match decoded {
            Ok(audio) => s.pool.insert(src.id, audio),
            Err(err) => missing.push(err),
        }
    }
    super::elastic_copy::regenerate(&mut s, deferred, &mut missing);
    missing.extend(relink_videos(&mut s, links));
    s.folder = Some(dir);
    (s, missing)
}

/// Decode one source's audio file at the session rate.
pub(super) fn decode_source(bytes: &[u8], ext: Option<&str>, rate: u32) -> std::result::Result<Arc<SourceAudio>, String> {
    decode_buffer(bytes, ext, rate).map(|buffer| Arc::new(SourceAudio::new(buffer)))
}

pub(super) fn decode_buffer(bytes: &[u8], ext: Option<&str>, rate: u32) -> std::result::Result<craft_audio::AudioBuffer, String> {
    let (_, buf) = craft_audio::decode(bytes, ext).map_err(|err| err.to_string())?;
    at_rate(buf, rate, MAX_IMPORT_SAMPLES).map_err(|e| e.message("too large to load"))
}

fn decode_with_peaks(bytes: &[u8], path: &Path, rate: u32, peaks: &mut PeakLoad) -> std::result::Result<Arc<SourceAudio>, String> {
    let buffer = decode_buffer(bytes, path.extension().and_then(OsStr::to_str), rate)?;
    let key = peaks.cache.as_ref().and_then(|cache| cache.slot([path], rate)).map(|slot| PeakCacheKey::from_file(slot, path, bytes, rate));
    Ok(peaks.audio(buffer, key))
}

fn decode_split_with_peaks(paths: &[PathBuf], rate: u32, peaks: &mut PeakLoad) -> Result<Arc<SourceAudio>> {
    if let Some(slot) = peaks.cache.as_ref().and_then(|cache| cache.slot(paths.iter().map(PathBuf::as_path), rate)) {
        let (buffer, digest) = super::split_source::load_for_peaks(paths, rate)?;
        return Ok(peaks.audio(buffer, Some(PeakCacheKey::new(slot, digest))));
    }
    super::split_source::load(paths, rate).map(|(buffer, _)| peaks.audio(buffer, None))
}

pub(crate) type DecodedFiles = std::collections::HashMap<PathBuf, std::result::Result<Arc<SourceAudio>, String>>;

/// The audio of the file at `p` at `rate`, decoded the first time it is asked for.
pub(crate) fn decode_file(files: &mut DecodedFiles, p: &Path, rate: u32) -> std::result::Result<Arc<SourceAudio>, String> {
    decode_file_with_peaks(files, p, rate, &mut PeakLoad::new(None, false))
}

fn decode_file_with_peaks(files: &mut DecodedFiles, p: &Path, rate: u32, peaks: &mut PeakLoad) -> std::result::Result<Arc<SourceAudio>, String> {
    crate::file_access::check_read(p)?;
    files
        .entry(file_key(p))
        .or_insert_with(|| {
            let bytes = read_file(p).map_err(|_| p.display().to_string())?;
            decode_with_peaks(&bytes, p, rate, peaks).map_err(|err| format!("{}: {err}", p.display()))
        })
        .clone()
}

#[cfg(test)]
mod save_tests {
    use super::super::{AudioBuffer, ChannelFormat, Clip, DEFAULT_SESSION_BACKUP_LIMIT, Engine, FileFormat, Range, TrackKind, back_up, copy_new};
    use super::*;
    use serde_json::json;

    /// A new, empty scratch folder, removed again when the test ends, passed or not.
    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Scratch {
            let dir = std::env::temp_dir().join(format!("soundcraft-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn creating_in_an_existing_or_disallowed_folder_keeps_the_open_document() {
        let scratch = Scratch::new("create-session-roots");
        let outside = Scratch::new("create-outside-root");
        let roots = crate::file_access::AutomationRoots::new(&[&scratch.0], &[&scratch.0]).unwrap();
        let mut engine = Engine::default();
        engine.execute("session.new", &json!({"name": "Existing", "location": scratch.0})).unwrap();
        let saved_path = engine.path.clone();
        engine.execute("session.set_metadata", &json!({"title": "Current changes"})).unwrap();
        let current = engine.session_arc();

        assert!(engine.execute("session.new", &json!({"name": "Existing", "location": scratch.0})).is_err());
        let denied = crate::file_access::confine(roots.as_ref(), || {
            engine.execute("session.new", &json!({"name": "Denied", "location": outside.0})).unwrap_err()
        });
        assert!(denied.to_string().contains("outside the write root"));
        assert!(!outside.0.join("Denied").exists());
        assert_eq!(engine.path, saved_path);
        assert!(Arc::ptr_eq(&current, &engine.session_arc()));
        assert!(engine.is_dirty() && engine.can_undo());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn failed_first_media_save_leaves_the_project_name_available_for_retry() {
        let scratch = Scratch::new("failed-first-save");
        let mut engine = Engine::default();
        let mut session = Session::new("Retry", engine.session().sample_rate);
        let source = || AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.5; 480]] };
        add_source(&mut session, "Valid", source(), None, FileFormat::Wav);
        // A name that fits the document's character budget but exceeds the filesystem's byte limit.
        add_source(&mut session, &"界".repeat(100), source(), None, FileFormat::Wav);
        assert!(create_saved_session(&mut engine, session, scratch.0.to_str().unwrap()).is_err());
        assert!(engine.path.is_none());
        assert!(!scratch.0.join("Retry").exists());
        engine.execute("session.new", &json!({"name": "Retry", "location": scratch.0})).unwrap();
        assert!(scratch.0.join("Retry/Retry.scraft").is_file());
    }

    #[test]
    fn saving_a_new_demo_preserves_its_selected_name_and_media() {
        let scratch = Scratch::new("saved-demo");
        let mut engine = Engine::default();
        let response = engine.execute("session.new", &json!({"name": "Demo session", "template": "demo", "location": scratch.0})).unwrap();
        assert_eq!(response, json!({"name":"Demo session", "sample_rate":48000}));
        let project = scratch.0.join("Demo session");
        assert!(project.join("Demo session.scraft").is_file());
        assert!(!engine.session().sources.is_empty());
        assert!(engine.session().sources.iter().all(|source| project.join(&source.path).is_file()));
    }

    fn import_picture(engine: &mut Engine, file: &Path, frames: usize, at: i64) -> Vec<u8> {
        let movie = soundcraft_video::synth::mjpeg_mov(frames).unwrap();
        std::fs::write(file, &movie).unwrap();
        engine.execute("file.import_video", &json!({"path": file, "at": at})).unwrap();
        movie
    }

    #[test]
    fn media_template_keeps_audio_midi_and_decodable_picture_independent() {
        let scratch = Scratch::new("template-mixed-media");
        let original = scratch.0.join("original");
        let library = scratch.0.join("templates");
        for dir in [&original, &library] {
            std::fs::create_dir(dir).unwrap();
        }
        let mut engine = with_take(0.5);
        let picture = import_picture(&mut engine, &original.join("Picture.mov"), 4, 24_000);
        let session = engine.session_mut();
        let track = session.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Pattern"));
        let clip = session.new_clip_id();
        let mut sequence = soundcraft_midi::Sequence::default();
        sequence.notes.push(soundcraft_midi::Note { start: 0, length: 480, pitch: 60, velocity: 90, release_velocity: 64, muted: false, channel: 0 });
        crate::edit::place_clip(session, track, Clip::midi(clip, "Phrase", 12_000, 24_000, sequence));
        engine.execute("session.save_as", &json!({"path": original.join("Original.scraft")})).unwrap();
        let template = library.join("With media.scraft");
        let without = library.join("Without media.scraft");
        let current = engine.session_arc();
        engine.execute("session.save_template", &json!({"path": template, "include_media": true})).unwrap();
        engine.execute("session.save_template", &json!({"path": without, "include_media": false})).unwrap();
        assert!(Arc::ptr_eq(&current, &engine.session_arc()));
        std::fs::rename(original, scratch.0.join("offline-original")).unwrap();

        engine.execute("session.new", &json!({"name": "Without", "template_path": without})).unwrap();
        let blank = engine.session();
        assert_eq!(blank.tracks.len(), current.tracks.len());
        assert!(blank.sources.is_empty() && blank.videos.is_empty() && blank.tracks.iter().all(|track| track.clips().is_empty()));

        engine.execute("session.new", &json!({"name": "With", "template_path": template, "location": scratch.0})).unwrap();
        let project = engine.path.clone().unwrap();
        std::fs::rename(library, scratch.0.join("offline-library")).unwrap();
        assert!(open_session(&mut engine, &project).unwrap().is_empty());
        let session = engine.session();
        assert_eq!(session.tracks, current.tracks, "all three clip types keep their positions and content");
        let audio = session.pool.get(session.sources[0].id).unwrap();
        assert_eq!(audio.buffer.channels[0][0], 0.5);
        let video = Path::new(&session.videos[0].path);
        assert!(video.starts_with(scratch.0.join("With/Video Files")));
        let bytes = std::fs::read(video).unwrap();
        assert_eq!(bytes, picture);
        let mut movie = soundcraft_video::Movie::open(bytes).unwrap();
        assert!(movie.frame(1).is_ok());
    }

    #[test]
    fn a_template_cannot_read_outside_its_root_or_leave_partial_picture_copies() {
        let read = Scratch::new("template-read");
        let write = Scratch::new("template-write");
        let outside = Scratch::new("template-unreadable");
        let mut engine = with_take(0.5);
        import_picture(&mut engine, &read.0.join("First.mov"), 2, 12_000);
        import_picture(&mut engine, &outside.0.join("Second.mov"), 3, 36_000);
        let folder = write.0.join("Video Files");
        std::fs::create_dir(&folder).unwrap();
        let preexisting = folder.join("First.mov");
        std::fs::write(&preexisting, b"different movie").unwrap();
        let path = write.0.join("Partly saved.scraft");
        let authority = crate::file_access::AutomationRoots::new(&[&read.0], &[&write.0]).unwrap();
        let error = crate::file_access::confine(authority.as_ref(), || {
            engine.execute("session.save_template", &json!({"path": path, "include_media": true})).unwrap_err()
        });
        assert!(error.to_string().contains("outside the read root"), "{error}");
        assert!(!path.exists());
        assert_eq!(std::fs::read_dir(folder).unwrap().count(), 1);
        assert_eq!(std::fs::read(preexisting).unwrap(), b"different movie");
        assert!(engine.path.is_none(), "the open session keeps its own path");
    }

    #[test]
    fn a_portable_session_copy_preserves_two_same_named_movies_without_the_originals() {
        let scratch = Scratch::new("session-picture-copy");
        let original = scratch.0.join("original");
        let destination = scratch.0.join("destination");
        std::fs::create_dir_all(original.join("other-camera")).unwrap();
        std::fs::create_dir_all(destination.join("Video Files")).unwrap();
        let occupied = destination.join("Video Files/Camera.mov");
        std::fs::write(&occupied, b"existing file").unwrap();
        let mut engine = with_take(0.5);
        let first = import_picture(&mut engine, &original.join("Camera.mov"), 3, 12_000);
        let second = import_picture(&mut engine, &original.join("other-camera/Camera.mov"), 6, 36_000);
        let original_path = original.join("Original.scraft");
        engine.execute("session.save_as", &json!({"path": original_path})).unwrap();
        assert!(engine.execute("session.save_copy", &json!({"path": original_path, "include_picture": true, "replace": true})).is_err());

        let current = engine.session_arc();
        let copy = destination.join("Copy.scraft");
        engine.execute("session.save_copy", &json!({"path": copy, "include_picture": true})).unwrap();
        assert!(Arc::ptr_eq(&current, &engine.session_arc()));
        assert_eq!(engine.path.as_deref(), original_path.to_str());
        assert_eq!(std::fs::read(occupied).unwrap(), b"existing file");
        std::fs::rename(original, scratch.0.join("offline-original")).unwrap();
        assert!(open_session(&mut engine, copy).unwrap().is_empty());
        assert_eq!(engine.session().tracks, current.tracks);
        for (source, expected) in engine.session().videos.iter().zip([first, second]) {
            let path = Path::new(&source.path);
            assert!(path.starts_with(destination.join("Video Files")));
            let bytes = std::fs::read(path).unwrap();
            assert_eq!(bytes, expected);
            assert!(soundcraft_video::Movie::open(bytes).unwrap().frame(1).is_ok());
        }
    }

    #[test]
    fn converting_a_session_copy_reencodes_mixed_sources_without_changing_the_original() {
        use craft_audio::{BitDepth, Container, EncodeFormat, EncodeOptions, SampleFormat};
        use soundcraft_model::BitDepthSetting;

        let scratch = Scratch::new("copy-audio-formats");
        let original_dir = scratch.0.join("original");
        std::fs::create_dir_all(original_dir.join("Audio Files")).unwrap();
        let mut s = Session::default();
        let sources = [
            ("Silence", EncodeFormat::Wav, BitDepth::Float32, FileFormat::Wav, vec![vec![0.0; 4096]]),
            ("Stereo", EncodeFormat::Aiff, BitDepth::Int24, FileFormat::Aiff, vec![vec![0.125; 4096], vec![-0.25; 4096]]),
        ];
        let mut originals = Vec::new();
        for (i, (name, encode, depth, format, channels)) in sources.into_iter().enumerate() {
            let audio = AudioBuffer { sample_rate: 48_000, channels };
            let relative = format!("Audio Files/{name}.{}", encode.extension());
            let path = original_dir.join(&relative);
            let bytes = craft_audio::encode(&audio, &EncodeOptions::new(encode).with_bit_depth(depth)).unwrap();
            std::fs::write(&path, &bytes).unwrap();
            originals.push((path, bytes));
            let channel_format = ChannelFormat::for_channels(audio.channels.len());
            let source = add_source(&mut s, name, audio, Some(&relative), format);
            s.sources.last_mut().unwrap().unsaved = false;
            let track = s.add_track(TrackKind::Audio, channel_format, Some(name));
            let clip = s.new_clip_id();
            crate::edit::place_clip(&mut s, track, Clip::audio(clip, name, source, 128, 1_000 + i as i64 * 300, 2_048));
        }
        let original = original_dir.join("Original.scraft");
        std::fs::write(&original, s.to_json().unwrap()).unwrap();
        let mut engine = reopen(original.to_str().unwrap());
        engine.execute("session.set_metadata", &json!({"title": "Working mix"})).unwrap();
        let active = engine.session_arc();
        for (folder, format, depth, container, sample_format, bit_depth, dither) in [
            ("Dithered", "aiff", 16, Container::Aiff, SampleFormat::Int16, BitDepthSetting::Int16, true),
            ("Undithered", "aiff", 16, Container::Aiff, SampleFormat::Int16, BitDepthSetting::Int16, false),
            ("WAV", "wav", 24, Container::Wav, SampleFormat::Int24, BitDepthSetting::Int24, true),
            ("Float", "wav", 32, Container::Wav, SampleFormat::Float32, BitDepthSetting::Float32, true),
        ] {
            let dest = scratch.0.join(folder).join("Copy.scraft");
            engine.execute("session.save_copy", &json!({"path": dest, "format": format, "bit_depth": depth, "dither": dither})).unwrap();
            let loaded = reopen(dest.to_str().unwrap());
            assert_eq!(loaded.session().bit_depth, bit_depth);
            assert_eq!(loaded.session().tracks, active.tracks);
            for src in &loaded.session().sources {
                let file = dest.parent().unwrap().join(&src.path);
                let bytes = std::fs::read(&file).unwrap();
                let ext = file.extension().and_then(OsStr::to_str);
                let (info, audio) = craft_audio::decode(&bytes, ext).unwrap();
                assert_eq!((info.container, info.sample_format), (container, sample_format));
                assert_eq!(src.format, FileFormat::of(&info));
                assert_eq!(info.frames, 4096);
                if src.name == "Silence" {
                    assert_eq!(audio.channels[0].iter().any(|sample| *sample != 0.0), dither && bit_depth != BitDepthSetting::Float32);
                }
            }
        }
        assert_eq!(engine.path.as_deref(), original.to_str());
        assert!(engine.is_dirty());
        assert!(Arc::ptr_eq(&engine.session_arc(), &active));
        for (file, original_bytes) in originals {
            assert_eq!(std::fs::read(file).unwrap(), original_bytes);
        }
    }

    #[test]
    fn failed_audio_conversion_removes_its_own_files_and_leaves_existing_media() {
        let scratch = Scratch::new("copy-audio-rollback");
        let audio_dir = scratch.0.join("Audio Files");
        std::fs::create_dir(&audio_dir).unwrap();
        let occupied = audio_dir.join("Audio 1_02.aif");
        std::fs::write(&occupied, b"preexisting media").unwrap();
        let mut engine = with_take(0.5);
        add_source(
            engine.session_mut(),
            "Unavailable sample rate",
            AudioBuffer { sample_rate: 0, channels: vec![vec![0.0; 64]] },
            None,
            FileFormat::Wav,
        );
        let path = scratch.0.join("Copy.scraft");
        let active = engine.session_arc();
        let error = engine.execute("session.save_copy", &json!({"path": path, "format": "aiff", "bit_depth": 16})).unwrap_err().to_string();
        assert!(error.contains("sample rate is 0"), "{error}");
        assert!(!path.exists());
        assert_eq!(std::fs::read_dir(audio_dir).unwrap().count(), 1);
        assert_eq!(std::fs::read(occupied).unwrap(), b"preexisting media");
        assert!(Arc::ptr_eq(&engine.session_arc(), &active));
    }

    #[test]
    fn native_import_keeps_mixed_pcm_file_bytes_and_clip_playback_after_save() {
        use craft_audio::{BitDepth, Container, EncodeFormat, EncodeOptions, SampleFormat};
        let scratch = Scratch::new("native-import");
        let original = scratch.0.join("originals");
        std::fs::create_dir(&original).unwrap();
        let mut engine = Engine::default();
        let mut fixtures = Vec::new();
        for (name, format, depth, container, representation, at, sample) in [
            ("First", EncodeFormat::Aiff, BitDepth::Int16, Container::Aiff, SampleFormat::Int16, 2048, 0.25),
            ("Second", EncodeFormat::Wav, BitDepth::Int24, Container::Wav, SampleFormat::Int24, 8192, -0.375),
        ] {
            let path = original.join(format!("{name}.{}", format.extension()));
            let audio = AudioBuffer { sample_rate: 48_000, channels: vec![vec![sample; 1024]] };
            let bytes = craft_audio::encode(&audio, &EncodeOptions::new(format).with_bit_depth(depth)).unwrap();
            std::fs::write(&path, &bytes).unwrap();
            engine.execute("file.import_audio", &json!({"path": path, "at": at, "preserve_native": true})).unwrap();
            fixtures.push((bytes, container, representation, at));
        }
        let copy = scratch.0.join("originals-offline");
        let saved = scratch.0.join("project/Mixed.scraft");
        engine.execute("session.save_as", &json!({"path": saved})).unwrap();
        std::fs::rename(&original, copy).unwrap();
        let mut reopened = reopen(saved.to_str().unwrap());
        let s = reopened.session();
        for (source, (bytes, container, representation, at)) in s.sources.iter().zip(fixtures) {
            let managed = saved.parent().unwrap().join(&source.path);
            let stored = std::fs::read(&managed).unwrap();
            assert_eq!(stored, bytes);
            let info = craft_audio::probe(&stored, managed.extension().and_then(OsStr::to_str)).unwrap();
            assert_eq!((info.container, info.sample_format), (container, representation));
            let clip = s.clips_using(source.id).next().unwrap();
            assert_eq!((clip.start, clip.length), (at, 1024));
        }
        let rendered = soundcraft_mix::render_range(s, Range::new(0, 12_000), 256);
        assert_eq!(rendered[0][1024], 0.0);
        assert!(rendered[0][2304] > 0.0);
        assert_eq!(rendered[0][4096], 0.0);
        assert!(rendered[0][8448] < 0.0);
        let converted = scratch.0.join("converted/Copy.scraft");
        reopened.execute("session.save_copy", &json!({"path": converted, "format": "wav", "bit_depth": 16})).unwrap();
        let converted = reopen(converted.to_str().unwrap());
        assert!(converted.session().sources.iter().all(|src| super::super::native_source::digest(converted.session(), src.id).is_none()));
    }

    #[test]
    fn native_import_refuses_resampling_and_does_not_save_replaced_audio() {
        use craft_audio::{BitDepth, EncodeFormat, EncodeOptions};
        let scratch = Scratch::new("native-import-errors");
        let path = |name: &str| scratch.0.join(name);
        let write = |path: &Path, rate, sample| {
            let audio = AudioBuffer { sample_rate: rate, channels: vec![vec![sample; 512]] };
            let bytes = craft_audio::encode(&audio, &EncodeOptions::new(EncodeFormat::Wav).with_bit_depth(BitDepth::Int16)).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        let different_rate = path("Different rate.wav");
        write(&different_rate, 44_100, 0.25);
        let mut engine = Engine::default();
        let rejected = engine.execute("file.import_audio", &json!({"path": different_rate, "preserve_native": true})).unwrap_err().to_string();
        assert!(rejected.contains("44100 Hz") && rejected.contains("48000 Hz"));
        assert!(engine.session().sources.is_empty());
        for name in ["Stable.wav", "Changed.wav"] {
            let source = path(name);
            write(&source, 48_000, 0.25);
            engine.execute("file.import_audio", &json!({"path": source, "preserve_native": true})).unwrap();
        }
        write(&path("Changed.wav"), 48_000, -0.25);
        let destination = path("copy/Failed.scraft");
        let refused = engine.execute("session.save_as", &json!({"path": destination})).unwrap_err().to_string();
        assert!(refused.contains("differs from the imported file"));
        assert!(!destination.exists());
        assert!(!path("copy/Audio Files").exists(), "the preceding native copy was rolled back");
        assert!(engine.path.is_none() && engine.is_dirty());
    }

    #[test]
    fn session_copy_keeps_compatible_ordinary_import_bytes_and_embedded_metadata() {
        use craft_audio::{BitDepth, BwfInfo, EncodeFormat, EncodeOptions};
        let scratch = Scratch::new("copy-compatible-ordinary-import");
        let originals = scratch.0.join("originals");
        std::fs::create_dir(&originals).unwrap();
        let mut engine = Engine::default();
        let mut fixtures = Vec::new();
        for (name, level, timestamp) in [("Tone", 0.25, 99_000), ("Voice", -0.375, 101_000)] {
            let path = originals.join(format!("{name}.wav"));
            let audio = AudioBuffer { sample_rate: 48_000, channels: vec![vec![level; 1024]] };
            let opts = EncodeOptions::new(EncodeFormat::Wav)
                .with_bit_depth(BitDepth::Int16)
                .with_bwf(BwfInfo::default().with_time_reference(timestamp).with_description("Generated copy test"));
            let bytes = craft_audio::encode(&audio, &opts).unwrap();
            std::fs::write(&path, &bytes).unwrap();
            engine.execute("file.import_audio", &json!({"path": path, "at": timestamp})).unwrap();
            fixtures.push((bytes, level, timestamp));
        }
        let dest = scratch.0.join("copy/Copy.scraft");
        engine.execute("session.save_copy", &json!({"path": dest})).unwrap();
        assert!(engine.path.is_none() && engine.is_dirty());
        std::fs::rename(originals, scratch.0.join("offline")).unwrap();
        let copied = reopen(dest.to_str().unwrap());
        for (src, (bytes, level, timestamp)) in copied.session().sources.iter().zip(fixtures) {
            let file = dest.parent().unwrap().join(&src.path);
            let contents = std::fs::read(file).unwrap();
            assert_eq!(contents, bytes, "the copied file, including its BWF metadata, is identical");
            let info = craft_audio::probe(&contents, Some("wav")).unwrap();
            assert_eq!(info.bwf.unwrap().time_reference, timestamp);
            assert_eq!(copied.session().clips_using(src.id).next().unwrap().start, timestamp as i64);
            assert_eq!(copied.session().pool.get(src.id).unwrap().buffer.channels[0][0], level);
        }
        let rendered = soundcraft_mix::render_range(copied.session(), Range::new(98_000, 103_000), 256);
        assert!(rendered[0][1200] > 0.0);
        assert!(rendered[0][3200] < 0.0);
    }

    #[test]
    fn portable_session_copy_keeps_duplicate_names_in_separate_source_trees() {
        use craft_audio::{BitDepth, EncodeFormat, EncodeOptions};
        let scratch = Scratch::new("copy-source-folders");
        let originals = scratch.0.join("external-media");
        let mut fixtures = Vec::new();
        let mut engine = Engine::default();
        for (tree, level, preserve_native) in [("First team", 0.375, false), ("Second team", -0.25, true)] {
            let folder = originals.join(tree).join("Day 2");
            std::fs::create_dir_all(&folder).unwrap();
            let input = folder.join("Interview.wav");
            let audio = AudioBuffer { sample_rate: 48_000, channels: vec![vec![level; 1024]] };
            let bytes = craft_audio::encode(&audio, &EncodeOptions::new(EncodeFormat::Wav).with_bit_depth(BitDepth::Int16)).unwrap();
            std::fs::write(&input, &bytes).unwrap();
            engine.execute("file.import_audio", &json!({"path": input, "preserve_native": preserve_native})).unwrap();
            fixtures.push((tree, level, bytes));
        }
        let copy = scratch.0.join("copy");
        let dest = copy.join("Interview.scraft");
        engine.execute("session.save_copy", &json!({"path": dest, "preserve_folders": true})).unwrap();
        let moved = scratch.0.join("moved-copy");
        std::fs::rename(&copy, &moved).unwrap();
        std::fs::rename(&originals, scratch.0.join("offline-originals")).unwrap();
        let mut copied = reopen(moved.join("Interview.scraft").to_str().unwrap());
        copied.execute("session.save", &json!({})).unwrap();
        for (src, (tree, level, bytes)) in copied.session().sources.iter().zip(fixtures) {
            assert_eq!(src.path, format!("Audio Files/{tree}/Day 2/Interview.wav"));
            assert_eq!(std::fs::read(moved.join(&src.path)).unwrap(), bytes);
            assert_eq!(copied.session().pool.get(src.id).unwrap().buffer.channels[0][0], level);
        }
    }

    #[test]
    fn range_copy_keeps_absolute_timing_alternate_playlists_and_full_linked_media() {
        let scratch = Scratch::new("copy-timeline-range");
        let originals = scratch.0.join("original");
        std::fs::create_dir(&originals).unwrap();
        let mut engine = Engine::default();
        let movie = import_picture(&mut engine, &originals.join("Picture.mov"), 4, 2000);
        let s = engine.session_mut();
        s.timecode_start = 1_728_000;
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Dialogue"));
        let source = |s: &mut Session, name: &str, level| {
            add_source(s, name, AudioBuffer { sample_rate: 48_000, channels: vec![vec![level; 16_384]] }, None, FileFormat::Wav)
        };
        let first = source(s, "First", 0.5);
        let second = source(s, "Second", -0.25);
        let omitted = source(s, "Outside", 0.125);
        let active = Clip::audio(s.new_clip_id(), "Active", first, 1024, 1000, 8192);
        let alternate = Clip::audio(s.new_clip_id(), "Alternate", second, 512, 4096, 4096);
        let outside = Clip::audio(s.new_clip_id(), "Outside", omitted, 0, 8192, 512);
        let dialogue = s.track_mut(track).unwrap();
        dialogue.playlists[0].clips.push(active.clone());
        let mut other = soundcraft_model::Playlist::new("Alternate");
        other.clips.extend([alternate.clone(), outside]);
        dialogue.playlists.push(other);
        let original = originals.join("Original.scraft");
        engine.execute("session.save_as", &json!({"path": original})).unwrap();
        let current = engine.session_arc();
        let destination = scratch.0.join("range/Range.scraft");
        assert!(engine.execute("session.save_copy", &json!({"path": destination, "start": 2048, "end": 2048})).is_err());
        assert!(!destination.exists());
        engine.execute("session.save_copy", &json!({"path": destination, "start": 2048, "end": 6144})).unwrap();
        assert_eq!(engine.path.as_deref(), original.to_str());
        assert!(Arc::ptr_eq(&current, &engine.session_arc()));
        std::fs::rename(originals, scratch.0.join("offline-original")).unwrap();

        let copy = reopen(destination.to_str().unwrap());
        let s = copy.session();
        assert_eq!(s.timecode_start, current.timecode_start);
        assert_eq!(s.edit.selection, Range::new(2048, 6144));
        let track = s.track(track).unwrap();
        assert_eq!(track.active_playlist, 0);
        assert_eq!(track.playlists.len(), 2);
        assert_eq!(track.playlists[1].name, "Alternate");
        assert!(track.playlists.iter().all(|playlist| playlist.clips.len() == 1));
        let first_clip = &track.playlists[0].clips[0];
        let second_clip = &track.playlists[1].clips[0];
        assert_eq!((first_clip.id, first_clip.start, first_clip.end(), first_clip.source_offset()), (active.id, 2048, 6144, 2072));
        assert_eq!((second_clip.id, second_clip.start, second_clip.end(), second_clip.source_offset()), (alternate.id, 4096, 6144, 512));
        assert!(s.source(omitted).is_none());
        for id in [first, second] {
            let source = s.source(id).unwrap();
            let path = destination.parent().unwrap().join(&source.path);
            let info = craft_audio::probe(&std::fs::read(path).unwrap(), Some("wav")).unwrap();
            assert_eq!((source.frames, info.frames), (16_384, 16_384));
        }
        let picture = s.all_clips().find(|clip| clip.is_video()).unwrap();
        assert_eq!((picture.start, picture.end(), picture.source_offset()), (2048, 6144, 48));
        let picture_path = Path::new(&s.videos[0].path);
        assert!(picture_path.starts_with(destination.parent().unwrap().join("Video Files")));
        assert_eq!(std::fs::read(picture_path).unwrap(), movie);
    }

    #[test]
    fn active_playlists_copy_opens_without_the_source_project_or_alternate_audio() {
        let scratch = Scratch::new("copy-active-playlists");
        let original_dir = scratch.0.join("original");
        let original = original_dir.join("Original.scraft");
        let destination = scratch.0.join("active/Active.scraft");
        let mut engine = Engine::default();
        let session = engine.session_mut();
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Dialogue"));
        let source = |s: &mut Session, name, level| {
            add_source(s, name, AudioBuffer { sample_rate: 48_000, channels: vec![vec![level; 4096]] }, None, FileFormat::Wav)
        };
        let unused = source(session, "First take", 0.25);
        let shared = source(session, "Second take", -0.5);
        let first = Clip::audio(session.new_clip_id(), "First take", unused, 0, 1024, 2048);
        let other = Clip::audio(session.new_clip_id(), "Shared excerpt", shared, 0, 4096, 512);
        let current = Clip::audio(session.new_clip_id(), "Second take", shared, 512, 1024, 2048);
        let mut selected = soundcraft_model::Playlist::new("Selected take");
        selected.clips.push(current.clone());
        let dialogue = session.track_mut(track).unwrap();
        dialogue.playlists[0].clips.extend([first.clone(), other]);
        dialogue.playlists.push(selected.clone());
        engine.execute("track.playlist_select", &json!({"track": track, "index": 1})).unwrap();
        engine.execute("track.designate_target_playlist", &json!({"track": track})).unwrap();

        engine.execute("session.save_as", &json!({"path": original})).unwrap();
        engine.execute("session.set_metadata", &json!({"title": "In progress"})).unwrap();
        let before = engine.session_arc();
        engine.execute("session.save_copy", &json!({"path": destination, "active_playlists_only": true})).unwrap();
        assert_eq!(engine.path.as_deref(), original.to_str());
        assert!(Arc::ptr_eq(&before, &engine.session_arc()));
        assert!(engine.is_dirty() && engine.can_undo());

        let saved = reopen(original.to_str().unwrap());
        assert_eq!(saved.session().track(track).unwrap().playlists, before.track(track).unwrap().playlists);
        assert!(saved.session().pool.contains(unused));
        std::fs::rename(original_dir, scratch.0.join("offline-original")).unwrap();

        let copy = reopen(destination.to_str().unwrap());
        let session = copy.session();
        let dialogue = session.track(track).unwrap();
        assert_eq!(dialogue.playlists, [selected]);
        assert_eq!(dialogue.clips(), &[current]);
        assert_eq!(session.edit.values[&format!("playlist.target.{}", track.0)], 0.0);
        assert!(!session.edit.values.contains_key(&format!("playlist.recent.{}", track.0)));
        assert!(session.find_clip(first.id).is_none());
        assert!(session.source(unused).is_none());
        assert_eq!(session.pool.get(shared).unwrap().buffer.channels[0][0], -0.5);
        let audio_dir = destination.parent().unwrap().join("Audio Files");
        assert_eq!(std::fs::read_dir(audio_dir).unwrap().count(), 1);
    }

    #[test]
    fn an_active_playlists_copy_can_restore_a_pitch_corrected_take() {
        let scratch = Scratch::new("copy-active-pitch-original");
        let mut source = with_take(0.5);
        let track = &source.session().tracks[0];
        let track_id = track.id;
        let original_source = track.clips()[0].source().unwrap();
        source.execute("track.playlist_duplicate", &json!({"track": track_id})).unwrap();
        let active_clip = source.session().track(track_id).unwrap().clips()[0].id;
        source.execute("clip.pitch_shift", &json!({"clips": [active_clip], "semitones": 3})).unwrap();
        for (name, settings) in [("Copy", json!({})), ("Compact", json!({"compact_handles_ms": 4.0}))] {
            let path = scratch.0.join(format!("{name}/{name}.scraft"));
            let mut params = settings;
            params["path"] = json!(path);
            params["active_playlists_only"] = json!(true);
            source.execute("session.save_copy", &params).unwrap();

            let mut copy = reopen(path.to_str().unwrap());
            let (_, clip) = copy.session().find_clip(active_clip).unwrap();
            assert_ne!(clip.source(), Some(original_source));
            copy.execute("clip.pitch_shift", &json!({"clips": [active_clip], "semitones": 0})).unwrap();
            assert_eq!(copy.session().find_clip(active_clip).unwrap().1.source(), Some(original_source));
            assert_eq!(copy.session().pool.get(original_source).unwrap().buffer.channels[0][0], 0.5);
        }
    }

    #[test]
    fn compact_session_copy_reopens_disjoint_audio_with_handles_and_the_same_mix() {
        use soundcraft_model::source_timestamp::{clip_user_timestamp, set_source_user_timestamp};

        let scratch = Scratch::new("compact-session-copy");
        let original_dir = scratch.0.join("original");
        let original = original_dir.join("Original.scraft");
        let destination = scratch.0.join("compact/Compact.scraft");
        let mut engine = Engine::default();
        let session = engine.session_mut();
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Dialogue"));
        let signal = |period| (0..48_000).map(|frame| ((frame % period) - period / 2) as f32 / 512.0).collect::<Vec<_>>();
        let channels = vec![signal(215), signal(307)];
        let buffer = AudioBuffer { sample_rate: 48_000, channels: channels.clone() };
        let source = add_source(session, "Interview", buffer.clone(), None, FileFormat::Wav);
        let unused = add_source(session, "Unused", buffer, None, FileFormat::Wav);
        session.sources.iter_mut().find(|entry| entry.id == source).unwrap().time_reference = 2_000_000;
        set_source_user_timestamp(session, source, Some(-5_000));
        let mut first = Clip::audio(session.new_clip_id(), "First answer", source, 4_800, 2_000, 2_400);
        first.fade_in.len = 100;
        let second = Clip::audio(session.new_clip_id(), "Second answer", source, 24_000, 7_000, 1_200);
        let alternate = Clip::audio(session.new_clip_id(), "Other cut", source, 6_000, 2_100, 1_800);
        let dialogue = session.track_mut(track).unwrap();
        dialogue.playlists[0].clips.extend([first.clone(), second.clone()]);
        let mut alternate_playlist = soundcraft_model::Playlist::new("Alternate");
        alternate_playlist.clips.push(alternate.clone());
        dialogue.playlists.push(alternate_playlist);
        session.edit.selected_sources = vec![source, unused];
        engine.execute("session.save_as", &json!({"path": original})).unwrap();
        let prior = engine.session_arc();
        let render = |s: &Session| soundcraft_mix::render_clips(s, track, Range::new(0, 10_000));
        let expected = render(&prior);
        let full_media_bytes = std::fs::metadata(original_dir.join(&prior.source(source).unwrap().path)).unwrap().len();

        let report = engine.execute("session.save_copy", &json!({"path": destination, "compact_handles_ms": 10.0})).unwrap();
        assert_eq!(report["sources_compacted"], 1);
        assert!(report["source_frames_removed"].as_u64().unwrap() > 48_000);
        assert!(Arc::ptr_eq(&prior, &engine.session_arc()));
        let original = reopen(original.to_str().unwrap());
        assert_eq!(original.session().source(source).unwrap().frames, 48_000);
        assert!(original.session().pool.contains(unused));
        std::fs::rename(original_dir, scratch.0.join("offline-original")).unwrap();

        let copy = reopen(destination.to_str().unwrap());
        let session = copy.session();
        let dialogue = session.track(track).unwrap();
        let a = &dialogue.clips()[0];
        let b = &dialogue.clips()[1];
        let alt = &dialogue.playlists[1].clips[0];
        assert_eq!((a.id, a.start, a.fade_in, b.id, b.start, alt.id), (first.id, first.start, first.fade_in, second.id, second.start, alternate.id));
        assert_eq!(a.source(), alt.source());
        assert_ne!(a.source(), b.source());
        assert_eq!((a.source_offset(), b.source_offset(), alt.source_offset()), (480, 480, 1_680));
        assert_eq!(clip_user_timestamp(session, a), clip_user_timestamp(&prior, &first));
        assert_eq!(clip_user_timestamp(session, b), clip_user_timestamp(&prior, &second));
        assert!(!session.pool.contains(unused));
        assert_eq!(session.edit.selected_sources.len(), 2);
        assert_eq!(render(session), expected);

        let mut compacted_bytes = 0;
        for (clip, kept) in [(a, 4_320..8_280), (b, 23_520..25_680)] {
            let id = clip.source().unwrap();
            let source = session.source(id).unwrap();
            let audio = session.pool.get(id).unwrap();
            assert_eq!(source.time_reference, 2_000_000 + kept.start as u64);
            assert_eq!(audio.buffer.channels, channels.iter().map(|channel| channel[kept.clone()].to_vec()).collect::<Vec<_>>());
            compacted_bytes += std::fs::metadata(destination.parent().unwrap().join(&source.path)).unwrap().len();
        }
        assert!(compacted_bytes < full_media_bytes);
    }

    #[test]
    fn saved_default_bounce_folder_follows_the_project_after_a_move() {
        let scratch = Scratch::new("portable-bounce-folder");
        let original = scratch.0.join("Original");
        let moved = scratch.0.join("Moved");
        let path = original.join("Dialogue.scraft");
        let mut engine = with_take(0.5);
        assert!(engine.execute("file.bounce_mix", &json!({})).is_err());
        engine.execute("session.bounce_folder", &json!({"folder": "Deliverables/Review"})).unwrap();
        let before = engine.session_arc();
        for folder in ["../Outside", "Mix/.. /Outside", "/Absolute", "C:\\Absolute"] {
            assert!(engine.execute("session.bounce_folder", &json!({"folder": folder})).is_err());
            assert!(Arc::ptr_eq(&before, &engine.session_arc()));
        }
        save_session(&mut engine, path.to_str().unwrap()).unwrap();
        std::fs::rename(&original, &moved).unwrap();
        let path = moved.join("Dialogue.scraft");
        let mut engine = reopen(path.to_str().unwrap());
        assert_eq!(engine.execute("session.bounce_folder", &json!({})).unwrap()["folder"], "Deliverables/Review");

        #[cfg(unix)]
        {
            let outside = scratch.0.join("Outside");
            std::fs::create_dir(&outside).unwrap();
            std::os::unix::fs::symlink(&outside, moved.join("Deliverables")).unwrap();
            assert!(engine.execute("file.bounce_mix", &json!({})).is_err());
            assert!(!outside.join("Review").exists());
            std::fs::remove_file(moved.join("Deliverables")).unwrap();
        }

        let bounce = engine.execute("file.bounce_mix", &json!({"start": 0, "end": 4800, "dither": false})).unwrap();
        let output = moved.join("Deliverables/Review/Dialogue Bounce.wav");
        assert_eq!(bounce["path"], json!(output));
        let audio = craft_audio::probe(&std::fs::read(output).unwrap(), Some("wav")).unwrap();
        assert_eq!(audio.frames, 4800);
        assert!(!original.exists());

        let custom = scratch.0.join("Explicit.wav");
        let result = engine.execute("file.bounce_mix", &json!({"path": custom, "start": 0, "end": 32})).unwrap();
        assert_eq!(result["path"], json!(custom));
    }

    #[test]
    fn missing_audio_accepts_only_a_compatible_substitute_and_keeps_clip_offsets() {
        use craft_audio::{BitDepth, EncodeFormat, EncodeOptions};

        let scratch = Scratch::new("substitute-missing-audio");
        let encode = |rate, depth, format, level| {
            let buffer = AudioBuffer { sample_rate: rate, channels: vec![vec![level; 4096]] };
            craft_audio::encode(&buffer, &EncodeOptions::new(format).with_bit_depth(depth).with_dither(false)).unwrap()
        };
        for (name, format, depth, wrong_depth, native) in [
            ("Managed", EncodeFormat::Wav, BitDepth::Float32, BitDepth::Int32, false),
            ("Native", EncodeFormat::Aiff, BitDepth::Int24, BitDepth::Int16, true),
        ] {
            let dir = scratch.0.join(name);
            std::fs::create_dir(&dir).unwrap();
            let media_file = |stem| dir.join(format!("{stem}.{}", format.extension()));
            let input = media_file("Original");
            let wrong = media_file("Wrong bit depth");
            let wrong_rate = media_file("Wrong rate");
            let compatible = media_file("Compatible substitute");
            std::fs::write(&input, encode(48_000, depth, format, 0.5)).unwrap();
            std::fs::write(&wrong, encode(48_000, wrong_depth, format, -0.25)).unwrap();
            std::fs::write(&wrong_rate, encode(44_100, depth, format, -0.25)).unwrap();
            std::fs::write(&compatible, encode(48_000, depth, format, -0.375)).unwrap();
            let project = dir.join(format!("{name}.scraft"));
            let mut engine = Engine::default();
            engine.execute("file.import_audio", &json!({"path": input, "at": 1000, "preserve_native": native})).unwrap();
            engine.session_mut().tracks[0].playlists[0].clips[0].trim_start_to(1250);
            save_session(&mut engine, project.to_str().unwrap()).unwrap();
            let source = &engine.session().sources[0];
            let id = source.id;
            let file = dir.join(&source.path);
            let previous_identity = crate::io::native_source::digest(engine.session(), id).map(str::to_owned);
            let clip = engine.session().all_clips().next().unwrap().clone();
            std::fs::remove_file(file).unwrap();
            std::fs::remove_file(input).unwrap();
            assert_eq!(open_session(&mut engine, &project).unwrap().len(), 1);
            assert!(crate::io::can_substitute_audio(engine.session(), id));
            let before = engine.session_arc();
            for wrong in [&wrong, &wrong_rate] {
                let error = engine.execute("file.substitute_missing_audio", &json!({"path": wrong, "source": id})).unwrap_err().to_string();
                assert!(error.contains("match the saved container"), "{error}");
                assert!(Arc::ptr_eq(&before, &engine.session_arc()));
            }
            engine.execute("file.substitute_missing_audio", &json!({"path": compatible, "source": id})).unwrap();
            let new_identity = crate::io::native_source::digest(engine.session(), id).unwrap();
            assert_ne!(previous_identity.as_deref(), Some(new_identity));
            assert_eq!(engine.session().all_clips().next(), Some(&clip));
            assert_eq!(save_session(&mut engine, project.to_str().unwrap()).unwrap(), 0);
            let reopened = reopen(project.to_str().unwrap());
            assert_eq!(reopened.session().all_clips().next(), Some(&clip));
            assert_eq!(Path::new(&reopened.session().source(id).unwrap().path), compatible.as_path());
            let audio = reopened.session().pool.get(id).unwrap();
            assert!((audio.buffer.channels[0][250] + 0.375).abs() < 0.000_01);
        }
    }

    #[test]
    fn relink_finds_the_saved_audio_identity_after_rename_and_ignores_a_technical_match() {
        use craft_audio::{BitDepth, BwfInfo, EncodeFormat, EncodeOptions};

        let scratch = Scratch::new("relink-native-identity");
        let input = scratch.0.join("Input.wav");
        let project = scratch.0.join("Project/Project.scraft");
        let candidates = scratch.0.join("Moved media");
        std::fs::create_dir(&candidates).unwrap();
        let make_bwf = |reference, level| {
            let buffer = AudioBuffer { sample_rate: 48_000, channels: vec![vec![level; 4096]] };
            let options = EncodeOptions::new(EncodeFormat::Wav)
                .with_bit_depth(BitDepth::Int24)
                .with_dither(false)
                .with_bwf(BwfInfo::default().with_originator_reference(reference));
            craft_audio::encode(&buffer, &options).unwrap()
        };
        let wanted = make_bwf("Original take", 0.625);
        let decoy = make_bwf("Different take", -0.375);
        assert_eq!(wanted.len(), decoy.len());
        let expected = craft_audio::probe(&wanted, Some("wav")).unwrap();
        let other = craft_audio::probe(&decoy, Some("wav")).unwrap();
        assert_eq!(
            (expected.container, expected.sample_rate, expected.sample_format, expected.channels, expected.frames),
            (other.container, other.sample_rate, other.sample_format, other.channels, other.frames)
        );
        assert_ne!(expected.bwf, other.bwf);
        std::fs::write(&input, &wanted).unwrap();
        std::fs::write(candidates.join("A technical match.wav"), decoy).unwrap();

        let mut source = Engine::default();
        source.execute("file.import_audio", &json!({"path": input, "preserve_native": true, "at": 4000})).unwrap();
        source.session_mut().tracks[0].playlists[0].clips[0].trim_start_to(4600);
        save_session(&mut source, project.to_str().unwrap()).unwrap();
        let src = &source.session().sources[0];
        let id = src.id;
        let clip = source.session().all_clips().next().unwrap().clone();
        let original = project.parent().unwrap().join(&src.path);
        let renamed = candidates.join("Z renamed original.wav");
        std::fs::remove_file(input).unwrap();
        let hidden = scratch.0.join("Temporarily offline.wav");
        std::fs::rename(original, &hidden).unwrap();

        let mut opened = Engine::default();
        assert_eq!(open_session(&mut opened, &project).unwrap().len(), 1);
        assert!(crate::io::has_audio_identity(opened.session(), id));
        let params = json!({"dir": candidates, "source": id});
        let before = opened.session_arc();
        assert!(opened.execute("file.relink_audio_identity", &params).is_err());
        assert!(Arc::ptr_eq(&before, &opened.session_arc()));
        std::fs::rename(hidden, &renamed).unwrap();
        let accepted = opened.execute("file.relink_audio_identity", &params).unwrap();
        assert_eq!(accepted["path"], json!(renamed));
        assert_eq!(opened.session().all_clips().next(), Some(&clip));

        assert_eq!(save_session(&mut opened, project.to_str().unwrap()).unwrap(), 0);
        let reopened = reopen(project.to_str().unwrap());
        assert_eq!(reopened.session().all_clips().next(), Some(&clip));
        assert_eq!(Path::new(&reopened.session().source(id).unwrap().path), renamed.as_path());
        let rendered = soundcraft_mix::render_clips(reopened.session(), reopened.session().tracks[0].id, Range::new(4600, 4632));
        assert_eq!(rendered[0].len(), 32);
        assert!(rendered[0].iter().all(|sample| (*sample - 0.625).abs() < 0.000_01));
        assert_eq!(std::fs::read(renamed).unwrap(), wanted);
    }

    #[test]
    fn opening_a_session_reports_and_exports_missing_plugins_without_changing_slots() {
        use soundcraft_model::Insert;

        let scratch = Scratch::new("missing-plugins-report");
        let path = scratch.0.join("Source/Source.scraft");
        let mut source = Engine::default();
        let session = source.session_mut();
        let audio = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Dialogue"));
        let synth = session.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Keys"));
        let mut unavailable_eq = Insert::new("fixture_unavailable_effect");
        unavailable_eq.params.insert("threshold".to_owned(), -8.5);
        unavailable_eq.state = Some("Y3VzdG9tIGZpeHR1cmU=".to_owned());
        unavailable_eq.bypass = true;
        unavailable_eq.preset = "Fixture preset".to_owned();
        let dialogue = session.track_mut(audio).unwrap();
        dialogue.mixer.inserts[0] = Some(Insert::new("compressor"));
        dialogue.mixer.inserts[2] = Some(unavailable_eq.clone());
        let mut unavailable_instrument = Insert::new("fixture_unavailable_instrument");
        unavailable_instrument.params.insert("release".to_owned(), 0.45);
        unavailable_instrument.active = false;
        session.track_mut(synth).unwrap().instrument = Some(unavailable_instrument.clone());
        save_session(&mut source, path.to_str().unwrap()).unwrap();

        let expected = json!([
            {"plugin_id": "fixture_unavailable_effect", "track_id": audio, "track_name": "Dialogue", "slot": "C"},
            {"plugin_id": "fixture_unavailable_instrument", "track_id": synth, "track_name": "Keys", "slot": "instrument"},
        ]);
        let mut engine = Engine::default();
        let opened = engine.execute("session.open", &json!({"path": path})).unwrap();
        assert_eq!(opened["missing"], json!([]));
        assert_eq!(opened["missing_plugins"], expected);
        assert_eq!(engine.execute("session.missing_plugins", &json!({})).unwrap()["missing_plugins"], expected);
        let current = engine.session_arc();
        let report_path = scratch.0.join("Missing Plugins.json");
        let report = engine.execute("session.export_missing_plugins", &json!({"path": report_path})).unwrap();
        assert_eq!(report["missing_plugins"], 2);
        let bytes = std::fs::read(&report_path).unwrap();
        let exported: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(exported["missing_plugins"], expected);
        assert!(engine.execute("session.export_missing_plugins", &json!({"path": report_path})).is_err());
        assert_eq!(std::fs::read(report_path).unwrap(), bytes);
        assert!(Arc::ptr_eq(&current, &engine.session_arc()));

        let saved = scratch.0.join("Saved/Saved.scraft");
        save_session(&mut engine, saved.to_str().unwrap()).unwrap();
        let reopened = engine.execute("session.open", &json!({"path": saved})).unwrap();
        assert_eq!(reopened["missing_plugins"], expected);
        let dialogue = engine.session().track(audio).unwrap();
        assert_eq!(dialogue.mixer.inserts[0].as_ref().unwrap().plugin, "compressor");
        assert_eq!(dialogue.mixer.inserts[2], Some(unavailable_eq));
        assert_eq!(engine.session().track(synth).unwrap().instrument, Some(unavailable_instrument));
    }

    #[test]
    fn session_data_previews_name_matches_and_imports_only_the_approved_destinations() {
        let scratch = Scratch::new("match-import-tracks");
        let path = scratch.0.join("Donor/Donor.scraft");
        let mut donor = Engine::default();
        let session = donor.session_mut();
        let mut unapproved_media = None;
        for (name, level) in [("Voice", 0.25), ("drums", 0.5), ("Lead", 0.75), ("Skipped", 0.125)] {
            let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(name));
            let source = add_source(session, name, AudioBuffer { sample_rate: 48_000, channels: vec![vec![level; 2048]] }, None, FileFormat::Wav);
            let clip = Clip::audio(session.new_clip_id(), name, source, 100, 550, 900);
            crate::edit::place_clip(session, track, clip);
            if name == "Skipped" {
                unapproved_media = Some(source);
            }
        }
        save_session(&mut donor, path.to_str().unwrap()).unwrap();
        let unapproved = donor.session().source(unapproved_media.unwrap()).unwrap();
        std::fs::remove_file(path.parent().unwrap().join(&unapproved.path)).unwrap();

        let mut destination = Engine::default();
        let session = destination.session_mut();
        let existing = add_source(session, "Existing", AudioBuffer { sample_rate: 48_000, channels: vec![vec![-0.5; 2048]] }, None, FileFormat::Wav);
        for name in ["Voice", "VOICE", "Drums", "LEAD", "lead", "Room"] {
            let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(name));
            let clip = Clip::audio(session.new_clip_id(), "Existing", existing, 0, 0, 2048);
            crate::edit::place_clip(session, track, clip);
            session.track_mut(track).unwrap().mixer.volume_db = -3.0;
        }
        let wrong_width = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Stereo"));
        let before = destination.session_arc();
        let preview = destination.execute("file.session_import_matches", &json!({"path": path})).unwrap();
        assert!(Arc::ptr_eq(&before, &destination.session_arc()));
        let rows = preview["matches"].as_array().unwrap();
        assert_eq!(rows.iter().map(|row| row["status"].as_str().unwrap()).collect::<Vec<_>>(), ["exact", "approximate", "ambiguous", "unmatched"]);
        assert_eq!(rows[0]["candidates"].as_array().unwrap().len(), 1);
        assert_eq!(rows[2]["candidates"].as_array().unwrap().len(), 2);
        let ambiguous = rows[2]["candidates"].as_array().unwrap().iter().find(|candidate| candidate["name"] == "lead").unwrap();
        let approved = json!([
            {"source": rows[0]["source"], "destination": rows[0]["candidates"][0]["id"]},
            {"source": rows[1]["source"], "destination": rows[1]["candidates"][0]["id"]},
            {"source": rows[2]["source"], "destination": ambiguous["id"]},
        ]);
        for invalid in [wrong_width.0, approved[0]["destination"].as_u64().unwrap()] {
            let mut rows = approved.clone();
            rows[1]["destination"] = json!(invalid);
            assert!(destination.execute("file.import_session_data", &json!({"path": path, "track_map": rows})).is_err());
            assert!(Arc::ptr_eq(&before, &destination.session_arc()));
        }

        let applied = destination.execute("file.import_session_data", &json!({"path": path, "track_map": approved})).unwrap();
        assert_eq!(applied["tracks"], json!([approved[0]["destination"], approved[1]["destination"], approved[2]["destination"]]));
        let session = destination.session();
        assert_eq!(session.tracks.len(), before.tracks.len());
        for (name, level) in [("Voice", 0.25), ("Drums", 0.5), ("lead", 0.75)] {
            let target = session.track_by_name(name).unwrap();
            let prior = before.track_by_name(name).unwrap();
            assert_eq!(target.id, prior.id);
            assert_eq!(target.mixer, prior.mixer);
            let clip = &target.clips()[0];
            assert_eq!((clip.start, clip.source_offset(), clip.length), (550, 100, 900));
            assert_eq!(session.pool.get(clip.source().unwrap()).unwrap().buffer.channels[0][0], level);
        }
        for unchanged in ["VOICE", "LEAD", "Room", "Stereo"] {
            assert_eq!(session.track_by_name(unchanged), before.track_by_name(unchanged));
        }
        destination.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(destination.session().tracks, before.tracks);
        assert_eq!(destination.session().sources, before.sources);
    }

    #[test]
    fn session_data_preserves_imported_playlist_groups_without_linking_unrelated_tracks() {
        let scratch = Scratch::new("import-playlist-groups");
        let path = scratch.0.join("Donor/Donor.scraft");
        let mut donor = Engine::default();
        let donor_names = ["Donor A", "Donor B", "Donor C"];
        for name in donor_names {
            donor.execute("track.new", &json!({"name": name, "format": "mono"})).unwrap();
        }
        donor
            .execute(
                "track.group",
                &json!({
                    "tracks": donor_names, "name": "Take group", "playlists": true, "edit": false, "mix": true,
                    "send_levels": [0], "insert_params": [1],
                }),
            )
            .unwrap();
        donor.execute("track.playlist_new", &json!({"tracks": donor_names})).unwrap();
        let session = donor.session_mut();
        let source = add_source(session, "Three takes", AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.5; 4800]] }, None, FileFormat::Wav);
        for (index, name) in donor_names.into_iter().enumerate() {
            let take = Clip::audio(session.new_clip_id(), name, source, index as i64 * 480, 0, 480);
            let track = session.track_by_name(name).unwrap().id;
            session.track_mut(track).unwrap().playlists[1].clips.push(take);
        }
        donor.execute("track.playlist_select", &json!({"track": "Donor A", "index": 0})).unwrap();
        assert!(donor.session().tracks.iter().all(|track| track.active_playlist == 0));
        save_session(&mut donor, path.to_str().unwrap()).unwrap();

        let mut destination = Engine::default();
        let unrelated = ["Room", "Donor C"];
        for name in unrelated {
            destination.execute("track.new", &json!({"name": name, "format": "mono"})).unwrap();
        }
        destination.execute("track.group", &json!({"tracks": unrelated, "name": "Take group", "playlists": true})).unwrap();
        destination.execute("track.playlist_new", &json!({"tracks": unrelated})).unwrap();
        destination.execute("track.playlist_select", &json!({"track": "Room", "index": 0})).unwrap();
        let existing = destination.session().groups[0].clone();
        destination.execute("file.import_session_data", &json!({"path": path, "tracks": ["Donor A", "Donor B"]})).unwrap();
        let session = destination.session();
        let a = session.track_by_name("Donor A").unwrap().id;
        let b = session.track_by_name("Donor B").unwrap().id;
        assert_eq!(session.groups.len(), 2);
        assert_eq!(session.groups[0], existing);
        let imported = &session.groups[1];
        assert_ne!(imported.id, existing.id);
        assert_ne!(imported.name, existing.name);
        assert_ne!(imported.letter, existing.letter);
        assert_eq!(imported.members, [a, b]);
        assert_eq!(imported.attributes, donor.session().groups[0].attributes);
        let group = imported.id;

        let destination_path = scratch.0.join("Destination/Destination.scraft");
        save_session(&mut destination, destination_path.to_str().unwrap()).unwrap();
        let mut reopened = reopen(destination_path.to_str().unwrap());
        reopened.execute("track.playlist_select", &json!({"track": a.0, "index": 1})).unwrap();
        let session = reopened.session();
        let sibling = session.track(b).unwrap();
        assert_eq!(sibling.active_playlist, 1);
        assert_eq!(sibling.clips()[0].source_offset(), 480);
        assert!(unrelated.iter().all(|name| session.track_by_name(name).unwrap().active_playlist == 0));
        reopened.execute("track.group_toggle", &json!({"group": group.0})).unwrap();
        reopened.execute("track.playlist_select", &json!({"track": a.0, "index": 0})).unwrap();
        assert_eq!(reopened.session().track(b).unwrap().active_playlist, 1);
        reopened.execute("track.group_modify", &json!({"group": group.0, "playlists": false})).unwrap();
        let attributes = &reopened.session().group(group).unwrap().attributes;
        assert!(attributes.iter().any(|attr| attr == soundcraft_model::SEND_LEVEL_GROUP_ATTRIBUTES[0]));
        assert!(attributes.iter().any(|attr| attr == soundcraft_model::INSERT_PARAM_GROUP_ATTRIBUTES[1]));
        assert!(!attributes.iter().any(|attr| attr == soundcraft_model::GROUP_PLAYLIST_ATTRIBUTE));
    }

    #[test]
    fn session_data_imports_only_the_chosen_marker_ruler_at_the_requested_offset() {
        use soundcraft_model::MarkerKind;

        let scratch = Scratch::new("import-marker-rulers");
        let path = scratch.0.join("Donor/Donor.scraft");
        let mut donor = with_take(0.75);
        let session = donor.session_mut();
        let track = session.tracks[0].id;
        let selected = session.add_marker("Donor selection", MarkerKind::Selection, 4800, 9600);
        let unselected = session.add_marker("Donor other ruler", MarkerKind::Marker, 2400, 2400);
        let track_marker = session.add_marker("Donor track marker", MarkerKind::Marker, 7200, 7200);
        for marker in &mut session.markers {
            if marker.id == selected {
                marker.ruler = 2;
                marker.comments = "Room tone".to_owned();
                marker.color = Some([80, 120, 180]);
            } else if marker.id == unselected {
                marker.ruler = 3;
            } else if marker.id == track_marker {
                marker.ruler = 2;
                marker.track = Some(track);
            }
        }
        save_session(&mut donor, path.to_str().unwrap()).unwrap();
        let audio = &donor.session().sources[0].path;
        std::fs::remove_file(path.parent().unwrap().join(audio)).unwrap();

        let mut destination = Engine::default();
        destination.execute("session.new", &json!({"sample_rate": 44_100})).unwrap();
        let session = destination.session_mut();
        session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Destination"));
        session.add_marker("Keep on ruler 1", MarkerKind::Marker, 100, 100);
        let other = session.add_marker("Keep on ruler 3", MarkerKind::Marker, 900, 900);
        session.markers.iter_mut().find(|marker| marker.id == other).unwrap().ruler = 3;
        let before = destination.session_arc();
        for invalid in [json!({"path": path, "marker_rulers": [6]}), json!({"path": path, "marker_rulers": [2], "marker_offset": i64::MAX})] {
            assert!(destination.execute("file.import_session_data", &invalid).is_err());
            assert!(Arc::ptr_eq(&before, &destination.session_arc()));
        }
        let returned =
            destination.execute("file.import_session_data", &json!({"path": path, "marker_rulers": [2], "marker_offset": "-400"})).unwrap();
        let after = destination.session();
        assert_eq!(returned["tracks"], json!([]));
        assert_eq!(returned["sources"], 0);
        assert_eq!(after.tracks, before.tracks);
        assert_eq!(after.sources, before.sources);
        assert_eq!(after.markers.len(), before.markers.len() + 1);
        assert!(before.markers.iter().all(|marker| after.markers.contains(marker)));
        let imported = after.markers.iter().find(|marker| marker.name == "Donor selection").unwrap();
        assert_eq!(returned["markers"], json!([imported.id]));
        assert_ne!(imported.id, other);
        assert_eq!((imported.ruler, imported.start, imported.end, imported.kind), (2, 4010, 8420, MarkerKind::Selection));
        assert_eq!(imported.comments, "Room tone");
        assert_eq!(imported.color, Some([80, 120, 180]));
        assert!(after.edit.rulers.iter().any(|name| name == "markers2"));
        destination.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(destination.session().markers, before.markers);
    }

    #[test]
    fn session_data_overlays_only_covered_material_on_the_active_playlist() {
        use soundcraft_model::{AutoParam, Playlist};
        use soundcraft_time::FrameRate;

        let scratch = Scratch::new("overlay-donor-playlist");
        let path = scratch.0.join("Donor/Donor.scraft");
        let mut donor = with_take(0.75);
        let session = donor.session_mut();
        let audio = session.sources[0].id;
        let alternate_audio =
            add_source(session, "Alternate", AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.125; 480]] }, None, FileFormat::Wav);
        let alternate_clip = Clip::audio(session.new_clip_id(), "Unused alternate", alternate_audio, 0, 0, 480);
        let mut second = Clip::audio(session.new_clip_id(), "Donor overlap", audio, 1000, 1100, 500);
        second.fade_in.len = 200;
        let track = &mut session.tracks[0];
        track.name = "Donor".to_owned();
        track.playlists[0].clips[0].trim_start_to(300);
        track.playlists[0].clips[0].trim_end_to(1300);
        track.playlists[0].clips[0].fade_out.len = 200;
        track.playlists[0].clips.push(second);
        let mut alternate = Playlist::new("Donor alternate");
        alternate.clips.push(alternate_clip);
        track.playlists.push(alternate);
        save_session(&mut donor, path.to_str().unwrap()).unwrap();
        let inactive = donor.session().source(alternate_audio).unwrap();
        std::fs::remove_file(path.parent().unwrap().join(&inactive.path)).unwrap();

        let mut destination = with_take(-0.25);
        let session = destination.session_mut();
        session.frame_rate = FrameRate::Fps30;
        session.edit.automation_follows_edit = true;
        let source = session.sources[0].id;
        let unused = Clip::audio(session.new_clip_id(), "Destination alternate", source, 250, 500, 900);
        let track = &mut session.tracks[0];
        track.name = "Destination".to_owned();
        track.mixer.volume_db = -1.5;
        track.lane_mut(&AutoParam::Volume).set_point(2000, -2.0);
        let mut alternate = Playlist::new("Destination alternate");
        alternate.clips.push(unused);
        track.playlists.push(alternate);
        let original = &mut track.playlists[0].clips[0];
        original.trim_start_to(200);
        original.start = 0;
        original.edit_locked = true;
        let params = json!({"path": path, "tracks": ["Donor"], "destination_track": "Destination", "playlist_mode": "overlay",
            "timecode_mapping": "specified", "destination_timecode": "00:00:00:01"});
        let locked = destination.session_arc();
        assert!(destination.execute("file.import_session_data", &params).unwrap_err().to_string().contains("locked"));
        assert!(Arc::ptr_eq(&locked, &destination.session_arc()));

        let track = &mut destination.session_mut().tracks[0];
        track.playlists[0].clips[0].edit_locked = false;
        let prior = track.clone();
        let imported = destination.execute("file.import_session_data", &params).unwrap();
        assert_eq!(imported["sources"], 1);
        let session = destination.session();
        let track = session.track(prior.id).unwrap();
        assert_eq!(session.tracks.len(), 1);
        assert_eq!(track.playlists[1], prior.playlists[1]);
        assert_eq!(track.mixer, prior.mixer);
        assert_eq!(track.automation, prior.automation);
        let clips = track.clips();
        let ends = clips.iter().map(|clip| (clip.start, clip.end(), clip.source_offset())).collect::<Vec<_>>();
        assert_eq!(ends, [(0, 1900, 200), (1900, 2900, 300), (2700, 3200, 1000), (3200, 4600, 3400)]);
        assert_eq!(clips[0].source(), Some(source));
        assert_eq!(clips[3].source(), Some(source));
        assert_eq!(clips[1].source(), clips[2].source());
        assert_eq!((clips[1].fade_out.len, clips[2].fade_in.len), (200, 200));
        let donor_sample = session.pool.get(clips[1].source().unwrap()).unwrap().buffer.channels[0][0];
        assert_eq!(donor_sample, 0.75);
        destination.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(destination.session().track(prior.id), Some(&prior));
    }

    #[test]
    fn session_data_import_can_replace_only_the_insert_chain() {
        use soundcraft_model::{AutoParam, Insert, Route, SendSlot};

        let scratch = Scratch::new("filter-track-attributes");
        let path = scratch.0.join("Donor/Donor.scraft");
        let mut donor = with_take(0.75);
        let track = &mut donor.session_mut().tracks[0];
        track.name = "Donor".to_owned();
        track.comments = "Donor notes".to_owned();
        let mut compressor = Insert::new("compressor");
        compressor.params.insert("threshold".to_owned(), -12.0);
        compressor.bypass = true;
        track.mixer.inserts[2] = Some(compressor);
        let inserts = track.mixer.inserts.clone();
        save_session(&mut donor, path.to_str().unwrap()).unwrap();
        let donor_media = &donor.session().sources[0].path;
        std::fs::remove_file(path.parent().unwrap().join(donor_media)).unwrap();

        let mut engine = with_take(-0.25);
        let session = engine.session_mut();
        let bus = session.add_bus("Cue", ChannelFormat::Mono);
        let target = &mut session.tracks[0];
        target.name = "Destination".to_owned();
        target.comments = "Destination notes".to_owned();
        target.mixer.output = Route::Bus(bus);
        target.mixer.sends[0] = Some(SendSlot::new(Route::Bus(bus)));
        target.mixer.inserts[0] = Some(Insert::new("room_reverb"));
        target.lane_mut(&AutoParam::Volume).set_point(1200, -6.0);
        let previous = target.clone();
        let before = engine.session_arc();

        let mut params = json!({"path": path, "tracks": ["Donor"], "destination_track": "Destination", "attributes": ["inserts", "unknown"]});
        assert!(engine.execute("file.import_session_data", &params).is_err());
        assert!(Arc::ptr_eq(&before, &engine.session_arc()));
        params["attributes"] = json!(["inserts"]);
        let result = engine.execute("file.import_session_data", &params).unwrap();
        assert_eq!(result["tracks"], json!([previous.id]));
        assert_eq!(result["sources"], 0);
        let after = engine.session();
        let mut expected = previous.clone();
        expected.mixer.inserts = inserts;
        assert_eq!(after.tracks, [expected]);
        assert_eq!(after.sources, before.sources);
        let id = before.sources[0].id;
        assert!(Arc::ptr_eq(after.pool.get(id).unwrap(), before.pool.get(id).unwrap()));
        engine.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(engine.session().tracks, [previous]);
    }

    #[test]
    fn session_data_replaces_selected_track_playlists_as_one_undo() {
        use soundcraft_model::{AutoParam, Playlist, Route};

        let scratch = Scratch::new("replace-donor-playlists");
        let path = scratch.0.join("Donor/Donor.scraft");
        let mut donor = with_take(0.75);
        let session = donor.session_mut();
        let alternate = Clip::audio(session.new_clip_id(), "Donor alternate clip", session.sources[0].id, 480, 960, 2400);
        let track = &mut session.tracks[0];
        track.name = "Donor dialogue".to_owned();
        let mut playlist = Playlist::new("Donor alternate");
        playlist.clips.push(alternate.clone());
        track.playlists.push(playlist);
        track.active_playlist = 1;
        track.mixer.volume_db = 1.0;
        save_session(&mut donor, path.to_str().unwrap()).unwrap();

        let mut existing = with_take(-0.25);
        let session = existing.session_mut();
        let other = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Stereo destination"));
        let track = &mut session.tracks[0];
        track.name = "Existing dialogue".to_owned();
        track.mixer.volume_db = -6.0;
        track.mixer.output = Route::None;
        track.lane_mut(&AutoParam::Volume).set_point(1500, -12.0);
        let previous = track.clone();
        let before = existing.session_arc();
        let incompatible = json!({"path": path, "tracks": ["Donor dialogue"], "destination_track": other.0});
        assert!(existing.execute("file.import_session_data", &incompatible).is_err());
        assert!(Arc::ptr_eq(&before, &existing.session_arc()));

        let params = json!({"path": path, "tracks": ["Donor dialogue"], "destination_track": previous.name});
        let result = existing.execute("file.import_session_data", &params).unwrap();
        assert_eq!(result["tracks"], json!([previous.id]));
        assert_eq!(existing.session().tracks.len(), before.tracks.len());
        assert_eq!(existing.session().track(other), before.track(other));
        let imported = existing.session().track(previous.id).unwrap();
        assert_eq!(imported.name, previous.name);
        assert_eq!(imported.mixer, previous.mixer);
        assert_eq!(imported.automation, previous.automation);
        assert_eq!(imported.active_playlist, 1);
        assert_eq!(imported.playlists.len(), 2);
        assert_eq!(imported.playlists[1].name, "Donor alternate");
        let clip = &imported.clips()[0];
        assert_eq!((clip.name.as_str(), clip.start, clip.source_offset(), clip.length), (alternate.name.as_str(), 960, 480, 2400));
        let audio = existing.session().pool.get(clip.source().unwrap()).unwrap();
        assert_eq!(audio.buffer.channels[0][0], 0.75);
        existing.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(existing.session().track(previous.id).unwrap(), &previous);
        assert_eq!(existing.session().sources, before.sources);

        let source = &donor.session().sources[0];
        std::fs::remove_file(path.parent().unwrap().join(&source.path)).unwrap();
        let before = existing.session_arc();
        assert!(existing.execute("file.import_session_data", &params).is_err());
        assert!(Arc::ptr_eq(&before, &existing.session_arc()));
    }

    #[test]
    fn session_data_maps_donor_timecode_with_all_playlists_and_automation_aligned() {
        use soundcraft_model::{AutoParam, Playlist};
        use soundcraft_time::{FrameRate, TimeFormat};

        let scratch = Scratch::new("map-donor-timecode");
        let path = scratch.0.join("Donor/Donor.scraft");
        let mut original = with_take(0.5);
        let session = original.session_mut();
        session.timecode_start = 12 * 48_000;
        session.frame_rate = FrameRate::Fps30;
        let alternate = Clip::audio(session.new_clip_id(), "Alternate take", session.sources[0].id, 425, 720, 1500);
        let track = &mut session.tracks[0];
        track.playlists[0].clips[0].trim_start_to(100);
        let mut playlist = Playlist::new("Alternate");
        playlist.clips.push(alternate);
        track.playlists.push(playlist);
        track.lane_mut(&AutoParam::Volume).set_point(200, -3.0);
        track.lane_mut(&AutoParam::Volume).set_point(900, -9.0);
        save_session(&mut original, path.to_str().unwrap()).unwrap();
        let donor = &original.session().tracks[0];

        for (mode, destination_start, specified, delta) in [
            ("relative", 10, None, 0),
            ("absolute", 10, None, 2 * 48_000),
            ("absolute", 14, None, -2 * 48_000),
            ("specified", 10, Some("00:00:15:00"), 5 * 48_000),
        ] {
            let mut engine = Engine::default();
            let session = engine.session_mut();
            session.timecode_start = destination_start * 48_000;
            session.frame_rate = FrameRate::Fps30;
            let mut params = json!({"path": path, "timecode_mapping": mode});
            if let Some(specified) = specified {
                params["destination_timecode"] = json!(specified);
            }
            engine.execute("file.import_session_data", &params).unwrap();
            let session = engine.session();
            let track = &session.tracks[0];
            assert_eq!(session.timecode_start, destination_start * 48_000);
            if mode == "absolute" {
                assert_eq!(session.format_position(delta, TimeFormat::Timecode), original.session().format_position(0, TimeFormat::Timecode));
            }
            assert_eq!(track.playlists.len(), 2);
            for (incoming, source) in track.playlists.iter().zip(&donor.playlists) {
                let clip = &incoming.clips[0];
                let original = &source.clips[0];
                assert_eq!((clip.start, clip.length, clip.source_offset()), (original.start + delta, original.length, original.source_offset()));
            }
            let lane = track.lane(&AutoParam::Volume).unwrap();
            assert_eq!((lane.points[0].at, lane.points[0].value), (200 + delta, -3.0));
            assert_eq!((lane.points[1].at, lane.points[1].value), (900 + delta, -9.0));
        }

        let mut engine = Engine::default();
        engine.session_mut().frame_rate = FrameRate::Fps25;
        let before = engine.session_arc();
        for p in [
            json!({"path": path, "timecode_mapping": "absolute"}),
            json!({"path": path, "timecode_mapping": "specified", "destination_timecode": "00:00:00:99"}),
        ] {
            assert!(engine.execute("file.import_session_data", &p).is_err());
            assert!(Arc::ptr_eq(&before, &engine.session_arc()));
        }
    }

    #[test]
    fn session_data_import_can_link_or_copy_donor_audio() {
        let scratch = Scratch::new("link-donor-audio");
        let donor_dir = scratch.0.join("Donor");
        let donor_path = donor_dir.join("Donor.scraft");
        let mut donor = with_take(0.5);
        let track = &mut donor.session_mut().tracks[0];
        track.playlists[0].clips[0].trim_start_to(480);
        save_session(&mut donor, donor_path.to_str().unwrap()).unwrap();
        let donor_source = &donor.session().sources[0];
        let donor_file = donor_dir.join(&donor_source.path);
        let clip_offsets = donor.session().all_clips().map(|clip| (clip.start, clip.source_offset(), clip.length)).collect::<Vec<_>>();

        let mut wrong_rate = Engine::default();
        wrong_rate.execute("session.new", &json!({"sample_rate": 44_100})).unwrap();
        let before = wrong_rate.session_arc();
        let err = wrong_rate.execute("file.import_session_data", &json!({"path": donor_path, "media": "link"})).unwrap_err();
        assert!(err.to_string().contains("requires 44100 Hz"), "{err}");
        assert!(Arc::ptr_eq(&before, &wrong_rate.session_arc()));

        let mut linked = Engine::default();
        let linked_dir = scratch.0.join("Linked");
        let linked_path = linked_dir.join("Linked.scraft");
        linked.execute("file.import_session_data", &json!({"path": donor_path, "media": "link"})).unwrap();
        assert_eq!(save_session(&mut linked, linked_path.to_str().unwrap()).unwrap(), 0);
        assert!(!linked_dir.join("Audio Files").exists());
        let reopened = reopen(linked_path.to_str().unwrap());
        let source = &reopened.session().sources[0];
        assert_eq!(Path::new(&source.path), donor_file.as_path());
        assert_eq!(reopened.session().all_clips().map(|clip| (clip.start, clip.source_offset(), clip.length)).collect::<Vec<_>>(), clip_offsets);
        assert_eq!(reopened.session().pool.get(source.id).unwrap().buffer.channels[0][0], 0.5);

        let mut copied = Engine::default();
        let copied_dir = scratch.0.join("Copied");
        let copied_path = copied_dir.join("Copied.scraft");
        copied.execute("file.import_session_data", &json!({"path": donor_path, "media": "copy"})).unwrap();
        assert_eq!(save_session(&mut copied, copied_path.to_str().unwrap()).unwrap(), 1);
        assert!(copied_dir.join(&copied.session().sources[0].path).is_file());

        let portable_path = scratch.0.join("Portable/Portable.scraft");
        linked.execute("session.save_copy", &json!({"path": portable_path})).unwrap();
        std::fs::rename(donor_dir, scratch.0.join("Moved Donor")).unwrap();
        let missing = open_session(&mut Engine::default(), &linked_path).unwrap();
        assert_eq!(missing.len(), 1);
        for path in [&copied_path, &portable_path] {
            let engine = reopen(path.to_str().unwrap());
            let source = &engine.session().sources[0];
            assert_eq!(engine.session().pool.get(source.id).unwrap().buffer.channels[0][0], 0.5);
        }
    }

    #[test]
    fn collecting_a_shared_external_source_preserves_playback_after_save_and_reopen() {
        let scratch = Scratch::new("collect-linked-audio");
        let donor_path = scratch.0.join("Donor/Donor.scraft");
        let mut donor = with_take(0.5);
        save_session(&mut donor, donor_path.to_str().unwrap()).unwrap();
        let original = super::super::audio_source_file(&donor, donor.session().sources[0].id).unwrap();
        let original_bytes = std::fs::read(&original).unwrap();

        let project = scratch.0.join("Project");
        let document = project.join("Project.scraft");
        let mut linked = Engine::default();
        linked.execute("file.import_session_data", &json!({"path": donor_path, "media": "link"})).unwrap();
        let source = linked.session().sources[0].id;
        let track = linked.session().tracks[0].id;
        linked.execute("clip.place_source", &json!({"source": source, "track": track, "at": 9600})).unwrap();
        linked.execute("session.save", &json!({"path": document})).unwrap();
        let mut linked = reopen(document.to_str().unwrap());
        let clips: Vec<_> = linked.session().all_clips().cloned().collect();
        assert_eq!(clips.len(), 2);
        assert!(clips.iter().all(|clip| clip.source() == Some(source)));

        let before = scratch.0.join("before.wav");
        linked.execute("file.bounce_mix", &json!({"path": before, "start": 0, "end": 14400, "dither": false})).unwrap();
        let media = project.join("Audio Files");
        std::fs::create_dir(&media).unwrap();
        let collision = media.join(original.file_name().unwrap());
        std::fs::write(&collision, b"previous media").unwrap();
        let params = json!({"source": source});
        let clean = linked.session_arc();
        let read_only = crate::file_access::AutomationRoots::new(&[&scratch.0], &[&scratch.0.join("Donor")]).unwrap();
        let denied = crate::file_access::confine(read_only.as_ref(), || linked.execute("file.collect_audio_source", &params));
        assert!(denied.is_err());
        assert!(Arc::ptr_eq(&clean, &linked.session_arc()));
        assert_eq!(std::fs::read_dir(&media).unwrap().count(), 1);

        assert!(super::super::can_collect_audio_source(&linked, source));
        let collected = linked.execute("file.collect_audio_source", &params).unwrap();
        let managed = super::super::audio_source_file(&linked, source).unwrap();
        assert_eq!(managed.parent(), Some(media.as_path()));
        assert_ne!(managed, collision);
        assert_eq!(collected["file"].as_str(), managed.to_str());
        assert_eq!(std::fs::read(&managed).unwrap(), original_bytes);
        assert_eq!(std::fs::read(&original).unwrap(), original_bytes);
        assert_eq!(std::fs::read(&collision).unwrap(), b"previous media");
        assert!(!super::super::can_collect_audio_source(&linked, source));
        linked.execute("session.save", &json!({})).unwrap();

        std::fs::rename(&original, original.with_extension("offline")).unwrap();
        let mut reopened = reopen(document.to_str().unwrap());
        assert_eq!(super::super::audio_source_file(&reopened, source).unwrap(), managed);
        assert_eq!(reopened.session().all_clips().cloned().collect::<Vec<_>>(), clips);
        let after = scratch.0.join("after.wav");
        reopened.execute("file.bounce_mix", &json!({"path": after, "start": 0, "end": 14400, "dither": false})).unwrap();
        let (_, output) = craft_audio::decode(&std::fs::read(&after).unwrap(), Some("wav")).unwrap();
        let (_, baseline) = craft_audio::decode(&std::fs::read(&before).unwrap(), Some("wav")).unwrap();
        assert_eq!(output.channels, baseline.channels);
        assert!(output.channels[0][2400].abs() > 0.1);
        assert!(output.channels[0][12000].abs() > 0.1);
    }

    #[test]
    fn range_automation_anchors_both_edges_and_import_preserves_surrounding_ramps() {
        use soundcraft_model::{AutoParam, AutomationPoint};

        let scratch = Scratch::new("range-automation");
        let path = scratch.0.join("Segment.scraft");
        let mut original = Engine::default();
        let session = original.session_mut();
        let id = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Source"));
        let track = session.track_mut(id).unwrap();
        for (param, points) in
            [(AutoParam::Volume, [(0, -12.0), (300, 0.0), (600, -12.0)]), (AutoParam::Pan(0), [(0, -0.75), (300, 0.0), (600, 0.75)])]
        {
            let lane = track.lane_mut(&param);
            for (at, value) in points {
                lane.set_point(at, value);
            }
        }
        let original_track = track.clone();
        original.execute("session.save_copy", &json!({"path": path, "start": 100, "end": 500})).unwrap();
        assert_eq!(original.session().track(id).unwrap(), &original_track);
        let mut saved = reopen(path.to_str().unwrap());
        for (lane, left, middle, right) in [(AutoParam::Volume, -8.0, 0.0, -8.0), (AutoParam::Pan(0), -0.5, 0.0, 0.5)] {
            assert_eq!(
                saved.session().track(id).unwrap().lane(&lane).unwrap().points,
                [AutomationPoint { at: 100, value: left }, AutomationPoint { at: 300, value: middle }, AutomationPoint { at: 500, value: right },]
            );
        }
        saved.execute("edit.select", &json!({"start": 200})).unwrap();
        saved.execute("session.save", &json!({})).unwrap();

        let mut destination = Engine::default();
        let session = destination.session_mut();
        let id = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Destination"));
        let track = session.track_mut(id).unwrap();
        for (param, points) in [
            (AutoParam::Volume, [(0, 4.0), (50, 2.0), (250, -5.0), (550, -10.0), (600, -8.0)]),
            (AutoParam::Pan(0), [(0, 0.25), (50, 0.5), (250, 0.9), (550, 0.0), (600, 0.125)]),
        ] {
            let lane = track.lane_mut(&param);
            for (at, value) in points {
                lane.set_point(at, value);
            }
        }
        let import = json!({"path": path, "automation_from": "Source", "automation_to": id.0});
        track.lane_mut(&AutoParam::Pan(0)).enabled = false;
        let disabled = destination.session_arc();
        assert!(destination.execute("file.import_session_data", &import).is_err());
        assert!(Arc::ptr_eq(&disabled, &destination.session_arc()));
        let track = destination.session_mut().track_mut(id).unwrap();
        track.lane_mut(&AutoParam::Pan(0)).enabled = true;
        let previous = track.clone();
        let result = destination.execute("file.import_session_data", &import).unwrap();
        assert_eq!(result["automation_lanes"], 2);
        assert_eq!(destination.session().tracks.len(), 1);
        let now = destination.session().track(id).unwrap();
        for (new, old) in now.automation.iter().zip(&previous.automation) {
            let source = original_track.lane(&new.param).unwrap();
            for at in 0..=620 {
                let expected = if (100..=500).contains(&at) { source } else { old }.value_at(at, 0.0);
                assert!((new.value_at(at, 0.0) - expected).abs() < 0.000_001, "{} at {}", new.param.label(), at);
            }
            assert!(old.points.iter().filter(|point| point.at < 100 || point.at > 500).all(|point| new.points.contains(point)));
        }
        destination.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(destination.session().track(id).unwrap(), &previous);
    }

    #[test]
    fn saved_audio_source_file_resolves_relative_media_and_reports_missing_files() {
        let dir = Scratch::new("source-file");
        let mut e = Engine::default();
        let s = e.session_mut();
        let rate = s.sample_rate.hz();
        let tone = AudioBuffer { sample_rate: rate, channels: vec![vec![0.1; 128]] };
        let id = add_source(s, "Signal.wav", tone, None, FileFormat::Wav);
        assert!(super::super::audio_source_file(&e, id).unwrap_err().contains("no saved file"));
        let session = dir.0.join("Sources.scraft");
        save_session(&mut e, session.to_str().unwrap()).unwrap();
        let source = super::super::audio_source_file(&e, id).unwrap();
        assert_eq!(source.parent(), Some(dir.0.join("Audio Files").as_path()));
        std::fs::remove_file(&source).unwrap();
        let error = super::super::audio_source_file(&e, id).unwrap_err();
        assert!(error.contains("unavailable"));
        assert!(error.contains(source.to_str().unwrap()));
    }

    #[test]
    fn probing_audio_source_reports_original_rate_and_length_after_import_and_trim() {
        let dir = Scratch::new("original-audio-properties");
        let path = dir.0.join("Original.wav");
        let input = AudioBuffer { sample_rate: 44_100, channels: vec![vec![0.1; 4_410]] };
        let bytes = craft_audio::encode(&input, &craft_audio::EncodeOptions::default()).unwrap();
        std::fs::write(&path, bytes).unwrap();

        let mut e = Engine::default();
        e.session_mut().sample_rate = soundcraft_time::SampleRate::HZ_48000;
        let result = e.execute("file.import_audio", &serde_json::json!({"path": path.to_str().unwrap()})).unwrap();
        let source = soundcraft_model::SourceId(result["imported"][0]["source"].as_u64().unwrap());
        let clip = soundcraft_model::ClipId(result["imported"][0]["clip"].as_u64().unwrap());
        e.execute("edit.trim_clip", &serde_json::json!({"clip": clip, "start": 1000, "end": 3000})).unwrap();

        let timeline = e.session().find_clip(clip).unwrap().1;
        assert_eq!((timeline.start, timeline.length), (1000, 2000));
        assert_eq!(e.session().source(source).unwrap().sample_rate, 48_000);
        let file = super::super::audio_source_file(&e, source).unwrap();
        assert_eq!(file, path);
        assert_eq!(
            super::super::probe_audio_file_properties(&file).unwrap(),
            super::super::AudioFileProperties { sample_rate: 44_100, channels: 1, frames: Some(4_410) }
        );
        std::fs::OpenOptions::new().write(true).open(&file).unwrap().set_len(super::super::MAX_SESSION_BYTES + 1).unwrap();
        assert!(super::super::probe_audio_file_properties(&file).unwrap_err().to_string().contains("too large to inspect"));
    }

    #[test]
    fn a_session_file_too_large_to_parse_is_refused_unread() {
        // #892: a session file is read whole and parsed; past the cap it is refused by its size.
        // The file's length is set, not written, so it takes no time or space to make.
        let dir = Scratch::new("huge-session");
        let path = dir.0.join("Huge.scraft");
        std::fs::File::create(&path).unwrap().set_len(crate::io::MAX_SESSION_BYTES + 1).unwrap();
        let mut e = crate::demo::demo_engine();
        let err = open_session(&mut e, &path).unwrap_err().to_string();
        assert_eq!(err, format!("{} is too large to open (over 256 MiB)", path.display()));
        assert_eq!(e.session().tracks.len(), crate::demo::demo_engine().session().tracks.len());
        let err = e.execute("file.import_session_data", &json!({"path": path.to_string_lossy()})).unwrap_err().to_string();
        assert!(err.contains("too large to open"), "{err}");
    }

    #[test]
    fn a_session_too_large_to_open_is_not_saved_and_leaves_nothing_behind() {
        // #892: what SoundCraft saves, it opens again. A refused save writes no audio and no
        // session; the limit is lowered for this test so a small session reaches it.
        let dir = Scratch::new("refused-save");
        let path = |p: &str| dir.0.join(p).to_string_lossy().into_owned();
        save_session(&mut with_take(0.5), &path("A/Song.scraft")).unwrap();
        let saved = std::fs::metadata(path("A/Song.scraft")).unwrap().len();
        let untouched = |sub: &str| assert!(!dir.0.join(sub).exists(), "{sub} was written");
        {
            let _limit = crate::io::SessionLimit::set(saved - 1);
            let mut e = with_take(0.5);
            let err = save_session(&mut e, &path("B/Song.scraft")).unwrap_err().to_string();
            assert_eq!(err, format!("{} is too large to save: over {} bytes, more than SoundCraft opens", path("B/Song.scraft"), saved - 1));
            assert!(e.is_dirty() && e.path.is_none());
            let err = e.execute("session.save_copy", &json!({"path": path("C/Song.scraft")})).unwrap_err().to_string();
            assert!(err.contains("too large to save"), "{err}");
            for sub in ["B", "C"] {
                untouched(sub);
            }
            // An open refuses the session saved before, now over the limit.
            let err = open_session(&mut Engine::default(), path("A/Song.scraft")).unwrap_err().to_string();
            assert!(err.contains("too large to open"), "{err}");
        }
        {
            // A template holds no audio or clips: a smaller limit refuses it.
            let _limit = crate::io::SessionLimit::set(100);
            std::fs::create_dir_all(dir.0.join("D")).unwrap();
            let err = with_take(0.5).execute("session.save_template", &json!({"path": path("D/Song.scraft")})).unwrap_err().to_string();
            assert!(err.contains("too large to save"), "{err}");
            untouched("D/Song.scraft");
        }
        // Checked before the audio file is named, against the longest name it can get: a
        // session at the limit plus that margin is saved, and is the same size as before.
        let _limit = crate::io::SessionLimit::set(saved + 5);
        save_session(&mut with_take(0.5), &path("B/Song.scraft")).unwrap();
        assert_eq!(std::fs::metadata(path("B/Song.scraft")).unwrap().len(), saved);
        assert_eq!(reopen(&path("B/Song.scraft")).session().sources.len(), 1);
    }

    #[test]
    fn a_saved_session_parses_as_it_did_through_a_tree() {
        // #892: parsing the text directly gives the document the `Value` round trip gave.
        let mut e = crate::demo::demo_engine();
        e.execute("mix.volume", &json!({"track": "Kick", "db": -7.0})).unwrap();
        let text = e.session().to_json().unwrap();
        let mut old: Session = serde_json::from_value(serde_json::from_str(&text).unwrap()).unwrap();
        old.sanitize();
        assert_eq!(Session::from_json(&text).unwrap(), old);
        let mut r = Engine::default();
        let dir = Scratch::new("reparse");
        let path = dir.0.join("Song.scraft").to_string_lossy().into_owned();
        save_session(&mut e, &path).unwrap();
        assert_eq!(open_session(&mut r, &path).unwrap(), Vec::<String>::new());
        assert_eq!(r.session().tracks, e.session().tracks);
    }

    #[test]
    fn autosave_copy_leaves_document_untouched_and_reuses_audio() {
        let mut e = crate::demo::demo_engine();
        e.execute("mix.volume", &serde_json::json!({"track": "Kick", "db": -7.0})).unwrap();
        let dir = std::env::temp_dir().join(format!("soundcraft-autosave-{}", std::process::id()));
        let path = dir.join("Midnight Groove.scraft");
        let p = path.to_string_lossy().into_owned();
        let n1 = save_copy(&e, &p).unwrap();
        let n2 = save_copy(&e, &p).unwrap();
        assert!(n1 >= 5);
        assert_eq!(n2, 0, "second autosave must not rewrite audio");
        assert!(e.is_dirty() && e.path.is_none());
        let mut r = Engine::default();
        open_session(&mut r, &p).unwrap();
        assert_eq!(r.session().track_by_name("Kick").unwrap().mixer.volume_db, -7.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn with_take(level: f32) -> Engine {
        let mut e = Engine::default();
        let s = e.session_mut();
        let t = s.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
        let src = add_source(s, "Audio 1_02", AudioBuffer { sample_rate: 48_000, channels: vec![vec![level; 4_800]] }, None, FileFormat::Wav);
        let id = s.new_clip_id();
        crate::edit::place_clip(s, t, Clip::audio(id, "Audio 1_02", src, 0, 0, 4_800));
        e
    }

    fn reopen(path: &str) -> Engine {
        let mut r = Engine::default();
        assert_eq!(open_session(&mut r, path).unwrap(), Vec::<String>::new());
        r
    }

    #[test]
    fn saving_never_replaces_audio_of_another_session() {
        let dir = std::env::temp_dir().join(format!("soundcraft-no-replace-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = |p: &str| dir.join(p).to_string_lossy().into_owned();
        save_session(&mut with_take(0.5), &path("A/A.scraft")).unwrap();
        save_session(&mut with_take(-0.25), &path("A/A v2.scraft")).unwrap();
        save_session(&mut with_take(0.75), &path("B/B.scraft")).unwrap();
        save_session(&mut reopen(&path("B/B.scraft")), &path("A/B.scraft")).unwrap();
        let levels = ["A/A.scraft", "A/A v2.scraft", "B/B.scraft", "A/B.scraft"].map(|p| {
            let r = reopen(&path(p));
            r.session().pool.get(r.session().sources[0].id).unwrap().buffer.channels[0][0]
        });
        assert_eq!(levels, [0.5, -0.25, 0.75, 0.75]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn consolidating_twice_keeps_both_renders() {
        let dir = std::env::temp_dir().join(format!("soundcraft-consolidate-twice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("Song.scraft").to_string_lossy().into_owned();
        let mut e = crate::demo::demo_engine();
        let kick = e.session().track_by_name("Kick").unwrap().id;
        let end = e.session().content_end();
        let render = |e: &Engine| soundcraft_mix::render_clips(e.session(), kick, Range::new(0, end));
        e.execute("edit.consolidate", &json!({"tracks": [kick.0], "start": 500_000, "end": 560_000})).unwrap();
        save_session(&mut e, &path).unwrap();
        e.execute("edit.consolidate", &json!({"tracks": [kick.0], "start": 1_400_000, "end": 1_500_000})).unwrap();
        save_session(&mut e, &path).unwrap();
        assert!(render(&reopen(&path)) == render(&e));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_after_undo_reuses_the_saved_audio() {
        let dir = std::env::temp_dir().join(format!("soundcraft-undo-resave-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("Song.scraft").to_string_lossy().into_owned();
        let mut e = with_take(0.5);
        e.execute("track.new", &json!({})).unwrap();
        assert_eq!(save_session(&mut e, &path).unwrap(), 1);
        e.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(save_session(&mut e, &path).unwrap(), 0);
        assert_eq!(std::fs::read_dir(dir.join("Audio Files")).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saved_audio_is_trusted_only_in_the_folder_it_was_saved_in() {
        let dir = std::env::temp_dir().join(format!("soundcraft-own-folder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = |p: &str| dir.join(p).to_string_lossy().into_owned();
        let level = |r: &Engine| r.session().pool.get(r.session().sources[0].id).unwrap().buffer.channels[0][0];
        save_session(&mut with_take(-0.25), &path("B/Other.scraft")).unwrap();
        let mut e = with_take(0.5);
        save_session(&mut e, &path("A/A.scraft")).unwrap();
        e.execute("track.new", &json!({})).unwrap();
        save_session(&mut e, &path("B/B.scraft")).unwrap();
        e.execute("edit.undo", &json!({})).unwrap();
        e.execute("session.save", &json!({})).unwrap();
        assert_eq!(level(&reopen(&path("B/B.scraft"))), 0.5);
        e.execute("session.save_copy", &json!({"path": path("A/Copy.scraft")})).unwrap();
        e.execute("session.save", &json!({})).unwrap();
        assert_eq!(level(&reopen(&path("B/B.scraft"))), 0.5);
        std::fs::remove_file(dir.join("A/Audio Files/Audio 1_02.wav")).unwrap();
        let mut missing = Engine::default();
        open_session(&mut missing, path("A/A.scraft")).unwrap();
        save_session(&mut missing, &path("B/Moved.scraft")).unwrap();
        let mut r = Engine::default();
        assert_eq!(
            open_session(&mut r, path("B/Moved.scraft")).unwrap(),
            vec![dir.join("A").join("Audio Files").join("Audio 1_02.wav").display().to_string()]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_over_another_session_needs_replace() {
        let dir = std::env::temp_dir().join(format!("soundcraft-replace-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("Song.scraft").to_string_lossy().into_owned();
        let mut first = with_take(0.5);
        first.execute("session.save_as", &json!({"path": path})).unwrap();
        first.execute("session.save", &json!({})).unwrap();
        first.execute("session.save_as", &json!({"path": dir.join("Song")})).unwrap();
        assert!(first.execute("session.save_template", &json!({"path": path})).is_err());
        let mut second = with_take(-0.25);
        let track = second.session().tracks[0].id.0;
        for id in ["session.save", "session.save_as", "session.save_copy", "session.save_template", "file.export_selected_tracks_as_session"] {
            let err = second.execute(id, &json!({"path": path, "tracks": [track]})).unwrap_err();
            assert!(err.to_string().contains("`replace: true`"), "{id}: {err}");
        }
        assert_eq!(std::fs::read_dir(dir.join("Audio Files")).unwrap().count(), 1);
        Engine::default().execute("session.save_as", &json!({"path": dir.join("New/New.scraft")})).unwrap();
        std::fs::copy(&path, dir.join("Song")).unwrap();
        let mut bare = Engine::default();
        open_session(&mut bare, dir.join("Song")).unwrap();
        bare.execute("session.save", &json!({})).unwrap();
        second.execute("session.save_as", &json!({"path": path, "replace": true})).unwrap();
        let r = reopen(&path);
        assert_eq!(r.session().pool.get(r.session().sources[0].id).unwrap().buffer.channels[0][0], -0.25);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_keeps_the_last_ten_versions_as_backups() {
        let dir = std::env::temp_dir().join(format!("soundcraft-backups-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Song.scraft");
        let mut e = Engine::default();
        let mut versions = Vec::new();
        for i in 0..12 {
            e.execute("track.new", &json!({"name": format!("T{i}")})).unwrap();
            save_session(&mut e, &path.to_string_lossy()).unwrap();
            save_session(&mut e, &path.to_string_lossy()).unwrap();
            versions.push(std::fs::read(&path).unwrap());
        }
        let backup = |n: usize| std::fs::read(dir.join(format!("Backups/Song backup {n}.scraft"))).ok();
        assert_eq!(std::fs::read_dir(dir.join("Backups")).unwrap().count(), 10);
        assert_eq!((backup(1), backup(2), backup(11)), (None, Some(versions[1].clone()), Some(versions[10].clone())));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn opening_a_numbered_backup_reuses_original_audio_without_touching_the_project() {
        let dir = Scratch::new("backup-original-audio");
        let path = dir.0.join("Song.scraft");
        let path = path.to_str().unwrap();
        let mut current = with_take(0.375);
        save_session(&mut current, path).unwrap();
        let original_relative_audio = &current.session().sources[0].path;
        assert!(Path::new(original_relative_audio).is_relative());
        let audio_path = dir.0.join(original_relative_audio);
        let audio_before = std::fs::read(&audio_path).unwrap();
        let old_count = current.session().tracks.len();
        current.execute("track.new", &json!({"name": "Only in current project"})).unwrap();
        save_session(&mut current, path).unwrap();
        let current_before = std::fs::read(path).unwrap();

        let backup = dir.0.join("Backups/Song backup 1.scraft");
        let backup_before = std::fs::read(&backup).unwrap();
        let mut historical = Engine::default();
        let opened = historical.execute("session.open", &json!({"path": backup})).unwrap();
        assert_eq!(opened["missing"], json!([]));
        let session = historical.session();
        assert_eq!(session.tracks.len(), old_count);
        assert_eq!(session.pool.get(session.sources[0].id).unwrap().buffer.channels[0][0], 0.375);
        assert!(historical.path.is_none());
        assert!(!historical.is_dirty());
        assert!(historical.execute("session.save", &json!({})).is_err());
        let recovered = dir.0.join("Restored/Recovered.scraft");
        save_session(&mut historical, recovered.to_str().unwrap()).unwrap();
        let reopened = reopen(recovered.to_str().unwrap());
        assert_eq!(reopened.session().tracks.len(), old_count);

        assert_eq!(std::fs::read(path).unwrap(), current_before);
        assert_eq!(std::fs::read(&audio_path).unwrap(), audio_before);
        assert_eq!(std::fs::read(backup).unwrap(), backup_before);
        assert_eq!(current.session().tracks.len(), old_count + 1);
    }

    #[test]
    fn backup_never_overwrites_an_existing_entry_when_numbers_run_out() {
        let dir = std::env::temp_dir().join(format!("soundcraft-backups-full-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Backups")).unwrap();
        let path = dir.join("Song.scraft");
        std::fs::write(&path, b"session").unwrap();
        let last = dir.join(format!("Backups/Song backup {}.scraft", u32::MAX));
        std::fs::write(&last, b"sentinel").unwrap();
        back_up(&path, DEFAULT_SESSION_BACKUP_LIMIT);
        assert_eq!(std::fs::read(&last).unwrap(), b"sentinel");
        let dest = dir.join("Backups/Song backup 1.scraft");
        std::fs::write(&dest, b"taken").unwrap();
        assert!(copy_new(&path, &dest).is_err());
        assert_eq!(std::fs::read(&dest).unwrap(), b"taken");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn backup_never_writes_through_a_link_to_an_outside_file() {
        let dir = std::env::temp_dir().join(format!("soundcraft-backups-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Project/Backups")).unwrap();
        let outside = dir.join("outside.txt");
        std::fs::write(&outside, b"sentinel").unwrap();
        let path = dir.join("Project/Song.scraft");
        std::fs::write(&path, b"session").unwrap();
        std::os::unix::fs::symlink(&outside, dir.join(format!("Project/Backups/Song backup {}.scraft", u32::MAX))).unwrap();
        back_up(&path, DEFAULT_SESSION_BACKUP_LIMIT);
        let link = dir.join("Project/Backups/Song backup 1.scraft");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert!(copy_new(&path, &link).is_err());
        assert_eq!(std::fs::read(&outside).unwrap(), b"sentinel");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_gives_sources_that_share_a_path_their_own_files() {
        let mut s = Session::default();
        let loud = AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.5; 64]] };
        let quiet = AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.0; 64]] };
        add_source(&mut s, "tone", loud, Some("Audio Files/tone.wav"), FileFormat::Wav);
        add_source(&mut s, "tone", quiet, Some("Audio Files/tone.wav"), FileFormat::Wav);
        let mut e = Engine::new(s);
        let dir = std::env::temp_dir().join(format!("soundcraft-shared-path-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Shared.scraft");
        save_session(&mut e, &path.to_string_lossy()).unwrap();
        let paths: Vec<_> = e.session().sources.iter().map(|src| src.path.clone()).collect();
        assert_eq!(paths.len(), 2);
        assert_ne!(paths[0], paths[1], "{paths:?}");
        let a = std::fs::read(dir.join(&paths[0])).unwrap();
        let b = std::fs::read(dir.join(&paths[1])).unwrap();
        assert_ne!(a, b);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod open_tests {
    use super::super::{AudioBuffer, ChannelFormat, Clip, EncodeOptions, Engine, FileFormat, SourceId, TrackKind};
    use super::*;
    use serde_json::json;

    #[test]
    fn a_file_named_by_many_sources_is_decoded_once() {
        let dir = std::env::temp_dir().join(format!("soundcraft-shared-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let audio = AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 480]] };
        std::fs::write(dir.join("k.wav"), craft_audio::encode(&audio, &EncodeOptions::default()).unwrap()).unwrap();
        let mut s = Session::default();
        for _ in 0..3 {
            add_source(&mut s, "k", audio.clone(), Some("k.wav"), FileFormat::Wav);
        }
        let path = dir.join("Song.scraft").to_string_lossy().into_owned();
        std::fs::write(&path, s.to_json().unwrap()).unwrap();
        let mut e = Engine::default();
        assert!(open_session(&mut e, &path).unwrap().is_empty());
        let (sources, pool) = (&e.session().sources, &e.session().pool);
        let first = pool.get(sources[0].id).unwrap();
        assert!(sources.iter().all(|src| pool.get(src.id).is_some_and(|a| Arc::ptr_eq(a, first))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sources_playing_one_file_share_it_when_saved() {
        let dir = std::env::temp_dir().join(format!("soundcraft-shared-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Audio Files")).unwrap();
        let audio = AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 480]] };
        std::fs::write(dir.join("Audio Files/k.wav"), craft_audio::encode(&audio, &EncodeOptions::default()).unwrap()).unwrap();
        let mut s = Session::default();
        for _ in 0..3 {
            add_source(&mut s, "k", audio.clone(), Some("Audio Files/k.wav"), FileFormat::Wav);
        }
        s.sources.iter_mut().for_each(|src| src.unsaved = false);
        let path = dir.join("Song.scraft").to_string_lossy().into_owned();
        std::fs::write(&path, s.to_json().unwrap()).unwrap();
        let mut e = Engine::default();
        open_session(&mut e, &path).unwrap();
        assert_eq!(save_session(&mut e, &path).unwrap(), 0);
        assert!(e.session().sources.iter().all(|src| src.path == "Audio Files/k.wav"));
        assert_eq!(save_copy(&e, &dir.join("copy/Song.scraft").to_string_lossy()).unwrap(), 1);
        assert_eq!(std::fs::read_dir(dir.join("copy/Audio Files")).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn stored_paths_are_taken_from_the_session_folder() {
        let session = std::env::temp_dir().join("s").join("Song.scraft");
        assert_eq!(stored_path("Audio Files/k.wav", &session), Ok(session.with_file_name("Audio Files").join("k.wav")));
        #[cfg(windows)]
        assert_eq!(stored_path("Audio Files/take:2.wav", &session), Err("not opened: the path is not valid".into()));
        #[cfg(not(windows))]
        assert_eq!(stored_path(r"C:\Audio\k.wav", &session), Err("not opened: the path is not valid".into()));
    }

    #[test]
    fn stored_media_paths_are_followed_only_on_this_computer() {
        let dir = std::env::temp_dir().join(format!("soundcraft-stored-paths-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let audio = AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 480]] };
        std::fs::write(dir.join("k.wav"), craft_audio::encode(&audio, &EncodeOptions::default()).unwrap()).unwrap();
        let mut saved = Session::default();
        let t = saved.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
        let src = add_source(&mut saved, "k", audio, Some("../k.wav"), FileFormat::Wav);
        let id = saved.new_clip_id();
        crate::edit::place_clip(&mut saved, t, Clip::audio(id, "k", src, 0, 0, 480));
        // In a folder of its own, so a movie named `k.wav` is not relinked to a file beside it.
        std::fs::create_dir_all(dir.join("s")).unwrap();
        let path = dir.join("s").join("Song.scraft").to_string_lossy().into_owned();
        let mut stored = vec![r"\\192.0.2.1\share\x.wav".to_string(), "file://192.0.2.1/s/x.wav".to_string()];
        // Linux reads `//tmp/…` as the local `/tmp/…`, so only the path check keeps it from being read.
        if cfg!(unix) {
            stored.push(format!("/{}", dir.join("k.wav").display()));
        }
        let refused = |m: &str| m.contains("not opened: the path is on another computer");
        for p in stored {
            let mut s = saved.clone();
            s.sources[0].path.clone_from(&p);
            let id = SourceId(s.alloc());
            s.videos.push(soundcraft_model::VideoSource {
                id,
                name: "x".into(),
                path: p.clone(),
                width: 0,
                height: 0,
                frame_rate: 0.0,
                duration: 0.0,
                codec: String::new(),
                offline: None,
            });
            std::fs::write(&path, s.to_json().unwrap()).unwrap();
            let mut r = Engine::default();
            let missing = open_session(&mut r, &path).unwrap();
            assert_eq!(missing.iter().filter(|m| refused(m)).count(), 2, "{p}: {missing:?}");
            assert!(r.session().pool.get(r.session().sources[0].id).is_none(), "{p}");
            assert!(r.session().videos[0].offline.is_some(), "{p}");
            let mut into = Engine::default();
            let imported = into.execute("file.import_session_data", &json!({"path": path})).unwrap();
            assert!(imported["missing"].as_array().unwrap().iter().any(|m| m.as_str().is_some_and(refused)), "{p}: {imported}");
            assert!(into.session().pool.get(into.session().sources[0].id).is_none(), "{p}");
        }
        // A path relative to the session opens.
        std::fs::write(&path, saved.to_json().unwrap()).unwrap();
        let mut r = Engine::default();
        assert!(open_session(&mut r, &path).unwrap().is_empty());
        assert!(r.session().pool.get(r.session().sources[0].id).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every outcome of [`relink_videos`] for a movie: its file is there; it is gone but a file of
    /// the same name is next to the session or in its `Video Files` (relinked); it is gone with
    /// no copy (offline, path kept); its stored path is refused, with or without such a copy.
    #[test]
    fn each_movie_is_kept_relinked_or_offline() {
        let dir = std::env::temp_dir().join(format!("soundcraft-relink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Movies")).unwrap();
        std::fs::create_dir_all(dir.join("Video Files")).unwrap();
        for f in ["Movies/here.mov", "near.mov", "Video Files/filed.mov", "remote_copy.mov"] {
            std::fs::write(dir.join(f), b"movie").unwrap();
        }
        let session = dir.join("Song.scraft");
        let mut s = Session::default();
        let stored = [
            "Movies/here.mov",
            "Old/near.mov",
            "Old/filed.mov",
            "Old/gone.mov",
            "file://192.0.2.1/s/remote.mov",
            "file://192.0.2.1/s/remote_copy.mov",
        ];
        for path in stored {
            let id = SourceId(s.alloc());
            s.videos.push(soundcraft_model::VideoSource {
                id,
                name: path.into(),
                path: path.into(),
                width: 0,
                height: 0,
                frame_rate: 0.0,
                duration: 0.0,
                codec: String::new(),
                offline: None,
            });
        }
        let missing = relink_videos(&mut s, &session);
        let got: Vec<(String, Option<String>)> = s.videos.iter().map(|v| (v.path.clone(), v.offline.clone())).collect();
        let at = |f: &str| dir.join(f).to_string_lossy().into_owned();
        assert_eq!(got[0], (stored_path("Movies/here.mov", &session).unwrap().to_string_lossy().into_owned(), None));
        assert_eq!(got[1], (at("near.mov"), None));
        // Joined part by part, as `relink_videos` does: `join("Video Files/filed.mov")` keeps the `/`,
        // which differs from the relinked path on Windows.
        assert_eq!(got[2], (dir.join("Video Files").join("filed.mov").to_string_lossy().into_owned(), None));
        assert_eq!(got[3], ("Old/gone.mov".into(), Some("file not found".into())));
        assert_eq!(got[4].0, stored[4]);
        assert!(got[4].1.as_deref().is_some_and(|why| why.starts_with("not opened:")), "{:?}", got[4]);
        assert_eq!(got[5], (at("remote_copy.mov"), None));
        assert_eq!(missing.len(), 2, "{missing:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_movie_is_offline_and_keeps_its_stored_path() {
        // The stored path is relative to the session and names no file. The movie is offline, so
        // the Video track never opens the stored string (the working directory would resolve
        // it), and the string is kept: saved into another folder, the session finds the movie
        // once it is back there under the same relative path.
        let dir = std::env::temp_dir().join(format!("soundcraft-missing-movie-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (first, moved) = (dir.join("a"), dir.join("b"));
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(moved.join("Movies")).unwrap();
        let mut s = Session::default();
        let id = SourceId(s.alloc());
        s.videos.push(soundcraft_model::VideoSource {
            id,
            name: "gone".into(),
            path: "Movies/gone.mov".into(),
            width: 0,
            height: 0,
            frame_rate: 0.0,
            duration: 0.0,
            codec: String::new(),
            offline: None,
        });
        let session = first.join("Song.scraft");
        std::fs::write(&session, s.to_json().unwrap()).unwrap();
        let mut e = Engine::default();
        let missing = open_session(&mut e, &session).unwrap();
        assert_eq!(missing, vec![format!("{} (video)", stored_path("Movies/gone.mov", &session).unwrap().display())]);
        let v = &e.session().videos[0];
        assert_eq!((v.path.as_str(), v.offline.as_deref()), ("Movies/gone.mov", Some("file not found")));
        // Saved next to the movie's new home, the session opens it.
        let session = moved.join("Song.scraft");
        save_session(&mut e, session.to_str().unwrap()).unwrap();
        std::fs::write(moved.join("Movies").join("gone.mov"), b"movie").unwrap();
        let mut r = Engine::default();
        assert!(open_session(&mut r, &session).unwrap().is_empty());
        let v = &r.session().videos[0];
        assert_eq!(v.path, stored_path("Movies/gone.mov", &session).unwrap().to_string_lossy());
        assert!(v.offline.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(all(test, unix))]
mod pipe_tests {
    use super::super::{AudioBuffer, FileFormat};
    use super::*;
    use serde_json::json;

    #[test]
    fn a_pipe_named_as_media_is_refused_not_waited_on() {
        let dir = std::env::temp_dir().join(format!("soundcraft-pipe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fifo = dir.join("pipe.wav");
        assert!(std::process::Command::new("mkfifo").arg(&fifo).status().unwrap().success());
        let mut s = Session::default();
        let audio = AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.0; 10]] };
        add_source(&mut s, "pipe", audio, Some(&fifo.to_string_lossy()), FileFormat::Wav);
        let path = dir.join("Song.scraft").to_string_lossy().into_owned();
        std::fs::write(&path, s.to_json().unwrap()).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let pipe = fifo.to_string_lossy().into_owned();
        std::thread::spawn(move || {
            let mut e = Engine::default();
            let imported = e.execute("file.import_audio", &json!({"path": pipe})).is_ok();
            let _ = tx.send((imported, open_session(&mut e, &path).map_err(|err| err.to_string())));
        });
        let (imported, opened) = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert!(!imported);
        assert_eq!(opened.unwrap(), [fifo.display().to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
