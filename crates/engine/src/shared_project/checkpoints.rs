//! Local, portable checkpoints keyed by the stable named-version identity.
use super::files::{self, OwnedDirectory, child_dir, directory_id, error, existing_dir, parent, valid_id};
use super::{
    CacheEntry, OpenMode, SCHEMA, active_cache, adopt, available, cache_entry_dir, recovery, revisions, with_lock, working_cache, working_copy,
};
use crate::cmd::{CommandSpec, bad, str_param};
use crate::{Engine, Result, cmd, io};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use soundcraft_model::Session;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const LIST: &str = "shared_project.checkpoints";
const SAVE: &str = "shared_project.save_checkpoint";
pub(super) const RESTORE: &str = "shared_project.restore_checkpoint";
const REMOVE: &str = "shared_project.remove_checkpoint";
const ROOT: &str = ".soundcraft-checkpoints";
const META: &str = "checkpoint.json";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Checkpoint {
    schema: u8,
    pub id: String,
    project: String,
    pub revision_id: String,
    pub name: Option<String>,
    /// UTC microseconds since the Unix epoch.
    pub created_at: u64,
}

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "shared_project.checkpoints", "Shared Project Checkpoints...", ["File"], None, "{cache_root?, id?}", available, query),
        cmd!(noundo "shared_project.save_checkpoint", "Save Version Milestone", [], None, "{name}", available, save),
        cmd!(noundo "shared_project.restore_checkpoint", "Restore Version Checkpoint", [], None, "{cache_root?, id?, checkpoint}", available, restore),
        cmd!(noundo "shared_project.remove_checkpoint", "Remove Version Checkpoint", [], None,
            "{cache_root?, id?, revision, checkpoint, confirm:true}", available, remove),
        cmd!(noundo "shared_project.apply_checkpoint_retention", "Apply Version Checkpoint Retention", [], None, "{cache_root?, id?, revision?, keep}", available, apply_retention),
    ]
}

fn shelf(root: &Path, id: &str, create: bool) -> Result<Option<PathBuf>> {
    let root = existing_dir(root, create)?;
    if !valid_id(id, "", 64) {
        return Err(error(&root, "invalid shared project ID"));
    }
    let mut directory = root;
    for name in [ROOT, id] {
        if !create {
            let candidate = directory.join(name);
            match io::path_kind(&candidate) {
                Ok(io::PathKind::Directory) => {}
                Err(why) if why.kind() == ErrorKind::NotFound => return Ok(None),
                Err(why) => return Err(error(&candidate, why)),
                Ok(_) => return Err(error(&candidate, "expected a checkpoint directory")),
            }
        }
        directory = child_dir(&directory, name, create)?;
    }
    Ok(Some(directory))
}

fn read_checkpoint(shelf: &Path, project: &str, id: &str) -> Result<(Checkpoint, PathBuf)> {
    if !valid_id(id, "checkpoint-", 32) {
        return Err(error(shelf, "invalid checkpoint ID"));
    }
    let directory = child_dir(shelf, id, false)?;
    let item: Checkpoint = files::read_metadata(&directory.join(META))?;
    if item.schema != SCHEMA || item.id != id || item.project != project || !valid_id(&item.revision_id, "rev-", 32) {
        return Err(error(&directory, "invalid version checkpoint metadata"));
    }
    Ok((item, directory))
}

fn entries(shelf: &Path, project: &str) -> Result<Vec<Checkpoint>> {
    let mut checkpoints = Vec::new();
    for child in io::read_dir_checked(shelf).map_err(|why| error(shelf, why))? {
        let child = child.map_err(|why| error(shelf, why))?;
        if let Some(id) = child.file_name().to_str()
            && valid_id(id, "checkpoint-", 32)
            && let Ok((checkpoint, _)) = read_checkpoint(shelf, project, id)
        {
            checkpoints.push(checkpoint);
        }
    }
    checkpoints.sort_by(|left, right| right.created_at.cmp(&left.created_at).then(left.id.cmp(&right.id)));
    Ok(checkpoints)
}

pub fn list_checkpoints(root: &Path, id: &str) -> Result<Vec<Checkpoint>> {
    shelf(root, id, false)?.map_or_else(|| Ok(Vec::new()), |directory| entries(&directory, id))
}

