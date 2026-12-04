//! Remove only checked, closed shared-project copies. Retain the authorized source
//! address separately so it can be synchronized again even after an application restart.

use super::files::{self, OwnedDirectory, error, existing_dir, valid_id};
use super::{
    CACHE_ENTRY, CACHE_LOCK, CACHE_OWNER, CacheEntry, OpenMode, SCHEMA, WORK_ENTRY, WorkEntry, adopt, available, cache_entry, cache_entry_dir,
    parameter_path, synchronize, validate_entry, with_lock,
};
use crate::cmd::{CommandSpec, bad, str_param};
use crate::{
    Engine, EngineError, Result, cmd, file_access,
    io::{self, PathKind},
};
use serde_json::{Value, json};
use soundcraft_model::Session;
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

const REMOVE: &str = "shared_project.clear_cache";
pub(super) const RECOVER: &str = "shared_project.recover_cache";
const RECOVERY_PREFIX: &str = ".soundcraft-recovery-";

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(noundo "shared_project.clear_cache", "Clear Closed Shared Project Cache", [], None, "{cache_root, id, confirm:true}", available, clear),
        cmd!(noundo "shared_project.recover_cache", "Restore Shared Project Cache from Share", [], None, "{cache_root, id}", available, recover),
        cmd!(query "shared_project.recoverable_cache_entries", "Cleared Shared Project Caches", [], None, "{cache_root}", available, |_, params| {
            let path = parameter_path(params, "cache_root", "shared_project.recoverable_cache_entries")?;
            Ok(json!({"entries": recoverable_cache_entries(&path)?}))
        }),
    ]
}

fn cache_id<'a>(root: &Path, params: &'a Value, command: &str) -> Result<&'a str> {
    let id = str_param(params, "id").ok_or_else(|| bad(command, "choose a cached project ID"))?;
    valid_id(id, "", 64).then_some(id).ok_or_else(|| error(root, "invalid shared project ID"))
}

fn checked_write(path: &Path) -> Result<()> {
    file_access::check_write(path).map_err(EngineError::Io)
}

pub(super) fn cache_lease(root: &Path, id: &str, exclusive: bool) -> Result<io::CheckedFile> {
    if !valid_id(id, "", 64) {
        return Err(error(root, "invalid shared project ID"));
    }
    // The lock survives cache removal. Opening a new project with this same ID always shares the same lock.
    let path = root.join(format!(".soundcraft-use-{id}.lock"));
    io::open_usage_lock(&path, exclusive).map_err(|why| error(&path, format!("close any open copy or wait for cache maintenance: {why}")))
}

fn marker(root: &Path, id: &str) -> PathBuf {
    root.join(format!("{RECOVERY_PREFIX}{id}.json"))
}

fn recoverable_entry(root: &Path, id: &str) -> Result<CacheEntry> {
    let path = marker(root, id);
    if !matches!(io::path_kind(&path), Ok(PathKind::File)) {
        return Err(error(&path, "expected a regular cleared-cache record"));
    }
    let entry: CacheEntry = files::read_metadata(&path)?;
    validate_entry(&entry, id, &path)?;
    Ok(entry)
}

