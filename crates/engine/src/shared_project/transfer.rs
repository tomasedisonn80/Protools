//! Publish portable project folders to user-selected locations without retargeting the source files.
use super::files::{self, OwnedDirectory, digest, error, existing_dir, leaf_path};
use super::{
    CACHE_ENTRY, CACHE_OWNER, CacheOwner, OpenMode, SCHEMA, active_cache, adopt, available, parameter_path, prepare_synchronized, recovery, with_lock,
};
use crate::cmd::{CommandSpec, bad, str_param};
use crate::{Engine, EngineError, Result, cmd, file_access, io};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub(super) const CREATE: &str = "shared_project.create";
const EXPORT: &str = "shared_project.export_local";

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(noundo "shared_project.create", "Save as Shared Project...", ["File"], None, "{share_root, cache_root, name}", available, create),
        cmd!(noundo "shared_project.export_local", "Export Standalone Copy...", ["File"], None, "{directory, name}", available, export),
    ]
}

struct Transfer {
    staged: OwnedDirectory,
    path: PathBuf,
    destination: PathBuf,
    name: String,
}

impl Transfer {
    fn prepare(engine: &Engine, parent: &Path, params: &Value, command: &str) -> Result<Self> {
        let name = str_param(params, "name")
            .map(str::trim)
            .filter(|name| !name.is_empty() && !name.ends_with('.') && io::sanitize_name(name) == *name)
            .ok_or_else(|| bad(command, "choose a project name that can be used as a folder name"))?;
        let destination = parent.join(name);
        file_access::check_write(&destination).map_err(EngineError::Io)?;
        match io::path_kind(&destination) {
            Ok(_) => return Err(error(&destination, "a file or folder already uses this project name")),
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => {}
            Err(why) => return Err(error(&destination, why)),
        }
        let staged = OwnedDirectory::shared(parent, ".soundcraft-transfer")?;
        let path = staged.path.join(format!("{name}.{}", soundcraft_model::SESSION_EXTENSION));
        files::write_portable(engine, &path)?;
        Ok(Self { staged, path, destination, name: name.into() })
    }

    fn destination_document(&self) -> Result<PathBuf> {
        let filename = self.path.file_name().ok_or_else(|| error(&self.path, "missing project filename"))?;
        Ok(self.destination.join(filename))
    }
}

fn create(engine: &mut Engine, params: &Value) -> Result<Value> {
    if engine.transport.recording {
        return Err(bad(CREATE, "stop recording before creating a shared project"));
    }
    if active_cache(engine).is_some() {
        return Err(bad(CREATE, "this working copy already belongs to a shared project"));
    }
    let share = existing_dir(&parameter_path(params, "share_root", CREATE)?, true)?;
    let root = existing_dir(&parameter_path(params, "cache_root", CREATE)?, true)?;
    leaf_path(&root)?;
    let mut transfer = Transfer::prepare(engine, &share, params, CREATE)?;
    let source = transfer.destination_document()?;
    let id = digest(leaf_path(&source)?.as_bytes());
    let lease = recovery::cache_lease(&root, &id, false)?;
    let mut cache = OwnedDirectory::named(root.join(&id))?;
    files::write_metadata(&cache.path.join(CACHE_OWNER), &CacheOwner { schema: SCHEMA, id: id.clone() }, false)?;
    let (entry, working) = with_lock(&cache.path, || {
        let (entry, mut snapshot, work) = prepare_synchronized(&cache.path, id, source, &transfer.path, lease)?;
        let metadata = cache.path.join(CACHE_ENTRY);
        files::write_metadata(&metadata, &entry, false)?;
        if let Err(error) = files::publish_directory(&mut transfer.staged, &transfer.destination, &transfer.path) {
            let _ = io::remove_file_checked(&metadata);
            return Err(error);
        }
        snapshot.keep();
        Ok((entry, work))
    })?;
    cache.keep();
    adopt(engine, entry, working, OpenMode::Synchronized, None)
}

fn export(engine: &mut Engine, params: &Value) -> Result<Value> {
    if engine.transport.recording {
        return Err(bad(EXPORT, "stop recording before exporting a standalone copy"));
    }
    if active_cache(engine).is_none() {
        return Err(bad(EXPORT, "open a shared project working copy first"));
    }
    let directory = existing_dir(&parameter_path(params, "directory", EXPORT)?, true)?;
    let mut transfer = Transfer::prepare(engine, &directory, params, EXPORT)?;
    let destination = transfer.destination_document()?;
    leaf_path(&destination)?;
    files::load_complete(&transfer.path)?;
    files::publish_directory(&mut transfer.staged, &transfer.destination, &transfer.path)?;
    Ok(json!({"name":transfer.name,"path":destination}))
}