fn query(engine: &mut Engine, params: &Value) -> Result<Value> {
    let (root, entry) = revisions::context(engine, params, LIST)?;
    let active = active_cache(engine).filter(|(path, id, _)| path == &root && id == &entry.id).and_then(|(_, _, work)| work.revision_id);
    Ok(json!({"checkpoints":list_checkpoints(&root,&entry.id)?,"revision_id":active}))
}

fn save(engine: &mut Engine, params: &Value) -> Result<Value> {
    if engine.transport.recording {
        return Err(bad(SAVE, "stop recording before saving a milestone"));
    }
    let name = revisions::version_name(params, SAVE)?.to_owned();
    let (root, entry) = revisions::context(engine, params, SAVE)?;
    let (_, _, work) = active_cache(engine).ok_or_else(|| bad(SAVE, "open a named version before saving a milestone"))?;
    let version = work.revision_id.ok_or_else(|| bad(SAVE, "open a named version before saving a milestone"))?;
    let origin = engine.path.as_deref().map(Path::new).ok_or_else(|| bad(SAVE, "the working copy has no path"))?;
    let item = store(engine, &root, &entry, &version, origin, Some(name), None)?;
    Ok(json!({"checkpoint":item}))
}

pub(crate) fn automatic(session: &Session, origin: &Path, keep: usize) -> Result<bool> {
    let Some((root, id, working)) = working_cache(origin) else { return Ok(false) };
    let Some(version) = working.revision_id else { return Ok(false) };
    let _lease = recovery::cache_lease(&root, &id, false)?;
    let entry = super::cache_entry(&root, &id)?;
    let engine = Engine::new(session.clone());
    store(&engine, &root, &entry, &version, origin, None, Some(keep))?;
    Ok(true)
}

fn store(
    engine: &Engine,
    root: &Path,
    entry: &CacheEntry,
    version: &str,
    origin: &Path,
    name: Option<String>,
    keep: Option<usize>,
) -> Result<Checkpoint> {
    let directory = shelf(root, &entry.id, true)?.ok_or_else(|| error(root, "the version checkpoint directory is unavailable"))?;
    files::transaction(&directory.join("checkpoints.lock"), || {
        let existing = entries(&directory, &entry.id)?;
        if let Some(name) = &name
            && existing
                .iter()
                .any(|item| item.revision_id == version && item.name.as_ref().is_some_and(|old| old.to_lowercase() == name.to_lowercase()))
        {
            return Err(bad(SAVE, "a milestone with that name is already saved for this version"));
        }
        let mut folder = OwnedDirectory::private(&directory, "checkpoint")?;
        let path = entry.document_path(&folder.path)?;
        files::copy_portable(engine, &path, &[parent(origin)?])?;
        files::load_complete(&path)?;
        let epoch = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let now = u64::try_from(epoch.as_micros()).unwrap_or(u64::MAX);
        let created_at = existing.first().map_or(now, |previous| previous.created_at.saturating_add(1).max(now));
        let item = Checkpoint {
            schema: SCHEMA,
            id: directory_id(&folder.path)?,
            project: entry.id.clone(),
            revision_id: version.to_owned(),
            name,
            created_at,
        };
        files::write_metadata(&folder.path.join(META), &item, false)?;
        folder.keep();
        if let Some(keep) = keep
            && let Err(error) = expire_automatic(&directory, &entry.id, version, keep)
        {
            log::warn!("Version checkpoint retention failed: {error}");
        }
        Ok(item)
    })
}

fn expire_automatic(directory: &Path, project: &str, version: &str, keep: usize) -> Result<usize> {
    let keep = keep.clamp(1, io::MAX_SESSION_BACKUP_LIMIT);
    let mut removed = 0;
    for item in entries(directory, project)?.into_iter().filter(|item| item.revision_id == version && item.name.is_none()).skip(keep) {
        let (_, folder) = read_checkpoint(directory, project, &item.id)?;
        io::remove_tree_checked(&folder).map_err(|why| error(&folder, why))?;
        removed += 1;
    }
    Ok(removed)
}

