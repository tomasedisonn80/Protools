//! Explicit SoundCraft shared-directory projects. A synchronized snapshot is separate from
//! the local working document, so local edits and an offline open cannot change the shared file.
pub(crate) mod checkpoints;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod collaboration;
mod files;
mod recovery;
mod revisions;
mod transfer;
use crate::cmd::{CommandSpec, bad, str_param};
use crate::{Engine, EngineError, Result, cmd, file_access, io};
pub use checkpoints::{Checkpoint, list_checkpoints};
use files::{OwnedDirectory, child_dir, digest, directory_id, error, existing_dir, leaf_path, parent, stamp, valid_id};
pub use recovery::recoverable_cache_entries;
pub use revisions::{Revision, list_revisions, update_revision};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const OPEN: &str = "shared_project.open";
const CACHE_ENTRY: &str = "entry.json";
const CACHE_OWNER: &str = "owner.json";
const CACHE_LOCK: &str = "cache.lock";
const WORK_ENTRY: &str = "work.json";
const SCHEMA: u8 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheEntry {
    schema: u8,
    pub id: String,
    pub source: PathBuf,
    pub name: String,
    pub snapshot: String,
    /// UTC seconds since the Unix epoch.
    pub synchronized_at: u64,
}

impl CacheEntry {
    /// The original basename inside a managed snapshot or working folder.
    pub fn document_path(&self, folder: &Path) -> Result<PathBuf> {
        let filename = self.source.file_name().ok_or_else(|| error(&self.source, "missing shared project filename"))?;
        Ok(folder.join(filename))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenMode {
    Synchronized,
    Offline,
    Revision,
}

#[derive(Serialize, Deserialize)]
struct WorkEntry {
    schema: u8,
    id: String,
    mode: OpenMode,
    revision_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheStatus {
    pub entry: CacheEntry,
    pub working_path: Option<PathBuf>,
    pub mode: Option<OpenMode>,
    pub revision_id: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct CacheOwner {
    schema: u8,
    id: String,
}

pub fn replaces_session(id: &str) -> bool {
    matches!(id, OPEN | recovery::RECOVER | revisions::RESTORE | transfer::CREATE | checkpoints::RESTORE)
}

pub(crate) fn specs() -> Vec<CommandSpec> {
    let mut commands = vec![
        cmd!(noundo "shared_project.open", "Shared Projects...", ["File"], None,
            "{cache_root, source} to synchronize, or {cache_root, id, offline:true} to reopen the cached snapshot", available, open),
        cmd!(noundo "shared_project.validate_cache_root", "Validate Shared Project Cache Folder", [], None, "{cache_root}", available, |_, params| {
            let path = parameter_path(params, "cache_root", "shared_project.validate_cache_root")?;
            let root = existing_dir(&path, true)?;
            let probe = OwnedDirectory::private(&root, ".soundcraft-cache-check")?;
            io::remove_dir_checked(&probe.path).map_err(|why| error(&probe.path, why))?;
            Ok(json!({"cache_root": leaf_path(&root)?}))
        }),
        cmd!(query "shared_project.cache_entries", "Cached Shared Projects", [], None, "{cache_root}", available, |_, params| {
            Ok(json!({ "entries": cache_entries(&parameter_path(params, "cache_root", "shared_project.cache_entries")?)? }))
        }),
        cmd!(query "shared_project.status", "Shared Project Status...", ["File"], None, "{cache_root?, id?}", available, status),
    ];
    #[cfg(not(target_arch = "wasm32"))]
    commands.extend(collaboration::specs());
    commands.extend(checkpoints::specs());
    commands.extend(recovery::specs());
    commands.extend(transfer::specs());
    commands.extend(revisions::specs());
    commands
}

fn available(_: &Engine) -> std::result::Result<(), String> {
    if cfg!(target_arch = "wasm32") { Err("Shared directories require the desktop filesystem".into()) } else { Ok(()) }
}

fn parameter_path(params: &Value, key: &str, command: &str) -> Result<PathBuf> {
    str_param(params, key).filter(|value| !value.trim().is_empty()).map(PathBuf::from).ok_or_else(|| bad(command, format!("`{key}` is required")))
}

/// The direct managed directory for a validated cache ID.
pub fn cache_entry_dir(root: &Path, id: &str) -> Result<PathBuf> {
    if !valid_id(id, "", 64) {
        return Err(error(root, "invalid shared project ID"));
    }
    let dir = child_dir(&existing_dir(root, false)?, id, false)?;
    let owner: CacheOwner = files::read_metadata(&dir.join(CACHE_OWNER))?;
    if owner.schema != SCHEMA || owner.id != id {
        return Err(error(&dir, "unrecognized shared project cache folder"));
    }
    Ok(dir)
}

pub fn cache_entry(root: &Path, id: &str) -> Result<CacheEntry> {
    let dir = cache_entry_dir(root, id)?;
    let entry: CacheEntry = files::read_metadata(&dir.join(CACHE_ENTRY))?;
    validate_entry(&entry, id, &dir)?;
    Ok(entry)
}

fn validate_entry(entry: &CacheEntry, id: &str, path: &Path) -> Result<()> {
    if entry.schema != SCHEMA
        || entry.id != id
        || !entry.source.is_absolute()
        || digest(leaf_path(&entry.source)?.as_bytes()) != id
        || !valid_id(&entry.snapshot, "snap-", 32)
    {
        return Err(error(path, "invalid shared project cache metadata"));
    }
    Ok(())
}

pub fn cache_entries(root: &Path) -> Result<Vec<CacheEntry>> {
    let root = existing_dir(root, false)?;
    let mut entries = Vec::new();
    for entry in io::read_dir_checked(&root).map_err(|why| error(&root, why))? {
        let entry = entry.map_err(|why| error(&root, why))?;
        if let Some(id) = entry.file_name().to_str()
            && valid_id(id, "", 64)
            && matches!(io::path_kind(&entry.path()), Ok(io::PathKind::Directory))
            && let Ok(entry) = cache_entry(&root, id)
        {
            entries.push(entry);
        }
    }
    entries.sort_by(|left, right| left.name.cmp(&right.name).then(left.id.cmp(&right.id)));
    Ok(entries)
}

fn open(engine: &mut Engine, params: &Value) -> Result<Value> {
    if engine.transport.recording {
        return Err(bad(OPEN, "stop recording before opening a shared project"));
    }
    let root = existing_dir(&parameter_path(params, "cache_root", OPEN)?, true)?;
    let offline = params.get("offline").map(|input| input.as_bool().ok_or_else(|| bad(OPEN, "`offline` must be a boolean"))).transpose()?;
    let (entry, working, mode) = if offline == Some(true) {
        let id = str_param(params, "id").ok_or_else(|| bad(OPEN, "choose a cached project ID"))?;
        let dir = cache_entry_dir(&root, id)?;
        let lease = recovery::cache_lease(&root, id, false)?;
        with_lock(&dir, || {
            let entry = cache_entry(&root, id)?;
            let snapshot = entry.document_path(&child_dir(&dir, &entry.snapshot, false)?)?;
            let working = working_copy(&dir, &entry, &snapshot, OpenMode::Offline, None, lease)?;
            Ok((entry, working, OpenMode::Offline))
        })?
    } else {
        let source = parameter_path(params, "source", OPEN)?;
        let (entry, working) = synchronize(&root, &source)?;
        (entry, working, OpenMode::Synchronized)
    };
    adopt(engine, entry, working, mode, None)
}

fn synchronize(root: &Path, source: &Path) -> Result<(CacheEntry, WorkingCopy)> {
    if !source.is_absolute() || !source.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("scraft")) {
        return Err(error(source, "choose an absolute SoundCraft .scraft file"));
    }
    file_access::check_read(source).map_err(EngineError::Io)?;
    if !matches!(io::path_kind(source), Ok(io::PathKind::File)) {
        return Err(error(source, "choose a regular SoundCraft project file"));
    }
    let source = io::canonical_path(source)?;
    let id = digest(leaf_path(&source)?.as_bytes());
    let lease = recovery::cache_lease(root, &id, false)?;
    let dir = reserve_cache(root, &id)?;
    with_lock(&dir, || {
        let (entry, mut snapshot, working) = prepare_synchronized(&dir, id, source.clone(), &source, lease)?;
        files::write_metadata(&dir.join(CACHE_ENTRY), &entry, true)?;
        snapshot.keep();
        Ok((entry, working))
    })
}

fn prepare_synchronized(
    dir: &Path,
    id: String,
    source: PathBuf,
    published_content: &Path,
    lease: io::CheckedFile,
) -> Result<(CacheEntry, OwnedDirectory, WorkingCopy)> {
    let original = files::load_complete(published_content)?;
    let snapshot = OwnedDirectory::private(dir, "snap")?;
    let entry = CacheEntry {
        schema: SCHEMA,
        id,
        name: original.session().name.clone(),
        source,
        snapshot: directory_id(&snapshot.path)?,
        synchronized_at: stamp(),
    };
    let path = entry.document_path(&snapshot.path)?;
    files::copy_portable(&original, &path, &[parent(published_content)?])?;
    let working = working_copy(dir, &entry, &path, OpenMode::Synchronized, None, lease)?;
    Ok((entry, snapshot, working))
}

struct WorkingCopy {
    lease: io::CheckedFile,
    folder: OwnedDirectory,
    session: Engine,
    path: PathBuf,
}

fn working_copy(
    dir: &Path,
    entry: &CacheEntry,
    snapshot: &Path,
    mode: OpenMode,
    revision_id: Option<&str>,
    lease: io::CheckedFile,
) -> Result<WorkingCopy> {
    let cached = files::load_complete(snapshot)?;
    let folder = OwnedDirectory::private(dir, "work")?;
    let path = entry.document_path(&folder.path)?;
    files::copy_portable(&cached, &path, &[parent(snapshot)?])?;
    let session = files::load_complete(&path)?;
    let work = WorkEntry { schema: SCHEMA, id: entry.id.clone(), mode, revision_id: revision_id.map(str::to_owned) };
    files::write_metadata(&folder.path.join(WORK_ENTRY), &work, false)?;
    Ok(WorkingCopy { lease, folder, session, path })
}

fn adopt(engine: &mut Engine, entry: CacheEntry, mut work: WorkingCopy, mode: OpenMode, revision_id: Option<String>) -> Result<Value> {
    let path = leaf_path(&work.path)?.to_owned();
    let report = CacheStatus { entry, working_path: Some(work.path), mode: Some(mode), revision_id };
    let mut report = serde_json::to_value(report).map_err(|why| EngineError::Io(why.to_string()))?;
    report["name"] = json!(work.session.session().name);
    report["path"] = json!(path);
    report["missing_plugins"] = json!(io::missing_plugins(work.session.session()));
    engine.replace_session(work.session.session().clone());
    engine.shared_cache_lease = Some(work.lease);
    engine.path = Some(path);
    work.folder.keep();
    Ok(report)
}

fn active_cache(engine: &Engine) -> Option<(PathBuf, String, WorkEntry)> {
    working_cache(Path::new(engine.path.as_deref()?))
}

fn working_cache(path: &Path) -> Option<(PathBuf, String, WorkEntry)> {
    let work = path.parent()?;
    let project = work.parent()?;
    let id = project.file_name()?.to_str()?;
    if !valid_id(work.file_name()?.to_str()?, "work-", 32) || !valid_id(id, "", 64) {
        return None;
    }
    let metadata: WorkEntry = files::read_metadata(&work.join(WORK_ENTRY)).ok()?;
    let root = project.parent()?.to_owned();
    let entry = cache_entry(&root, id).ok()?;
    let known_document = entry.document_path(work).ok()?;
    (metadata.schema == SCHEMA && metadata.id == id && path == known_document).then(|| (root, id.to_owned(), metadata))
}

/// Opening a managed working document through Open Recent also protects its cache.
pub(crate) fn lease_working_document(path: &Path) -> Result<Option<io::CheckedFile>> {
    let absolute = std::path::absolute(path).map_err(|why| error(path, why))?;
    let Some((root, id, _)) = working_cache(&absolute) else { return Ok(None) };
    let lease = recovery::cache_lease(&root, &id, false)?;
    cache_entry(&root, &id)?;
    Ok(Some(lease))
}

fn status(engine: &mut Engine, params: &Value) -> Result<Value> {
    const COMMAND: &str = "shared_project.status";
    let current = current_cache_status(engine)?;
    if params.get("cache_root").is_none() && params.get("id").is_none() {
        return serde_json::to_value(current).map_err(|why| EngineError::Io(why.to_string()));
    }
    let root = existing_dir(&parameter_path(params, "cache_root", COMMAND)?, false)?;
    let id = str_param(params, "id").ok_or_else(|| bad(COMMAND, "`id` is required"))?;
    let entry = cache_entry(&root, id)?;
    let current = current.filter(|work| work.entry.id == id && work.working_path.as_ref().is_some_and(|path| path.starts_with(&root)));
    let status = current.unwrap_or(CacheStatus { entry, working_path: None, mode: None, revision_id: None });
    serde_json::to_value(status).map_err(|why| EngineError::Io(why.to_string()))
}

pub fn current_cache_status(engine: &Engine) -> Result<Option<CacheStatus>> {
    let Some((root, id, work)) = active_cache(engine) else { return Ok(None) };
    let entry = cache_entry(&root, &id)?;
    Ok(Some(CacheStatus { entry, working_path: engine.path.as_deref().map(PathBuf::from), mode: Some(work.mode), revision_id: work.revision_id }))
}

fn reserve_cache(root: &Path, id: &str) -> Result<PathBuf> {
    let dir = root.join(id);
    file_access::check_write(&dir).map_err(EngineError::Io)?;
    match io::create_dir_checked(&dir) {
        Ok(()) => {
            files::write_metadata(&dir.join(CACHE_OWNER), &CacheOwner { schema: SCHEMA, id: id.to_owned() }, false)?;
            Ok(dir)
        }
        Err(why) if why.kind() == std::io::ErrorKind::AlreadyExists => cache_entry_dir(root, id),
        Err(why) => Err(error(&dir, why)),
    }
}

fn with_lock<T>(dir: &Path, operation: impl FnOnce() -> Result<T>) -> Result<T> {
    let lock = dir.join(CACHE_LOCK);
    files::transaction(&lock, operation)
}