pub fn recoverable_cache_entries(root: &Path) -> Result<Vec<CacheEntry>> {
    let root = existing_dir(root, false)?;
    let mut entries = Vec::new();
    for item in io::read_dir_checked(&root).map_err(|why| error(&root, why))? {
        let item = item.map_err(|why| error(&root, why))?;
        if let Some(id) = item.file_name().to_str().and_then(|name| name.strip_prefix(RECOVERY_PREFIX)).and_then(|name| name.strip_suffix(".json"))
            && valid_id(id, "", 64)
            && matches!(io::path_kind(&item.path()), Ok(PathKind::File))
            && cache_entry(&root, id).is_err()
            && let Ok(entry) = recoverable_entry(&root, id)
        {
            entries.push(entry);
        }
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    Ok(entries)
}

fn clear(engine: &mut Engine, params: &Value) -> Result<Value> {
    if params["confirm"] != true {
        return Err(bad(REMOVE, "confirm removal of the selected closed project's local cache"));
    }
    let root = existing_dir(&parameter_path(params, "cache_root", REMOVE)?, true)?;
    let id = cache_id(&root, params, REMOVE)?;
    let folder = cache_entry_dir(&root, id)?;
    if engine.path.as_deref().is_some_and(|path| Path::new(path).starts_with(&folder)) {
        return Err(bad(REMOVE, "close this shared project before clearing its cache"));
    }
    let _lease = cache_lease(&root, id, true)?;
    let entry = with_lock(&folder, || {
        let entry = cache_entry(&root, id)?;
        if entry.source.starts_with(&folder) {
            return Err(error(&entry.source, "the shared copy is inside the selected cache"));
        }
        check_owned_project(&folder, &entry)?;
        let path = marker(&root, id);
        let replace = match io::path_kind(&path) {
            Ok(_) => {
                recoverable_entry(&root, id)?;
                true
            }
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => false,
            Err(why) => return Err(error(&path, why)),
        };
        files::write_metadata(&path, &entry, replace)?;
        Ok(entry)
    })?;
    // A failed validation or rename leaves the original cache and its key intact. The
    // recovery marker is listed only once the cache name has been detached.
    let quarantine = OwnedDirectory::private(&root, ".soundcraft-clearing")?;
    let deleting = quarantine.path.join(id);
    checked_write(&deleting)?;
    io::rename_checked(&folder, &deleting).map_err(|why| error(&folder, why))?;
    io::remove_tree_checked(&deleting).map_err(|why| error(&deleting, why))?;
    Ok(json!({"cleared": entry}))
}

fn recover(engine: &mut Engine, params: &Value) -> Result<Value> {
    if engine.transport.recording {
        return Err(bad(RECOVER, "stop recording before restoring the shared cache"));
    }
    let root = existing_dir(&parameter_path(params, "cache_root", RECOVER)?, true)?;
    let id = cache_id(&root, params, RECOVER)?;
    let removed = recoverable_entry(&root, id)?;
    // Refuse a changed authority path even when the caller can read the new location.
    let resolved = io::canonical_path(&removed.source)?;
    if resolved != removed.source {
        return Err(error(&removed.source, "the original shared project path changed"));
    }
    let (entry, working) = synchronize(&root, &removed.source)?;
    adopt(engine, entry, working, OpenMode::Synchronized, None)
}

fn check_owned_project(folder: &Path, entry: &CacheEntry) -> Result<()> {
    checked_write(folder)?;
    for item in io::read_dir_checked(folder).map_err(|why| error(folder, why))? {
        let item = item.map_err(|why| error(folder, why))?;
        let path = item.path();
        let kind = io::path_kind(&path).map_err(|why| error(&path, why))?;
        let name = item.file_name();
        let name = name.to_str().unwrap_or_default();
        checked_write(&path)?;
        match name {
            CACHE_ENTRY | CACHE_LOCK | CACHE_OWNER if matches!(kind, PathKind::File) => (),
            name if matches!(kind, PathKind::Directory) && valid_id(name, "snap-", 32) => check_owned_copy(&path, entry, false)?,
            name if matches!(kind, PathKind::Directory) && valid_id(name, "work-", 32) => check_owned_copy(&path, entry, true)?,
            _ => return Err(error(&path, "the cache contains an unrelated item; move it out before clearing")),
        }
    }
    Ok(())
}

fn check_owned_copy(folder: &Path, entry: &CacheEntry, working: bool) -> Result<()> {
    let mut files = BTreeSet::new();
    let document = entry.document_path(folder)?;
    check_document(&document, folder, &mut files)?;
    if working {
        let marker = folder.join(WORK_ENTRY);
        let work: WorkEntry = files::read_metadata(&marker)?;
        if work.id != entry.id || work.schema != SCHEMA {
            return Err(error(&marker, "the working folder does not belong to this shared project"));
        }
        files.insert(marker);
    }
    let mut directories = BTreeSet::from([folder.join("Audio Files"), folder.join("Video Files"), folder.join("Backups")]);
    let backups = folder.join("Backups");
    if matches!(io::path_kind(&backups), Ok(PathKind::Directory)) {
        let stem = document.file_stem().and_then(|name| name.to_str()).ok_or_else(|| error(&document, "invalid project name"))?;
        let prefix = format!("{stem} backup ");
        for backup in io::read_dir_checked(&backups).map_err(|why| error(&backups, why))? {
            let backup = backup.map_err(|why| error(&backups, why))?.path();
            let number = backup
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_prefix(&prefix))
                .and_then(|name| name.strip_suffix(".scraft"))
                .and_then(|name| name.parse::<u32>().ok());
            if number.is_some_and(|number| number > 0) {
                check_document(&backup, folder, &mut files)?;
            }
        }
    }
    for path in &files {
        directories.extend(path.ancestors().skip(1).take_while(|path| *path != folder).map(Path::to_owned));
    }
    check_copy_contents(folder, &files, &directories)
}

fn check_document(document: &Path, folder: &Path, files: &mut BTreeSet<PathBuf>) -> Result<()> {
    if !matches!(io::path_kind(document), Ok(PathKind::File)) {
        return Err(error(document, "expected a regular cached project document"));
    }
    let session = Session::from_json(&io::read_session_text(document)?).map_err(|why| error(document, why))?;
    files.insert(document.to_owned());
    for path in session.sources.iter().map(|source| &source.path).chain(session.videos.iter().map(|video| &video.path)) {
        let path = Path::new(path);
        if path
            .components()
            .next()
            .is_some_and(|component| matches!(component, Component::Normal(name) if name == "Audio Files" || name == "Video Files"))
            && path.components().all(|component| matches!(component, Component::Normal(_)))
        {
            files.insert(folder.join(path));
        }
    }
    Ok(())
}

fn check_copy_contents(folder: &Path, files: &BTreeSet<PathBuf>, directories: &BTreeSet<PathBuf>) -> Result<()> {
    let mut pending = vec![folder.to_owned()];
    while let Some(folder) = pending.pop() {
        for item in io::read_dir_checked(&folder).map_err(|why| error(&folder, why))? {
            let item = item.map_err(|why| error(&folder, why))?;
            let path = item.path();
            let kind = io::path_kind(&path).map_err(|why| error(&path, why))?;
            checked_write(&path)?;
            if matches!(kind, PathKind::Directory) && directories.contains(&path) {
                pending.push(path);
            } else if !matches!(kind, PathKind::File) || !files.contains(&path) {
                return Err(error(&path, "the cache contains an unrelated item; move it out before clearing"));
            }
        }
    }
    Ok(())
}
