//! Crash-recovery copies of open sessions, one folder each, written in the background, and the
//! recovery of the ones left behind with unsaved work.

#[cfg(test)]
use crate::io::take_part;
use crate::io::{Recording, open_session_linked, sanitize_name, split_source};
use crate::{Engine, EngineError, Result};
use craft_audio::{BitDepth, EncodeOptions};
use soundcraft_model::{Session, SourceAudio, SourceId};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant, SystemTime};

const SESSION: &str = "session.scraft";
const ORIGIN: &str = "origin";
const LOCK: &str = "lock";
/// The plan of a recording still running when the folder was written.
const RECORDING: &str = "recording.json";
/// While changes keep coming, the newest is written at most this often.
const INTERVAL: Duration = Duration::from_secs(1);
const STOPPED: &str = "the autosave thread stopped";

/// Writes autosaves on a thread of its own, so the UI never waits on the disk.
pub struct Autosaver {
    jobs: Option<Sender<Job>>,
    thread: Option<std::thread::JoinHandle<()>>,
    failure: Arc<Mutex<Option<String>>>,
}

enum Job {
    Checkpoint {
        session: Arc<Session>,
        origin: Option<String>,
        root: PathBuf,
        retention: Option<usize>,
        reply: Sender<std::result::Result<(), String>>,
    },
    Write(Arc<Session>, Option<String>, Vec<Recording>),
    /// Done with the session's folder: keep it for the next launch, or delete it.
    Close(bool),
    Flush(Sender<std::result::Result<(), String>>),
}

impl Autosaver {
    /// A writer for autosave folders under `root`.
    pub fn new(root: PathBuf) -> Autosaver {
        let (tx, rx) = channel();
        let failure = Arc::new(Mutex::new(None));
        let writer = Writer { root, failure: Arc::clone(&failure), folder: None, pending: None, last: None, written: Ok(()) };
        let thread = std::thread::Builder::new().name("soundcraft-autosave".into()).spawn(move || writer.run(&rx));
        if let Err(e) = &thread {
            report(&failure, format!("{STOPPED}: {e}"));
        }
        Autosaver { jobs: Some(tx), thread: thread.ok(), failure }
    }

    /// Autosave `session`, opened from the session file `origin`, soon, with the plan of the
    /// recording running in it.
    pub fn write(&self, session: Arc<Session>, origin: Option<String>, recording: Option<Recording>) {
        self.write_recordings(session, origin, recording.into_iter().collect());
    }

    /// Preserve the independent placement of all in-flight rolling punches.
    pub fn write_recordings(&self, session: Arc<Session>, origin: Option<String>, recordings: Vec<Recording>) {
        self.send(Job::Write(session, origin, recordings));
    }

    /// Queue an independent session-history checkpoint. Its result does not affect crash recovery.
    pub fn checkpoint(&self, root: PathBuf, session: Arc<Session>, origin: Option<String>) -> Receiver<std::result::Result<(), String>> {
        self.queue_checkpoint(root, session, origin, None)
    }

    /// Queue a scheduled checkpoint, applying the automatic history limit if its origin is a named version.
    pub fn checkpoint_with_retention(
        &self,
        root: PathBuf,
        session: Arc<Session>,
        origin: Option<String>,
        keep: usize,
    ) -> Receiver<std::result::Result<(), String>> {
        self.queue_checkpoint(root, session, origin, Some(keep))
    }

    fn queue_checkpoint(
        &self,
        root: PathBuf,
        session: Arc<Session>,
        origin: Option<String>,
        retention: Option<usize>,
    ) -> Receiver<std::result::Result<(), String>> {
        let (reply, result) = channel();
        if let Some(jobs) = &self.jobs {
            let _ = jobs.send(Job::Checkpoint { session, origin, root, retention, reply });
        }
        result
    }

    /// Done with the open session's folder: keep it for the next launch, or delete it.
    pub fn close(&self, keep: bool) {
        self.send(Job::Close(keep));
    }

    /// Wait until everything handed over so far is done. A failure returned here isn't reported
    /// again by `failure`.
    pub fn flush(&self) -> Result<()> {
        let (tx, rx) = channel();
        self.send(Job::Flush(tx));
        let done = rx.recv().unwrap_or_else(|_| Err(STOPPED.into()));
        if done.is_err() {
            self.failure();
        }
        done.map_err(EngineError::Io)
    }

    /// The newest failure since the last call.
    pub fn failure(&self) -> Option<String> {
        self.failure.lock().unwrap_or_else(PoisonError::into_inner).take()
    }

    fn send(&self, job: Job) {
        if self.jobs.as_ref().is_none_or(|tx| tx.send(job).is_err()) {
            report(&self.failure, STOPPED.into());
        }
    }
}

impl Drop for Autosaver {
    /// What was handed over is written, and an open folder stays for the next launch.
    fn drop(&mut self) {
        drop(self.jobs.take());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The writer thread.
struct Writer {
    root: PathBuf,
    failure: Arc<Mutex<Option<String>>>,
    /// The open session's folder.
    folder: Option<Autosave>,
    /// The newest session not written yet.
    pending: Option<(Arc<Session>, Option<String>, Vec<Recording>)>,
    last: Option<Instant>,
    /// How the newest write into the open folder went, for `Flush`.
    written: std::result::Result<(), String>,
}

impl Writer {
    fn run(mut self, jobs: &Receiver<Job>) {
        loop {
            let wait = match (&self.pending, self.last) {
                (None, _) => Duration::MAX,
                (Some(_), last) => last.map_or(Duration::ZERO, |t| INTERVAL.saturating_sub(t.elapsed())),
            };
            match jobs.recv_timeout(wait) {
                Ok(Job::Checkpoint { session, origin, root, retention, reply }) => {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        if let (Some(origin), Some(keep)) = (origin.as_deref(), retention)
                            && crate::shared_project::checkpoints::automatic(&session, Path::new(origin), keep)?
                        {
                            return Ok(());
                        }
                        write_checkpoint(&root, &session, origin.as_deref())
                    }))
                    .map_or_else(|_| Err("internal error (see the log)".into()), |result| result.map_err(|error| error.to_string()));
                    let _ = reply.send(result);
                }
                Ok(Job::Write(session, origin, recording)) => self.pending = Some((session, origin, recording)),
                Ok(Job::Flush(reply)) => {
                    self.write_pending();
                    let _ = reply.send(self.written.clone());
                }
                Ok(Job::Close(keep)) => {
                    if keep {
                        self.write_pending();
                    }
                    self.pending = None;
                    self.written = Ok(());
                    if let Some(a) = self.folder.take()
                        && !keep
                    {
                        a.discard();
                    }
                }
                Err(RecvTimeoutError::Timeout) => self.write_pending(),
                Err(RecvTimeoutError::Disconnected) => {
                    self.write_pending();
                    return;
                }
            }
        }
    }

    fn write_pending(&mut self) {
        let Some((session, origin, recording)) = self.pending.take() else { return };
        self.last = Some(Instant::now());
        let written = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<()> {
            if self.folder.is_none() {
                self.folder = Some(Autosave::create(&self.root, &session.name)?);
            }
            self.folder.as_mut().map_or(Ok(()), |a| a.write_recordings(&session, origin.as_deref(), &recording))
        }));
        self.written = match written {
            Ok(written) => written.map_err(|e| e.to_string()),
            Err(_) => Err("internal error (see the log)".into()),
        };
        if let Err(e) = &self.written {
            report(&self.failure, e.clone());
        }
    }
}