fn apply_retention(engine: &mut Engine, params: &Value) -> Result<Value> {
    let command = "shared_project.apply_checkpoint_retention";
    let keep = params
        .get("keep")
        .and_then(Value::as_u64)
        .filter(|&count| count >= 1 && count <= io::MAX_SESSION_BACKUP_LIMIT as u64)
        .ok_or_else(|| bad(command, "choose how many automatic checkpoints to keep"))? as usize;
    let (root, entry) = revisions::context(engine, params, command)?;
    let version = str_param(params, "revision")
        .map(str::to_owned)
        .or_else(|| active_cache(engine).filter(|(path, project, _)| path == &root && project == &entry.id).and_then(|(_, _, work)| work.revision_id))
        .filter(|version| valid_id(version, "rev-", 32))
        .ok_or_else(|| bad(command, "choose a named version"))?;
    let removed = shelf(&root, &entry.id, false)?.map_or_else(
        || Ok(0),
        |directory| files::transaction(&directory.join("checkpoints.lock"), || expire_automatic(&directory, &entry.id, &version, keep)),
    )?;
    Ok(json!({"revision_id":version,"removed":removed}))
}

fn remove(engine: &mut Engine, params: &Value) -> Result<Value> {
    if params["confirm"].as_bool() != Some(true) {
        return Err(bad(REMOVE, "confirm removal of the selected checkpoint"));
    }
    let id = str_param(params, "checkpoint").ok_or_else(|| bad(REMOVE, "choose a version checkpoint"))?;
    let revision = str_param(params, "revision").filter(|id| valid_id(id, "rev-", 32)).ok_or_else(|| bad(REMOVE, "choose a named version"))?;
    let (root, entry) = revisions::context(engine, params, REMOVE)?;
    let directory = shelf(&root, &entry.id, false)?.ok_or_else(|| bad(REMOVE, "there are no local checkpoints for this shared project"))?;
    let (checkpoint, mut trash) = files::transaction(&directory.join("checkpoints.lock"), || {
        let (checkpoint, folder) = read_checkpoint(&directory, &entry.id, id)?;
        if checkpoint.revision_id != revision {
            return Err(bad(REMOVE, "the checkpoint belongs to a different named version"));
        }
        let trash = OwnedDirectory::private(&directory, ".soundcraft-checkpoint-trash")?;
        // Retire the record atomically under the same lock that protects restore and retention.
        io::rename_checked(&folder, &trash.path.join(&checkpoint.id)).map_err(|why| error(&folder, why))?;
        Ok((checkpoint, trash))
    })?;
    let cleanup_pending = if let Err(error) = io::remove_tree_checked(&trash.path) {
        log::warn!("Could not reclaim retired checkpoint {}: {error}", checkpoint.id);
        true
    } else {
        false
    };
    trash.keep();
    Ok(json!({"checkpoint":checkpoint,"cleanup_pending":cleanup_pending}))
}

fn restore(engine: &mut Engine, params: &Value) -> Result<Value> {
    if engine.transport.recording {
        return Err(bad(RESTORE, "stop recording before restoring a checkpoint"));
    }
    let id = str_param(params, "checkpoint").ok_or_else(|| bad(RESTORE, "choose a version checkpoint"))?;
    let (root, entry) = revisions::context(engine, params, RESTORE)?;
    let directory = shelf(&root, &entry.id, false)?.ok_or_else(|| bad(RESTORE, "there are no local checkpoints for this shared project"))?;
    let lease = recovery::cache_lease(&root, &entry.id, false)?;
    let cache = cache_entry_dir(&root, &entry.id)?;
    let (checkpoint, working) = files::transaction(&directory.join("checkpoints.lock"), || {
        let (checkpoint, folder) = read_checkpoint(&directory, &entry.id, id)?;
        let path = entry.document_path(&folder)?;
        let working = with_lock(&cache, || working_copy(&cache, &entry, &path, OpenMode::Revision, Some(&checkpoint.revision_id), lease))?;
        Ok((checkpoint, working))
    })?;
    let mut report = adopt(engine, entry, working, OpenMode::Revision, Some(checkpoint.revision_id.clone()))?;
    report["checkpoint"] = json!(checkpoint);
    Ok(report)
}
