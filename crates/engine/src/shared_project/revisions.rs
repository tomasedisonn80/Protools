//! Named versions live beside the authorized shared source. Only published metadata makes a
//! completed media snapshot visible in the version history.
use super::files::{self, OwnedDirectory, child_dir, digest, directory_id, error, existing_dir, parent, stamp, valid_id};
use super::{CacheEntry, OpenMode, SCHEMA, active_cache, adopt, available, cache_entry, cache_entry_dir, parameter_path, with_lock, working_copy};
use crate::cmd::{CommandSpec, bad, str_param};
use crate::{Engine, EngineError, Result, cmd, file_access, io};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use soundcraft_model::{Session, TrackId};
use std::path::{Path, PathBuf};

pub(super) const RESTORE: &str = "shared_project.restore_revision";
const SAVE: &str = "shared_project.save_revision";
const LIST: &str = "shared_project.revisions";
const RENAME: &str = "shared_project.rename_revision";
const NOTE: &str = "shared_project.set_revision_note";
const MAX_NOTE_BYTES: usize = 2048;
const INSPECT: &str = "shared_project.inspect_revision";
const IMPORT: &str = "shared_project.import_revision_tracks";
const STORE: &str = ".soundcraft-revisions";
const RECORD: &str = "revision.json";
const OWNER: &str = "owner.json";
const LOCK: &str = "revisions.lock";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revision {
    schema: u8,
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// UTC seconds since the Unix epoch.
    pub created_at: u64,
}

#[derive(Serialize, Deserialize)]
struct HistoryOwner {
    schema: u8,
    project_file: String,
}

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "shared_project.revisions", "Shared Project Versions...", ["File"], None, "{cache_root?, id?}", available, query),
        cmd!(noundo "shared_project.save_revision", "Save Named Version", [], None, "{cache_root?, id?, name, note?: text}", available, save),
        cmd!(noundo "shared_project.rename_revision", "Rename Shared Project Version", [], None, "{cache_root?, id?, revision, name}", available, rename),
        cmd!(noundo "shared_project.set_revision_note", "Set Shared Project Version Note", [], None, "{cache_root?, id?, revision, note}", available, set_note),
        cmd!(noundo "shared_project.restore_revision", "Restore Named Version", [], None, "{cache_root?, id?, revision}", available, restore),
        cmd!(query "shared_project.inspect_revision", "Inspect Named Version", [], None, "{cache_root?, id?, revision}", available, inspect),
        cmd!(
            "shared_project.import_revision_tracks",
            "Import Named Version Tracks",
            [],
            None,
            "{cache_root?, id?, revision, tracks:[TrackId]}",
            available,
            import
        ),
    ]
}

pub(super) fn context(engine: &Engine, params: &Value, command: &str) -> Result<(PathBuf, CacheEntry)> {
    let (root, id) = if params.get("cache_root").is_some() || params.get("id").is_some() {
        let root = parameter_path(params, "cache_root", command)?;
        let id = str_param(params, "id").ok_or_else(|| bad(command, "`id` is required"))?;
        (root, id.to_owned())
    } else {
        let (root, id, _) = active_cache(engine).ok_or_else(|| bad(command, "open a shared project or choose its cache and ID"))?;
        (root, id)
    };
    let root = existing_dir(&root, false)?;
    let entry = cache_entry(&root, &id)?;
    Ok((root, entry))
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name == name.trim() && name.chars().count() <= 96 && !name.chars().any(char::is_control)
}

pub(super) fn version_name<'a>(params: &'a Value, command: &str) -> Result<&'a str> {
    str_param(params, "name")
        .map(str::trim)
        .filter(|name| valid_name(name))
        .ok_or_else(|| bad(command, "choose a version name of up to 96 characters"))
}

fn rename(engine: &mut Engine, params: &Value) -> Result<Value> {
    let id = str_param(params, "revision").ok_or_else(|| bad(RENAME, "choose a named version"))?;
    let name = version_name(params, RENAME)?;
    let (root, entry) = context(engine, params, RENAME)?;
    let revision = update_revision(&root, &entry.id, id, |revision| {
        revision.name = name.to_owned();
        Ok(())
    })?;
    Ok(json!({"revision_id":revision.id,"revision":revision}))
}

fn valid_note(note: &str) -> bool {
    note.len() <= MAX_NOTE_BYTES && note.chars().all(|character| !character.is_control() || matches!(character, '\n' | '\t'))
}

fn note_param(params: &Value, command: &str) -> Result<String> {
    let note = str_param(params, "note").ok_or_else(|| bad(command, "`note` must be text"))?;
    let note = note.replace("\r\n", "\n").replace('\r', "\n");
    valid_note(&note).then_some(note).ok_or_else(|| bad(command, "Enter a version note of up to 2,048 bytes."))
}

fn set_note(engine: &mut Engine, params: &Value) -> Result<Value> {
    let id = str_param(params, "revision").ok_or_else(|| bad(NOTE, "choose a named version"))?;
    let note = note_param(params, NOTE)?;
    let (root, entry) = context(engine, params, NOTE)?;
    let revision = update_revision(&root, &entry.id, id, |revision| {
        revision.note = note;
        Ok(())
    })?;
    Ok(json!({"revision_id": revision.id, "revision": revision}))
}