/// Publish a normal native session file in a directory reserved exclusively for this checkpoint.
/// Reuse existing media and make private copies of any audio which still exists only in memory.
fn write_checkpoint(root: &Path, session: &Session, origin: Option<&str>) -> Result<()> {
    let root = std::path::absolute(root).map_err(|err| io_error(root, err))?;
    crate::file_access::check_write(&root).map_err(EngineError::Io)?;
    create_folder(&root).map_err(|err| io_error(&root, err))?;
    let name: String = sanitize_name(&session.name).chars().take(45).collect();
    let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs();
    let prefix = format!("{name} checkpoint {stamp}");
    let dir = create_unique_folder(&root, &prefix).map_err(|err| io_error(&root, err))?;
    let mut snapshot = Autosave { dir, lock: None, copies: BTreeMap::new(), next: 1, recording: false };
    let mut session = session.clone();
    if let Some(file) = origin.and_then(|file| std::path::absolute(file).ok()) {
        let _ = crate::io::relink_videos(&mut session, &file);
    }
    if let Err(error) = snapshot.write_recordings(&session, origin, &[]) {
        snapshot.discard();
        return Err(error);
    }
    Ok(())
}

fn report(failure: &Mutex<Option<String>>, e: String) {
    log::warn!("autosave failed: {e}");
    *failure.lock().unwrap_or_else(PoisonError::into_inner) = Some(e);
}

/// An open session's autosave folder, locked while the session is open so a later launch can tell
/// it from one a crash left behind.
struct Autosave {
    dir: PathBuf,
    lock: Option<std::fs::File>,
    copies: BTreeMap<SourceId, (Weak<SourceAudio>, String)>,
    next: u64,
    /// A recording's plan is in the folder.
    recording: bool,
}

impl Autosave {
    /// A new folder under `root` for the session called `name`. Two sessions started within the
    /// same millisecond get folders of their own, never a shared one.
    fn create(root: &Path, name: &str) -> Result<Autosave> {
        let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_millis();
        let base = format!("{} {stamp}-{}", sanitize_name(name), std::process::id());
        create_folder(root).map_err(|err| io_error(root, err))?;
        let mut dir = root.join(&base);
        let mut n = 1;
        loop {
            // Not recursive, so a folder that already exists is reported and the next name tried.
            #[cfg_attr(not(unix), allow(unused_mut))]
            let mut builder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            match builder.create(&dir) {
                Ok(()) => break,
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    n += 1;
                    dir = root.join(format!("{base}-{n}"));
                }
                Err(err) => return Err(io_error(&dir, err)),
            }
        }
        let lock = std::fs::File::create(dir.join(LOCK)).map_err(|err| io_error(&dir, err))?;
        lock.try_lock().map_err(|err| EngineError::Io(format!("{}: {err}", dir.display())))?;
        Ok(Autosave { dir, lock: Some(lock), copies: BTreeMap::new(), next: 1, recording: false })
    }

    /// Write `session`, opened from the session file `origin`, and the plan of the `recording`
    /// running in it. Audio saved with it is referenced where it is; audio that exists only in
    /// memory is copied, once per recording or render.
    #[cfg(test)]
    fn write(&mut self, session: &Session, origin: Option<&str>, recording: Option<&Recording>) -> Result<()> {
        self.write_recordings(session, origin, recording.map_or(&[], std::slice::from_ref))
    }

    fn write_recordings(&mut self, session: &Session, origin: Option<&str>, recordings: &[Recording]) -> Result<()> {
        let base = origin.and_then(|p| Path::new(p).parent()).and_then(|p| std::path::absolute(p).ok());
        let audio_dir = self.dir.join("Audio Files");
        let mut s = session.clone();
        let mut copies = BTreeMap::new();
        // Copies made in this write, by the audio they hold: sources sharing one decoded buffer
        // (a session may name one file under many ids) share one file.
        let mut written: BTreeMap<*const SourceAudio, String> = BTreeMap::new();
        // Copies still to make, written once the size is checked; their numbers are taken then too.
        let (mut fresh, mut next) = (Vec::new(), self.next);
        let recorded: BTreeMap<_, _> =
            s.sources.iter().filter_map(|source| split_source::channel_paths(&s, source).map(|paths| (source.id, paths))).collect();
        let native: std::collections::BTreeSet<_> =
            s.sources.iter().filter(|source| crate::io::native_source::digest(&s, source.id).is_some()).map(|source| source.id).collect();
        let mut split_links = Vec::new();
        for src in &mut s.sources {
            if let Some(channels) = recorded.get(&src.id) {
                let origin = origin
                    .map(PathBuf::from)
                    .or_else(|| session.folder.as_ref().map(|dir| dir.join("session.scraft")))
                    .unwrap_or_else(|| PathBuf::from("session.scraft"));
                let files = split_source::resolve(channels, &origin)?;
                let paths: Vec<_> = files.iter().map(|file| file.to_string_lossy().into_owned()).collect();
                src.path.clone_from(&paths[0]);
                split_links.push((src.id, paths));
                continue;
            }
            let file = if Path::new(&src.path).is_absolute() { Some(PathBuf::from(&src.path)) } else { base.as_ref().map(|b| b.join(&src.path)) };
            if native.contains(&src.id) {
                if let Some(file) = file {
                    src.path = file.to_string_lossy().into_owned();
                }
                continue;
            }
            let audio = s.pool.get(src.id);
            if let Some(f) = &file
                && (audio.is_none() || !src.unsaved && f.is_file())
            {
                src.path = f.to_string_lossy().into_owned();
                continue;
            }
            let Some(audio) = audio else { continue };
            let name = match self.copies.get(&src.id) {
                Some((copy, name)) if copy.upgrade().is_some_and(|a| Arc::ptr_eq(&a, audio)) => name.clone(),
                _ if written.contains_key(&Arc::as_ptr(audio)) => written.get(&Arc::as_ptr(audio)).cloned().unwrap_or_default(),
                _ => {
                    let name = format!("{} {}.wav", sanitize_name(&src.name), next);
                    next += 1;
                    fresh.push((name.clone(), Arc::clone(audio)));
                    name
                }
            };
            src.path = audio_dir.join(&name).to_string_lossy().into_owned();
            src.unsaved = true;
            written.insert(Arc::as_ptr(audio), name.clone());
            copies.insert(src.id, (Arc::downgrade(audio), name));
        }
        for (source, paths) in split_links {
            split_source::set_paths(&mut s, source, &paths)?;
        }
        let text = s.to_json().map_err(|err| EngineError::Io(err.to_string()))?;
        // An autosave too large to recover is not written, nor its new copies: the last autosave
        // stays as it was, and the failure is reported (#892).
        crate::io::session_size("the autosave", text.len() as u64, true)?;
        self.next = next;
        for (name, audio) in &fresh {
            let opts = EncodeOptions::new(craft_audio::EncodeFormat::Wav).with_bit_depth(BitDepth::Float32);
            let bytes = craft_audio::encode(&audio.buffer, &opts).map_err(|err| EngineError::Io(err.to_string()))?;
            create_folder(&audio_dir).and_then(|()| write_synced(&audio_dir.join(name), &bytes)).map_err(|err| io_error(&audio_dir, err))?;
        }
        write_atomically(&self.dir.join(ORIGIN), origin.unwrap_or_default().as_bytes())?;
        write_atomically(&self.dir.join(SESSION), text.as_bytes())?;
        for (_, name) in std::mem::replace(&mut self.copies, copies).into_values() {
            if !self.copies.values().any(|(_, kept)| *kept == name) {
                let _ = std::fs::remove_file(audio_dir.join(name));
            }
        }
        match recordings {
            [] if self.recording => {
                let _ = std::fs::remove_file(self.dir.join(RECORDING));
            }
            [] => {}
            [one] => {
                let plan = serde_json::to_vec(one).map_err(|err| EngineError::Io(err.to_string()))?;
                write_atomically(&self.dir.join(RECORDING), &plan)?;
            }
            many => {
                let plan = serde_json::to_vec(many).map_err(|err| EngineError::Io(err.to_string()))?;
                write_atomically(&self.dir.join(RECORDING), &plan)?;
            }
        }
        self.recording = !recordings.is_empty();
        Ok(())
    }

    /// Delete the folder: the session closed with nothing left to recover.
    fn discard(mut self) {
        self.lock = None;
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Unsaved work left behind in an autosave folder.
#[derive(Debug, Clone, PartialEq)]
pub struct Leftover {
    pub dir: PathBuf,
    /// The session's name.
    pub name: String,
    /// The session file it was autosaved from, if it had one.
    pub origin: Option<String>,
    pub saved: SystemTime,
    /// A recording was still running in it.
    pub recording: bool,
}

/// Leftover autosaves under `root`, newest first: folders no open session holds, written after the
/// session file they came from or holding a recording. Empty and outdated ones are deleted.
pub fn leftovers(root: &Path) -> Vec<Leftover> {
    let mut out = Vec::new();
    for dir in std::fs::read_dir(root).into_iter().flatten().flatten().map(|d| d.path()) {
        let Ok(lock) = std::fs::OpenOptions::new().write(true).open(dir.join(LOCK)) else { continue };
        if lock.try_lock().is_err() {
            continue;
        }
        let origin = std::fs::read_to_string(dir.join(ORIGIN)).ok().filter(|o| !o.is_empty());
        let origin_saved = origin.as_ref().and_then(|o| std::fs::metadata(o).and_then(|m| m.modified()).ok());
        let saved = std::fs::metadata(dir.join(SESSION)).and_then(|m| m.modified());
        let recording = dir.join(RECORDING).is_file();
        #[cfg(not(target_arch = "wasm32"))]
        drop(lock);
        match saved {
            Ok(saved) if recording || origin_saved.is_none_or(|o| saved > o) => {
                let name = saved_name(&dir.join(SESSION)).unwrap_or_else(|| dir.file_name().unwrap_or_default().to_string_lossy().into_owned());
                out.push(Leftover { dir, name, origin, saved, recording });
            }
            _ => {
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
    }
    out.sort_by_key(|l| std::cmp::Reverse(l.saved));
    out
}

/// The name of the session saved in `file`, read without keeping the rest of it; `None` when the
/// file is missing, not a session, or too large to open (#892).
fn saved_name(file: &Path) -> Option<String> {
    use std::io::Read as _;
    #[derive(serde::Deserialize)]
    struct Named {
        name: String,
    }
    if std::fs::metadata(file).ok()?.len() > crate::io::session_limit() {
        return None;
    }
    let read = std::fs::File::open(file).ok()?.take(crate::io::session_limit());
    serde_json::from_reader::<_, Named>(std::io::BufReader::new(read)).ok().map(|n| n.name)
}

/// Open `left` as an unsaved version of the session it came from, so Save writes it back there,
/// with the takes of a recording that never finished placed as Stop would have. Returns the
/// media that couldn't be loaded.
pub fn recover(e: &mut Engine, left: &Leftover) -> Result<Vec<String>> {
    let mut r = Engine::default();
    let session = left.dir.join(SESSION);
    let links = left.origin.as_deref().map_or(session.as_path(), Path::new);
    let mut missing = open_session_linked(&mut r, &session, links)?;
    let mut s = r.session().clone();
    let unfinished = recording_plans(left)
        .into_iter()
        .map(|plan| {
            let takes = unfinished_takes(&plan, left, &s, &mut missing);
            (plan, takes)
        })
        .collect::<Vec<_>>();
    if let Some(home) = left.origin.as_deref().and_then(|o| Path::new(o).parent()) {
        let split: Vec<_> = s.sources.iter().filter(|src| split_source::channel_paths(&s, src).is_some()).map(|src| src.id).collect();
        for src in s.sources.iter_mut().filter(|src| !src.unsaved) {
            if split.contains(&src.id) {
                continue;
            }
            if let Ok(rel) = Path::new(&src.path).strip_prefix(home) {
                src.path = rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
            }
        }
    }
    e.replace_session(Session::default());
    *e.session_mut() = s;
    e.path = left.origin.clone();
    for (plan, takes) in unfinished {
        crate::io::place_recording(e, &plan, takes);
    }
    Ok(missing)
}

/// The takes of the recording `left` holds the plan of, repaired, minus those already in `s`.
/// A take that filled its first file goes on in the next ones: all complete parts are
/// taken, in order, up to the first that holds nothing. A take file the plan names that isn't a
/// take SoundCraft recorded, in a folder it records into, is left untouched and added to
/// `skipped`, and ends its take there.
fn unfinished_takes(plan: &Recording, left: &Leftover, s: &Session, skipped: &mut Vec<String>) -> Vec<(soundcraft_model::TrackId, PathBuf)> {
    let known: Vec<PathBuf> = s
        .sources
        .iter()
        .filter(|src| s.pool.get(src.id).is_some())
        .flat_map(|src| split_source::channel_paths(s, src).unwrap_or_else(|| vec![src.path.clone()]))
        .filter_map(|path| std::fs::canonicalize(path).ok())
        .collect();
    let folders = take_folders(left);
    let mut takes = Vec::new();
    for t in &plan.takes {
        for part in 1.. {
            let paths = t.paths(part);
            if part > 1 && !paths.iter().any(|path| path.exists()) {
                break;
            }
            let already_placed = paths.iter().all(|path| std::fs::canonicalize(path).is_ok_and(|file| known.contains(&file)));
            if already_placed {
                if paths.len() > 1 {
                    break;
                }
                continue;
            }
            let channels = if paths.len() > 1 { 1 } else { t.channels };
            let mut complete = true;
            for path in &paths {
                match repair_take(path, &folders, channels, plan.rate) {
                    Ok(frames) => complete &= frames > 0,
                    Err(err) => {
                        complete = false;
                        log::warn!("recovery skipped the take {}: {err}", path.display());
                        skipped.push(format!("{}: {err}", path.display()));
                    }
                }
            }
            if !complete {
                break;
            }
            takes.extend(paths.into_iter().map(|path| (t.track, path)));
        }
    }
    takes
}

fn recording_plans(left: &Leftover) -> Vec<Recording> {
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Plans {
        One(Recording),
        Many(Vec<Recording>),
    }
    match std::fs::read(left.dir.join(RECORDING)).ok().and_then(|bytes| serde_json::from_slice::<Plans>(&bytes).ok()) {
        Some(Plans::One(plan)) => vec![plan],
        Some(Plans::Many(plans)) => plans,
        None => Vec::new(),
    }
}

/// The folders a recording in `left`'s session writes its takes into: the `Audio Files` next to
/// the session file, or, never saved, the one in its folder under the autosave root.
fn take_folders(left: &Leftover) -> Vec<PathBuf> {
    let saved = left.origin.as_deref().and_then(|o| Path::new(o).parent()).map(|d| d.join("Audio Files"));
    let unsaved = left.dir.parent().map(|root| root.join(sanitize_name(&left.name)).join("Audio Files"));
    saved.into_iter().chain(unsaved).filter_map(|d| std::fs::canonicalize(d).ok()).collect()
}

/// Make a take file's header cover all the audio in it; returns its frames. The recorder
/// rewrites the header only every second, so a crash leaves up to a second uncovered. Only a
/// regular file in one of `folders` that starts with the header the recorder writes is touched.
fn repair_take(path: &Path, folders: &[PathBuf], channels: usize, rate: u32) -> std::io::Result<u64> {
    use soundcraft_model::recording::{RecordingFormat, TakeHeader};
    let refuse = |why: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, why.to_string());
    if !std::fs::symlink_metadata(path)?.file_type().is_file() {
        return Err(refuse("not a regular file"));
    }
    let folder = path.parent().and_then(|d| std::fs::canonicalize(d).ok());
    if !folder.is_some_and(|d| folders.contains(&d)) {
        return Err(refuse("not in a folder SoundCraft records into"));
    }
    let header = TakeHeader::new(RecordingFormat::from_path(path), rate, channels)?;
    let mut f = std::fs::OpenOptions::new().read(true).write(true).open(path)?;
    let mut head = vec![0u8; header.header_bytes()];
    if std::io::Read::read_exact(&mut f, &mut head).is_err() || !header.matches(&head) {
        return Err(refuse("not a take SoundCraft recorded"));
    }
    let audio = f.metadata()?.len().saturating_sub(header.header_bytes() as u64);
    let frames = audio / header.bytes_per_frame();
    std::io::Seek::rewind(&mut f)?;
    f.write_all(&header.bytes(frames)?)?;
    f.sync_all()?;
    Ok(frames)
}

/// The WAV header the recorder writes for a take of `channels` at `rate` holding `frames`: 32-bit
/// float, RIFF or RF64 by size ([`craft_audio::wav_float_header`]).
#[cfg(test)]
fn take_header(channels: usize, rate: u32, frames: u64) -> std::io::Result<Vec<u8>> {
    use soundcraft_model::recording::{RecordingFormat, TakeHeader};
    TakeHeader::new(RecordingFormat::Wav, rate, channels)?.bytes(frames)
}

/// `head` is a header the recorder writes for a take of `channels` at `rate`: exactly the one
/// for the frame count its data chunk claims, RIFF or RF64. The recorder rewrites only the sizes
/// and frame counts as the take grows, so a WAV with anything else in the header (its own
/// metadata in the reserved chunk, another chunk, another format) isn't a take.
#[cfg(test)]
fn is_take_header(head: &[u8], channels: usize, rate: u32) -> bool {
    use soundcraft_model::recording::{RecordingFormat, TakeHeader};
    TakeHeader::new(RecordingFormat::Wav, rate, channels).is_ok_and(|header| header.matches(head))
}

/// Delete a leftover autosave.
pub fn discard(left: &Leftover) {
    let _ = std::fs::remove_dir_all(&left.dir);
}

/// Create `dir` and its missing parents under the autosave root. On Unix every folder made here is
/// owner-only (`0o700`): autosaves and the takes of a session never saved are unsaved work, and
/// with the default mode other accounts on the machine could read them. A folder that already
/// exists keeps its mode.
pub fn create_folder(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

/// A new folder directly in `parent`, named `{prefix}-` and 32 random hex digits. It is made
/// exclusively (it is created by this call or the call fails), so a folder or link another account
/// put there first is never used, and the name cannot be guessed ahead. On Unix it is owner-only
/// (`0o700`); on other systems it has the mode `parent` gives it.
pub fn create_unique_folder(parent: &Path, prefix: &str) -> std::io::Result<PathBuf> {
    use std::hash::{BuildHasher, Hasher};
    // One plain name: a prefix like `../x` would make a sibling of `parent`, not a child.
    let mut parts = Path::new(prefix).components();
    if !matches!((parts.next(), parts.next()), (Some(std::path::Component::Normal(_)), None)) || prefix.contains(['/', '\\']) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "the folder prefix must be a single name"));
    }
    for _ in 0..16 {
        let random = |_| std::collections::hash_map::RandomState::new().build_hasher().finish();
        let dir = parent.join(format!("{prefix}-{:016x}{:016x}", random(0), random(1)));
        // Only Unix sets a mode on the builder, so elsewhere it is never mutated.
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        match builder.create(&dir) {
            Ok(()) => return Ok(dir),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "no unused folder name"))
}