fn directory_present(path: &Path) -> Result<bool> {
    file_access::check_read(path).map_err(EngineError::Io)?;
    match io::path_kind(path) {
        Ok(io::PathKind::Directory) => Ok(true),
        Ok(_) => Err(error(path, "expected a shared revision directory")),
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(why) => Err(error(path, why)),
    }
}

fn history(entry: &CacheEntry, create: bool) -> Result<Option<PathBuf>> {
    let remote = existing_dir(parent(&entry.source)?, create)?;
    let filename = entry.source.file_name().and_then(|name| name.to_str()).ok_or_else(|| error(&remote, "invalid project filename"))?;
    if !create && !directory_present(&remote.join(STORE))? {
        return Ok(None);
    }
    let store = child_dir(&remote, STORE, create)?;
    let dir = store.join(digest(filename.as_bytes()));
    if create {
        file_access::check_write(&dir).map_err(EngineError::Io)?;
        match io::create_dir_checked(&dir) {
            Ok(()) => files::write_metadata(&dir.join(OWNER), &HistoryOwner { schema: SCHEMA, project_file: filename.into() }, false)?,
            Err(why) if why.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(why) => return Err(error(&dir, why)),
        }
    } else if !directory_present(&dir)? {
        return Ok(None);
    }
    if !directory_present(&dir)? {
        return Err(error(&dir, "shared revision directory disappeared"));
    }
    let owner: HistoryOwner = files::read_metadata(&dir.join(OWNER))?;
    if owner.schema != SCHEMA || owner.project_file != filename {
        return Err(error(&dir, "unrecognized shared revision directory"));
    }
    Ok(Some(dir))
}

fn with_history_lock<T>(dir: &Path, operation: impl FnOnce() -> Result<T>) -> Result<T> {
    let lock = dir.join(LOCK);
    files::transaction(&lock, operation)
}

fn read_revision(dir: &Path, revision: &str) -> Result<(Revision, PathBuf)> {
    if !valid_id(revision, "rev-", 32) {
        return Err(error(dir, "invalid shared revision ID"));
    }
    let folder = child_dir(dir, revision, false)?;
    let item: Revision = files::read_metadata(&folder.join(RECORD))?;
    if item.schema != SCHEMA || item.id != revision || !valid_name(&item.name) || !valid_note(&item.note) {
        return Err(error(&folder, "invalid shared revision metadata"));
    }
    Ok((item, folder))
}

fn history_entries(dir: &Path) -> Result<Vec<Revision>> {
    let mut entries = Vec::new();
    for candidate in io::read_dir_checked(dir).map_err(|why| error(dir, why))? {
        let candidate = candidate.map_err(|why| error(dir, why))?;
        if let Some(id) = candidate.file_name().to_str()
            && valid_id(id, "rev-", 32)
            && matches!(io::path_kind(&candidate.path()), Ok(io::PathKind::Directory))
            && let Ok((item, _)) = read_revision(dir, id)
        {
            entries.push(item);
        }
    }
    entries.sort_by(|left, right| right.created_at.cmp(&left.created_at).then(left.id.cmp(&right.id)));
    Ok(entries)
}

pub fn list_revisions(cache_root: &Path, project_id: &str) -> Result<Vec<Revision>> {
    let entry = cache_entry(cache_root, project_id)?;
    history(&entry, false)?.map_or_else(|| Ok(Vec::new()), |dir| history_entries(&dir))
}

fn query(engine: &mut Engine, params: &Value) -> Result<Value> {
    let (root, entry) = context(engine, params, LIST)?;
    let active = active_cache(engine).filter(|(current, id, _)| current == &root && id == &entry.id);
    Ok(json!({
        "revisions": list_revisions(&root, &entry.id)?,
        "revision_id": active.and_then(|(_, _, work)| work.revision_id),
    }))
}

fn with_revision_document<T>(
    engine: &mut Engine,
    params: &Value,
    command: &str,
    read: impl FnOnce(&mut Engine, &Session, &Path) -> Result<T>,
) -> Result<T> {
    let revision = str_param(params, "revision").ok_or_else(|| bad(command, "choose a named version"))?;
    let (_, entry) = context(engine, params, command)?;
    let dir = history(&entry, false)?.ok_or_else(|| bad(command, "there are no named versions for this shared project"))?;
    let (_, folder) = read_revision(&dir, revision)?;
    let path = entry.document_path(&folder)?;
    if !matches!(io::path_kind(&path), Ok(io::PathKind::File)) {
        return Err(error(&path, "expected a regular named version document"));
    }
    let scope = file_access::AutomationRoots::new(&[&folder], &[]).map_err(|why| error(&path, why))?;
    file_access::confine(scope.as_ref(), || {
        let content = io::read_session_text(&path)?;
        let mut document = Session::from_json(&content).map_err(|why| error(&path, why))?;
        crate::no_input::upgrade_legacy_inputs(&mut document);
        read(engine, &document, &path)
    })
}