fn write_synced(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut f = std::fs::File::create(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

fn write_atomically(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    write_synced(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, path)).map_err(|err| {
        let _ = std::fs::remove_file(&tmp);
        io_error(path, err)
    })
}

fn io_error(path: &Path, err: std::io::Error) -> EngineError {
    EngineError::Io(format!("{}: {err}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::open_session;
    use craft_audio::AudioBuffer;

    #[test]
    fn unique_folders_are_new_and_owner_only() {
        let parent = std::env::temp_dir().join(format!("soundcraft-unique-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&parent);
        std::fs::create_dir_all(&parent).unwrap();
        let (a, b) = (create_unique_folder(&parent, "T").unwrap(), create_unique_folder(&parent, "T").unwrap());
        assert_ne!(a, b);
        assert!(a.is_dir() && a.parent() == Some(parent.as_path()));
        assert_eq!(a.file_name().unwrap().len(), "T-".len() + 32);
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&a).unwrap().permissions()) & 0o777, 0o700);
        assert!(create_unique_folder(&parent.join("missing"), "T").is_err(), "no parents are made");
        for bad in ["../outside", "a/b", "a\\b", "..", ".", "", "/abs"] {
            assert!(create_unique_folder(&parent, bad).is_err(), "{bad:?} is not a single name");
        }
        let _ = std::fs::remove_dir_all(&parent);
    }

    use serde_json::json;
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};

    /// Recovery loads document edits without re-enabling live inputs from an autosave.
    #[test]
    fn recovered_live_input_states_start_disabled() {
        let root = folder("live-input-recovery");
        let mut e = Engine::default();
        e.execute("track.new", &json!({})).unwrap();
        let track = e.session().tracks[0].id;
        e.execute("mix.record_arm", &json!({"tracks": [track.0], "value": true})).unwrap();
        e.execute("mix.input_monitor", &json!({"tracks": [track.0], "value": true})).unwrap();
        e.execute("mix.volume", &json!({"tracks": [track.0], "db": -6.0})).unwrap();
        let mut autosave = Autosave::create(&root, "Live inputs").unwrap();
        autosave.write(e.session(), None, None).unwrap();
        drop(autosave);
        let mut recovered = Engine::default();
        recover(&mut recovered, &leftovers(&root)[0]).unwrap();
        let mixer = &recovered.session().track(track).unwrap().mixer;
        assert!(!mixer.record_arm && !mixer.input_monitor);
        assert_eq!(mixer.volume_db, -6.0);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("soundcraft-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// Moves a saved session file's mtime a second into the past. Filesystems with coarse
    /// timestamps (tmpfs) can give it and an autosave written right after it the same mtime,
    /// and `leftovers` only offers autosaves strictly newer than the file they came from.
    fn backdate(path: &Path) {
        let then = SystemTime::now() - Duration::from_secs(1);
        std::fs::File::options().write(true).open(path).unwrap().set_modified(then).unwrap();
    }

    fn record(e: &mut Engine, level: f32) {
        let before = e.session_arc();
        let s = e.session_mut();
        let t = match s.tracks.first() {
            Some(t) => t.id,
            None => s.add_track(TrackKind::Audio, ChannelFormat::Mono, None),
        };
        let src =
            crate::io::add_source(s, "Audio 1_01", AudioBuffer { sample_rate: 48_000, channels: vec![vec![level; 4_800]] }, None, FileFormat::Wav);
        let id = s.new_clip_id();
        crate::edit::place_clip(s, t, Clip::audio(id, "Audio 1_01", src, 0, 0, 4_800));
        e.push_undo("Record", before);
    }

    fn levels(e: &Engine) -> Vec<f32> {
        let s = e.session();
        s.sources.iter().map(|src| s.pool.get(src.id).map_or(f32::NAN, |a| a.buffer.channels[0][0])).collect()
    }

    #[test]
    fn saved_audio_is_referenced_and_takes_are_copied_once() {
        let dir = folder("autosave-copies");
        let path = dir.join("Song/Song.scraft");
        let mut e = Engine::default();
        record(&mut e, 0.5);
        crate::io::save_session(&mut e, &path.to_string_lossy()).unwrap();
        backdate(&path);
        record(&mut e, -0.25);
        let mut a = Autosave::create(&dir.join("Autosave"), "Song").unwrap();
        a.write(e.session(), e.path.as_deref(), None).unwrap();
        a.write(e.session(), e.path.as_deref(), None).unwrap();
        assert_eq!(std::fs::read_dir(a.dir.join("Audio Files")).unwrap().count(), 1);
        drop(a);
        let left = leftovers(&dir.join("Autosave"));
        let mut r = Engine::default();
        assert_eq!(recover(&mut r, &left[0]).unwrap(), Vec::<String>::new());
        let paths: Vec<_> = r.session().sources.iter().map(|s| (s.path.starts_with("Audio Files/"), s.unsaved)).collect();
        assert_eq!(paths, [(true, false), (false, true)]);
        assert_eq!(levels(&r), [0.5, -0.25]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sources_sharing_one_buffer_share_one_copy() {
        let dir = folder("autosave-aliases");
        let mut e = Engine::default();
        record(&mut e, 0.5);
        // Nine more source ids over the same decoded audio, as a session file may declare.
        let s = e.session_mut();
        let (src, audio) = (s.sources[0].clone(), s.pool.get(s.sources[0].id).cloned().unwrap());
        for _ in 0..9 {
            let id = SourceId(s.alloc());
            s.sources.push(soundcraft_model::Source { id, ..src.clone() });
            s.pool.insert(id, audio.clone());
        }
        let mut a = Autosave::create(&dir.join("Autosave"), "Song").unwrap();
        a.write(e.session(), None, None).unwrap();
        assert_eq!(std::fs::read_dir(a.dir.join("Audio Files")).unwrap().count(), 1, "one file for the ten ids");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_take_recorded_after_undo_gets_its_own_copy() {
        let dir = folder("autosave-undo");
        let mut e = Engine::default();
        record(&mut e, 0.5);
        let mut a = Autosave::create(&dir, "Untitled").unwrap();
        a.write(e.session(), None, None).unwrap();
        e.execute("edit.undo", &json!({})).unwrap();
        record(&mut e, -0.25);
        a.write(e.session(), None, None).unwrap();
        drop(a);
        let mut r = Engine::default();
        recover(&mut r, &leftovers(&dir)[0]).unwrap();
        assert_eq!(levels(&r), [-0.25]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_writer_saves_the_newest_change_and_drops_the_folder_when_done() {
        let root = folder("autosave-writer");
        let w = Autosaver::new(root.clone());
        let mut e = Engine::default();
        for _ in 0..5 {
            record(&mut e, 0.5);
            w.write(e.session_arc(), None, None);
        }
        w.flush().unwrap();
        let file = std::fs::read_dir(&root).unwrap().flatten().map(|d| d.path().join(SESSION)).collect::<Vec<_>>();
        let mut r = Engine::default();
        open_session(&mut r, &file[0]).unwrap();
        assert_eq!((file.len(), r.session().sources.len()), (1, 5));
        w.close(false);
        w.flush().unwrap();
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
        record(&mut e, 0.5);
        w.write(e.session_arc(), None, None);
        drop(w);
        let mut r = Engine::default();
        recover(&mut r, &leftovers(&root)[0]).unwrap();
        assert_eq!(r.session().sources.len(), 6);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Autosaves are unsaved work: on Unix the folders the autosaver makes are owner-only, and an
    /// autosave root that already exists keeps its mode.
    #[cfg(unix)]
    #[test]
    fn the_autosaver_makes_owner_only_folders() {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let base = folder("autosave-modes");
        let mut e = Engine::default();
        record(&mut e, 0.5);
        // A root that doesn't exist yet is made with the first autosave, owner-only like the
        // session's folder and the audio copied into it.
        let new = base.join("Autosave");
        let w = Autosaver::new(new.clone());
        w.write(e.session_arc(), None, None);
        w.flush().unwrap();
        let session = std::fs::read_dir(&new).unwrap().flatten().map(|d| d.path()).next().unwrap();
        assert_eq!((mode(&new), mode(&session), mode(&session.join("Audio Files"))), (0o700, 0o700, 0o700));
        w.close(false);
        w.flush().unwrap();
        // A root that already exists keeps its mode; the folders made inside it are owner-only.
        let old = base.join("old");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o755)).unwrap();
        let w = Autosaver::new(old.clone());
        w.write(e.session_arc(), None, None);
        w.flush().unwrap();
        let session = std::fs::read_dir(&old).unwrap().flatten().map(|d| d.path()).next().unwrap();
        assert_eq!((mode(&old), mode(&session)), (0o755, 0o700));
        // A session never saved records its takes into `<name>/Audio Files` under the root. Both
        // are made owner-only, and so is `Audio Files` in a take folder an earlier version left.
        let takes = old.join("Untitled").join("Audio Files");
        create_folder(&takes).unwrap();
        assert_eq!((mode(&old.join("Untitled")), mode(&takes)), (0o700, 0o700));
        let earlier = old.join("Earlier");
        std::fs::create_dir_all(&earlier).unwrap();
        std::fs::set_permissions(&earlier, std::fs::Permissions::from_mode(0o755)).unwrap();
        create_folder(&earlier.join("Audio Files")).unwrap();
        assert_eq!((mode(&earlier), mode(&earlier.join("Audio Files"))), (0o755, 0o700));
        w.close(false);
        w.flush().unwrap();
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_take_still_recording_at_a_crash_is_placed_on_recovery() {
        use crate::io::Take;
        let dir = folder("autosave-take");
        let root = dir.join("Autosave");
        let mut e = Engine::default();
        let track =
            soundcraft_model::TrackId(e.execute("track.new", &json!({"name": "Vox", "format": "mono"})).unwrap()["tracks"][0].as_u64().unwrap());
        let take = root.join(sanitize_name(&e.session().name)).join("Audio Files/Vox_01.wav");
        std::fs::create_dir_all(take.parent().unwrap()).unwrap();
        let audio: Vec<u8> = (0..480).flat_map(|i| (i as f32 / 1000.0).to_le_bytes()).collect();
        std::fs::write(&take, [craft_audio::wav_float_header(48_000, 1, 100).unwrap(), audio].concat()).unwrap();
        let plan = Recording {
            start: 48_000,
            pass: None,
            punch: None,
            rate: 48_000,
            takes: vec![Take { track, path: take, channels: 1, split_mono: false }],
            regions: Vec::new(),
        };
        let clips = |e: &Engine| e.session().track(track).unwrap().clips().iter().map(|c| (c.start, c.length)).collect::<Vec<_>>();
        let w = Autosaver::new(root.clone());
        w.write(e.session_arc(), None, Some(plan.clone()));
        drop(w);
        let left = leftovers(&root);
        assert!(left[0].recording);
        let mut r = Engine::default();
        recover(&mut r, &left[0]).unwrap();
        assert_eq!(clips(&r), [(48_000, 480)], "all of the take, its last second included");
        discard(&left[0]);
        let w = Autosaver::new(root.clone());
        w.write(r.session_arc(), None, Some(plan));
        drop(w);
        let mut again = Engine::default();
        recover(&mut again, &leftovers(&root)[0]).unwrap();
        assert_eq!((clips(&again), again.session().sources.len()), (vec![(48_000, 480)], 1), "placed once");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn overlapping_unfinished_track_punches_recover_at_independent_starts() {
        use crate::io::Take;
        use soundcraft_model::TrackId;

        let dir = Gone(folder("autosave-independent-punches"));
        let root = dir.0.join("Autosave");
        let mut engine = Engine::default();
        let folder = root.join(sanitize_name(&engine.session().name)).join("Audio Files");
        std::fs::create_dir_all(&folder).unwrap();
        let fixtures = [("Later", 2_041, vec![-0.25_f32; 800]), ("Earlier", 1_029, vec![0.375_f32; 1_600])];
        let mut plans = Vec::new();
        for (name, start, samples) in &fixtures {
            let track = TrackId(engine.execute("track.new", &json!({"name":name,"format":"mono"})).unwrap()["tracks"][0].as_u64().unwrap());
            let path = folder.join(format!("{name}.wav"));
            let mut bytes = craft_audio::wav_float_header(48_000, 1, 16).unwrap();
            bytes.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
            std::fs::write(&path, bytes).unwrap();
            plans.push(Recording {
                start: *start,
                pass: None,
                punch: None,
                rate: 48_000,
                takes: vec![Take { track, path, channels: 1, split_mono: false }],
                regions: Vec::new(),
            });
        }
        let writer = Autosaver::new(root.clone());
        writer.write_recordings(engine.session_arc(), None, plans.clone());
        writer.flush().unwrap();
        drop(writer);
        let crash = leftovers(&root).remove(0);
        assert!(crash.recording);
        let mut reopened = Engine::default();
        assert!(recover(&mut reopened, &crash).unwrap().is_empty());
        let session = reopened.session();
        for (plan, (_, start, samples)) in plans.iter().zip(fixtures) {
            let [clip] = session.track(plan.takes[0].track).unwrap().clips() else { panic!("each punch should recover once") };
            assert_eq!((clip.start, clip.length), (start, samples.len() as i64));
            assert_eq!(session.pool.get(clip.source().unwrap()).unwrap().buffer.channels[0], samples);
        }
    }

    #[test]
    fn a_split_take_recovers_complete_common_frames_and_is_not_placed_twice() {
        use crate::io::Take;
        let dir = Gone(folder("autosave-linked-take"));
        let root = dir.0.join("Autosave");
        let mut engine = Engine::default();
        let track = soundcraft_model::TrackId(
            engine.execute("track.new", &json!({"name": "Stereo", "format": "stereo"})).unwrap()["tracks"][0].as_u64().unwrap(),
        );
        let path = root.join(sanitize_name(&engine.session().name)).join("Audio Files/Stereo_01.wav");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let take = Take { track, path, channels: 2, split_mono: true };
        for (path, samples) in take.paths(1).iter().zip([vec![0.25f32, 0.5, 1.0], vec![-0.5f32, -0.25]]) {
            let audio: Vec<_> = samples.into_iter().flat_map(f32::to_le_bytes).collect();
            std::fs::write(path, [take_header(1, 48_000, 1).unwrap(), audio].concat()).unwrap();
        }
        let plan = Recording { start: 48_000, pass: None, punch: None, rate: 48_000, takes: vec![take], regions: Vec::new() };
        let writer = Autosaver::new(root.clone());
        writer.write(engine.session_arc(), None, Some(plan.clone()));
        drop(writer);
        let first = leftovers(&root).remove(0);
        recover(&mut engine, &first).unwrap();
        discard(&first);

        let writer = Autosaver::new(root.clone());
        writer.write(engine.session_arc(), None, Some(plan));
        drop(writer);
        recover(&mut engine, &leftovers(&root)[0]).unwrap();
        let session = engine.session();
        assert_eq!(session.sources.len(), 1);
        let clips = session.track(track).unwrap().clips();
        assert_eq!((clips.len(), clips[0].start, clips[0].length), (1, 48_000, 2));
        assert_eq!(session.pool.get(session.sources[0].id).unwrap().buffer.channels, [vec![0.25, 0.5], vec![-0.5, -0.25]]);
    }

    /// A take that went on in more files before the crash is placed whole: the full files as they
    /// are, the last one repaired, end to end.
    #[test]
    fn a_take_in_several_files_at_a_crash_is_placed_whole_on_recovery() {
        use crate::io::Take;
        let dir = folder("autosave-take-files");
        let root = dir.join("Autosave");
        let mut e = Engine::default();
        let track =
            soundcraft_model::TrackId(e.execute("track.new", &json!({"name": "Vox", "format": "mono"})).unwrap()["tracks"][0].as_u64().unwrap());
        let take = root.join(sanitize_name(&e.session().name)).join("Audio Files/Vox_01.wav");
        std::fs::create_dir_all(take.parent().unwrap()).unwrap();
        let audio = |n: usize| (0..n).flat_map(|i| (i as f32 / 1000.0).to_le_bytes()).collect::<Vec<u8>>();
        std::fs::write(&take, [take_header(1, 48_000, 300).unwrap(), audio(300)].concat()).unwrap();
        std::fs::write(take_part(&take, 2), [take_header(1, 48_000, 300).unwrap(), audio(300)].concat()).unwrap();
        std::fs::write(take_part(&take, 3), [take_header(1, 48_000, 100).unwrap(), audio(250)].concat()).unwrap();
        let plan = Recording {
            start: 48_000,
            pass: None,
            punch: None,
            rate: 48_000,
            takes: vec![Take { track, path: take, channels: 1, split_mono: false }],
            regions: Vec::new(),
        };
        let w = Autosaver::new(root.clone());
        w.write(e.session_arc(), None, Some(plan));
        drop(w);
        let mut r = Engine::default();
        recover(&mut r, &leftovers(&root)[0]).unwrap();
        let clips: Vec<_> = r.session().track(track).unwrap().clips().iter().map(|c| (c.name.clone(), c.start, c.length)).collect();
        assert_eq!(clips, [("Vox_01".into(), 48_000, 300), ("Vox_01-2".into(), 48_300, 300), ("Vox_01-3".into(), 48_600, 250)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A take's parts after an empty one, or one that isn't a take, are not recovered: the take
    /// ends there, as where they go depends on what it holds.
    #[test]
    fn recovery_stops_a_take_at_a_part_that_holds_nothing() {
        use crate::io::Take;
        for (case, second) in [("empty", take_header(1, 48_000, 0).unwrap()), ("not a take", b"not audio".repeat(8))] {
            let dir = folder(&format!("autosave-take-stops-{}", case.replace(' ', "-")));
            let root = dir.join("Autosave");
            let mut e = Engine::default();
            let track =
                soundcraft_model::TrackId(e.execute("track.new", &json!({"name": "Vox", "format": "mono"})).unwrap()["tracks"][0].as_u64().unwrap());
            let take = root.join(sanitize_name(&e.session().name)).join("Audio Files/Vox_01.wav");
            std::fs::create_dir_all(take.parent().unwrap()).unwrap();
            let audio = |n: usize| (0..n).flat_map(|i| (i as f32 / 1000.0).to_le_bytes()).collect::<Vec<u8>>();
            std::fs::write(&take, [take_header(1, 48_000, 300).unwrap(), audio(300)].concat()).unwrap();
            std::fs::write(take_part(&take, 2), &second).unwrap();
            std::fs::write(take_part(&take, 3), [take_header(1, 48_000, 200).unwrap(), audio(200)].concat()).unwrap();
            let plan = Recording {
                start: 0,
                pass: None,
                punch: None,
                rate: 48_000,
                takes: vec![Take { track, path: take, channels: 1, split_mono: false }],
                regions: Vec::new(),
            };
            let w = Autosaver::new(root.clone());
            w.write(e.session_arc(), None, Some(plan));
            drop(w);
            let mut r = Engine::default();
            recover(&mut r, &leftovers(&root)[0]).unwrap();
            let clips: Vec<_> = r.session().track(track).unwrap().clips().iter().map(|c| c.name.clone()).collect();
            assert_eq!(clips, ["Vox_01"], "part 2 {case}: part 3 isn't placed");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn recovery_never_writes_a_file_that_isnt_a_take_in_a_take_folder() {
        use crate::io::Take;
        let dir = folder("autosave-hostile-take");
        let root = dir.join("Autosave");
        let mut e = Engine::default();
        let track =
            soundcraft_model::TrackId(e.execute("track.new", &json!({"name": "Vox", "format": "mono"})).unwrap()["tracks"][0].as_u64().unwrap());
        let takes = root.join(sanitize_name(&e.session().name)).join("Audio Files");
        std::fs::create_dir_all(&takes).unwrap();
        let wav = [craft_audio::wav_float_header(48_000, 1, 0).unwrap(), vec![0; 4_000]].concat();
        let text = b"not audio at all, but long enough to be mistaken for a header if nobody looked at it ......".repeat(4);
        // another app's WAV with its own metadata where the recorder reserves room, chunk sizes unchanged
        let mut tagged = wav.clone();
        tagged[12..48].copy_from_slice(b"LIST\x1c\0\0\0INFOISFT\x10\0\0\0another recorder");
        let files = [
            (takes.join("notes.wav"), text.clone()),
            (dir.join("Elsewhere/Vox_01.wav"), wav.clone()),
            (takes.join("../Vox_02.wav"), wav.clone()),
            (takes.join("Vox_04.wav"), tagged),
        ];
        for (path, bytes) in &files {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        // Only the symlink case below adds to it, and symlinks are a Unix-only part of the test.
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut paths: Vec<PathBuf> = files.iter().map(|(p, _)| p.clone()).collect();
        #[cfg(unix)]
        {
            let link = takes.join("Vox_03.wav");
            std::os::unix::fs::symlink(&files[1].0, &link).unwrap();
            paths.push(link);
        }
        let plan = Recording {
            start: 0,
            pass: None,
            punch: None,
            rate: 48_000,
            takes: paths.iter().map(|p| Take { track, path: p.clone(), channels: 1, split_mono: false }).collect(),
            regions: Vec::new(),
        };
        let w = Autosaver::new(root.clone());
        w.write(e.session_arc(), None, Some(plan));
        drop(w);
        let mut r = Engine::default();
        let skipped = recover(&mut r, &leftovers(&root)[0]).unwrap();
        assert_eq!(skipped.len(), paths.len(), "{skipped:?}");
        assert!(r.session().sources.is_empty());
        for (path, bytes) in &files {
            assert_eq!(&std::fs::read(path).unwrap(), bytes, "{} untouched", path.display());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A test folder, removed when the test ends, passed or not.
    struct Gone(PathBuf);

    impl Drop for Gone {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn an_autosave_too_large_to_open_writes_nothing_and_keeps_the_last() {
        // #892, with the limit lowered for this test: a refused autosave makes no audio copies
        // and keeps the last autosave and its copies as they were.
        let dir = Gone(folder("autosave-too-large"));
        let mut e = Engine::default();
        record(&mut e, 0.5);
        let mut a = Autosave::create(&dir.0.join("Autosave"), "Song").unwrap();
        a.write(e.session(), None, None).unwrap();
        let state = |a: &Autosave| {
            let mut files: Vec<String> =
                std::fs::read_dir(a.dir.join("Audio Files")).unwrap().map(|f| f.unwrap().file_name().to_string_lossy().into_owned()).collect();
            files.sort();
            let copies: Vec<(SourceId, String)> = a.copies.iter().map(|(id, (_, name))| (*id, name.clone())).collect();
            (files, copies, a.next, std::fs::read_to_string(a.dir.join(SESSION)).unwrap())
        };
        let before = state(&a);
        record(&mut e, 0.25);
        {
            let _limit = crate::io::SessionLimit::set(before.3.len() as u64);
            for _ in 0..2 {
                let err = a.write(e.session(), None, None).unwrap_err().to_string();
                assert!(err.starts_with("the autosave is too large to save"), "{err}");
                assert!(state(&a) == before);
            }
            // The writer thread reports it as it reports any failed autosave.
            let failure = Arc::new(Mutex::new(None));
            let pending = Some((e.session_arc(), None, Vec::new()));
            let mut w = Writer { root: dir.0.join("Writer"), failure: Arc::clone(&failure), folder: None, pending, last: None, written: Ok(()) };
            w.write_pending();
            let reported = failure.lock().unwrap().take().unwrap_or_default();
            assert!(reported.starts_with("the autosave is too large to save"), "{reported}");
        }
        a.write(e.session(), None, None).unwrap();
        let after = state(&a);
        assert_eq!((after.0.len(), after.1.len()), (2, 2));
        assert!(after.0.contains(&before.0[0]));
    }

    #[test]
    fn a_leftover_is_named_from_its_session_without_reading_a_huge_one() {
        // #892: the name is read on its own, and an autosave too large to open is not read.
        let dir = Gone(folder("autosave-names"));
        std::fs::create_dir_all(&dir.0).unwrap();
        let file = dir.0.join(SESSION);
        let s = Session { name: "Song".into(), ..Session::default() };
        std::fs::write(&file, s.to_json().unwrap()).unwrap();
        assert_eq!(saved_name(&file).as_deref(), Some("Song"));
        std::fs::write(&file, r#"{"name": 5}"#).unwrap();
        assert_eq!(saved_name(&file), None);
        std::fs::File::create(&file).unwrap().set_len(crate::io::MAX_SESSION_BYTES + 1).unwrap();
        assert_eq!(saved_name(&file), None);
        assert_eq!(saved_name(&dir.0.join("none")), None);
    }

    #[test]
    fn a_take_header_is_one_the_recorder_writes_for_its_frames() {
        let header = |frames| take_header(2, 48_000, frames).unwrap();
        for frames in [0, 1, 48_000, 1 << 31] {
            assert!(is_take_header(&header(frames), 2, 48_000), "{frames} frames");
        }
        assert!(header(1 << 31).starts_with(b"RF64"));
        assert!(!is_take_header(&header(10), 1, 48_000));
        assert!(!is_take_header(&header(10), 2, 44_100));
        let mut odd = header(10);
        let at = odd.len() - 4;
        odd[at..].copy_from_slice(&79u32.to_le_bytes());
        assert!(!is_take_header(&odd, 2, 48_000), "a data size that isn't whole frames");
        let mut fact = header(10);
        let at = fact.len() - 12;
        fact[at..at + 4].copy_from_slice(&11u32.to_le_bytes());
        assert!(!is_take_header(&fact, 2, 48_000), "a frame count the data doesn't hold");
    }

    #[test]
    fn recovery_repairs_a_checkpointed_aiff_without_reading_a_partial_frame() {
        use soundcraft_model::recording::{RecordingFormat, TakeHeader};
        let dir = Gone(folder("recover-aiff-take"));
        std::fs::create_dir_all(&dir.0).unwrap();
        let file = dir.0.join("Part.aif");
        let header = TakeHeader::new(RecordingFormat::Aiff, 48_000, 2).unwrap();
        let mut bytes = header.bytes(1).unwrap();
        bytes.extend([0.25f32, -0.75, 0.5, 0.625, 0.0].into_iter().flat_map(f32::to_be_bytes));
        std::fs::write(&file, &bytes).unwrap();
        let folders = [std::fs::canonicalize(&dir.0).unwrap()];
        assert_eq!(repair_take(&file, &folders, 2, 48_000).unwrap(), 2);
        let recorded = std::fs::read(file).unwrap();
        assert_eq!(&recorded[..header.header_bytes()], header.bytes(2).unwrap());
        let (_, audio) = craft_audio::decode(&recorded, None).unwrap();
        assert_eq!(audio.channels, [vec![0.25, 0.5], vec![-0.75, 0.625]]);
    }

    #[test]
    fn sessions_started_together_get_folders_of_their_own() {
        // #579: the folder name has millisecond resolution, so two sessions created back to back
        // shared one folder and the second overwrote the first's unsaved work.
        let dir = folder("autosave-unique");
        let root = dir.join("Autosave");
        let made: Vec<Autosave> = (0..20).map(|_| Autosave::create(&root, "Song").unwrap()).collect();
        let mut dirs: Vec<&PathBuf> = made.iter().map(|a| &a.dir).collect();
        dirs.sort();
        dirs.dedup();
        assert_eq!(dirs.len(), made.len());
        drop(made);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unsaved_work_is_offered_once_its_session_closes() {
        let dir = folder("autosave-leftovers");
        let path = dir.join("Song.scraft").to_string_lossy().into_owned();
        let root = dir.join("Autosave");
        std::fs::create_dir_all(&dir).unwrap();
        let mut e = Engine::default();
        crate::io::save_session(&mut e, &path).unwrap();
        backdate(Path::new(&path));
        record(&mut e, 0.5);
        let mut a = Autosave::create(&root, "Song").unwrap();
        a.write(e.session(), e.path.as_deref(), None).unwrap();
        assert!(leftovers(&root).is_empty());
        drop(a);
        let left = leftovers(&root);
        assert_eq!((left.len(), left[0].name.as_str(), left[0].origin.as_deref()), (1, "Song", Some(path.as_str())));
        let mut r = Engine::default();
        recover(&mut r, &left[0]).unwrap();
        assert!(r.is_dirty());
        r.execute("session.save", &json!({})).unwrap();
        assert!(leftovers(&root).is_empty());
        assert!(!left[0].dir.exists());
        let mut reopened = Engine::default();
        open_session(&mut reopened, &path).unwrap();
        assert_eq!(levels(&reopened), [0.5]);
        Autosave::create(&root, "Song").unwrap().discard();
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