fn inspect(engine: &mut Engine, params: &Value) -> Result<Value> {
    with_revision_document(engine, params, INSPECT, |_, document, _| {
        let tracks: Vec<_> = document
            .tracks
            .iter()
            .filter(|track| cmd::revision_track_supported(track))
            .map(|track| json!({"id":track.id,"name":track.name,"kind":track.kind}))
            .collect();
        Ok(json!({"tracks":tracks}))
    })
}

fn import(engine: &mut Engine, params: &Value) -> Result<Value> {
    let tracks: Vec<TrackId> = serde_json::from_value(params.get("tracks").cloned().unwrap_or(Value::Null))
        .map_err(|_| bad(IMPORT, "choose tracks by their saved version IDs"))?;
    with_revision_document(engine, params, IMPORT, |engine, donor, path| cmd::import_revision_tracks(engine, donor, path, &tracks))
}

fn save(engine: &mut Engine, params: &Value) -> Result<Value> {
    if engine.transport.recording {
        return Err(bad(SAVE, "stop recording before saving a named version"));
    }
    let name = version_name(params, SAVE)?;
    let note = if params.get("note").is_some() { note_param(params, SAVE)? } else { String::new() };
    let (root, entry) = context(engine, params, SAVE)?;
    let (active_root, active_id, _) =
        active_cache(engine).ok_or_else(|| bad(SAVE, "open the shared project working copy before saving a version"))?;
    if root != active_root || entry.id != active_id {
        return Err(bad(SAVE, "the selected versions belong to a different shared project"));
    }
    let working_path = engine.path.as_deref().map(Path::new).ok_or_else(|| bad(SAVE, "the working copy has no path"))?;
    let dir = history(&entry, true)?.ok_or_else(|| bad(SAVE, "the shared revision directory is unavailable"))?;
    let revision = with_history_lock(&dir, || publish(engine, working_path, &dir, name, note))?;
    Ok(json!({"revision_id":revision.id,"revision":revision}))
}

fn publish(engine: &Engine, working_path: &Path, dir: &Path, name: &str, note: String) -> Result<Revision> {
    if history_entries(dir)?.iter().any(|item| item.name.to_lowercase() == name.to_lowercase()) {
        return Err(bad(SAVE, "a version with that name is already saved"));
    }
    let mut folder = OwnedDirectory::shared(dir, "rev")?;
    let filename = working_path.file_name().ok_or_else(|| error(working_path, "missing shared project filename"))?;
    let project = folder.path.join(filename);
    files::copy_portable(engine, &project, &[parent(working_path)?])?;
    files::load_complete(&project)?;
    let revision = Revision { schema: SCHEMA, id: directory_id(&folder.path)?, name: name.to_owned(), note, created_at: stamp() };
    files::write_metadata(&folder.path.join(RECORD), &revision, true)?;
    folder.keep();
    Ok(revision)
}

fn restore(engine: &mut Engine, params: &Value) -> Result<Value> {
    if engine.transport.recording {
        return Err(bad(RESTORE, "stop recording before restoring a named version"));
    }
    let revision = str_param(params, "revision").ok_or_else(|| bad(RESTORE, "choose a named version"))?;
    let (root, entry) = context(engine, params, RESTORE)?;
    let history = history(&entry, false)?.ok_or_else(|| bad(RESTORE, "there are no named versions for this shared project"))?;
    let (version, snapshot) = read_revision(&history, revision)?;
    let lease = super::recovery::cache_lease(&root, &entry.id, false)?;
    let dir = cache_entry_dir(&root, &entry.id)?;
    let work = with_lock(&dir, || working_copy(&dir, &entry, &entry.document_path(&snapshot)?, OpenMode::Revision, Some(revision), lease))?;
    let mut report = adopt(engine, entry, work, OpenMode::Revision, Some(revision.to_owned()))?;
    report["revision"] = json!(version);
    Ok(report)
}

/// Update a named version's metadata under the same lock as history publication. The version
/// identity and creation time stay fixed, and its stored session and media are never rewritten.
pub fn update_revision(cache_root: &Path, project_id: &str, revision_id: &str, edit: impl FnOnce(&mut Revision) -> Result<()>) -> Result<Revision> {
    let entry = cache_entry(cache_root, project_id)?;
    let dir = history(&entry, false)?.ok_or_else(|| error(cache_root, "this project has no named versions"))?;
    with_history_lock(&dir, || {
        let (mut revision, folder) = read_revision(&dir, revision_id)?;
        let created_at = revision.created_at;
        edit(&mut revision)?;
        if revision.id != revision_id || revision.created_at != created_at || !valid_name(&revision.name) || !valid_note(&revision.note) {
            return Err(error(&folder, "invalid version metadata update"));
        }
        if history_entries(&dir)?.iter().any(|other| other.id != revision.id && other.name.to_lowercase() == revision.name.to_lowercase()) {
            return Err(error(&folder, "a version with that name is already saved"));
        }
        files::write_metadata(&folder.join(RECORD), &revision, true)?;
        Ok(revision)
    })
}
