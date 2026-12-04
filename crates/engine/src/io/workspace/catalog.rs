//! Standalone JSON collections of references to media on disk.

use super::WorkspaceFileVersion;
use crate::io::{is_workspace_media, open_checked_file, replace_with_owned_temp, write_new_session_file};
use crate::{EngineError, Result, file_access};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};

const FORMAT: &str = "soundcraft-media-catalog";
const VERSION: u16 = 1;
const MAX_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ASSETS: usize = 8_192;
const MAX_NAME: usize = 255;

#[derive(Deserialize, Serialize)]
pub struct WorkspaceCatalog {
    format: String,
    version: u16,
    pub name: String,
    next_id: u64,
    pub assets: Vec<CatalogAsset>,
}

#[derive(Deserialize, Serialize)]
pub struct CatalogAsset {
    pub id: u64,
    pub path: PathBuf,
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum CatalogEdit {
    Add { files: Vec<PathBuf> },
    Remove { asset: u64 },
}

pub fn create_workspace_catalog(path: &Path, name: &str) -> Result<WorkspaceCatalog> {
    let name = name.trim();
    validate_name(name)?;
    let catalog = WorkspaceCatalog { format: FORMAT.into(), version: VERSION, name: name.into(), next_id: 1, assets: Vec::new() };
    write_new_session_file(path, &catalog.encode()?)?;
    Ok(catalog)
}

pub fn open_workspace_catalog(path: &Path) -> Result<WorkspaceCatalog> {
    let (file, _) = open_checked_file(path)?;
    Ok(read(file)?.visible())
}

pub fn edit_workspace_catalog(path: &Path, edit: CatalogEdit) -> Result<WorkspaceCatalog> {
    let (file, path) = open_checked_file(path)?;
    file_access::check_write(&path).map_err(EngineError::Io)?;
    // The lock covers updates to the opened version. A writer that opened the old inode before a
    // successful replacement checks the current revision again after taking the lock.
    file.try_lock().map_err(|error| catalog_error(error.to_string()))?;
    let version = WorkspaceFileVersion::from_metadata(&file.metadata().map_err(|error| catalog_error(error.to_string()))?);
    let mut catalog = read(&file)?;
    if WorkspaceFileVersion::read(&path)? != version {
        return Err(catalog_error("The catalog changed. Open it again before editing."));
    }
    catalog.apply(edit)?;
    replace_with_owned_temp(&path, &catalog.encode()?)?;
    Ok(catalog.visible())
}

fn read(file: impl Read) -> Result<WorkspaceCatalog> {
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|error| catalog_error(error.to_string()))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(catalog_error("The catalog exceeds the 4 MiB size limit."));
    }
    let catalog: WorkspaceCatalog = serde_json::from_slice(&bytes).map_err(|error| catalog_error(error.to_string()))?;
    catalog.validate()?;
    Ok(catalog)
}

impl WorkspaceCatalog {
    fn apply(&mut self, edit: CatalogEdit) -> Result<()> {
        match edit {
            CatalogEdit::Add { files } => self.add(files),
            CatalogEdit::Remove { asset } => {
                let id = self.assets.iter().position(|entry| entry.id == asset).ok_or_else(|| catalog_error("Catalog entry was not found."))?;
                file_access::check_read(&self.assets[id].path).map_err(EngineError::Io)?;
                self.assets.remove(id);
                Ok(())
            }
        }
    }

    fn add(&mut self, files: Vec<PathBuf>) -> Result<()> {
        if files.is_empty() || files.len() > MAX_ASSETS {
            return Err(catalog_error("Select files to add to the catalog."));
        }
        let mut paths: BTreeSet<PathBuf> = self.assets.iter().map(|entry| entry.path.clone()).collect();
        for file in files {
            let (_, path) = open_checked_file(&file)?;
            if !is_workspace_media(&path) || path.to_str().is_none() {
                return Err(catalog_error("Choose a supported Workspace file with a Unicode path."));
            }
            if paths.insert(path.clone()) {
                let id = self.next_id;
                self.next_id = id.checked_add(1).ok_or_else(|| catalog_error("The catalog has no available entry IDs."))?;
                self.assets.push(CatalogAsset { id, path });
            }
        }
        Ok(())
    }

    fn visible(mut self) -> Self {
        self.assets.retain(|entry| file_access::check_read(&entry.path).is_ok());
        self
    }

    fn validate(&self) -> Result<()> {
        if self.format != FORMAT || self.version != VERSION || self.assets.len() > MAX_ASSETS {
            return Err(catalog_error("Unsupported media catalog format, version, or size."));
        }
        validate_name(&self.name)?;
        let mut ids = BTreeSet::new();
        if self.next_id == 0
            || self.assets.iter().any(|entry| entry.id == 0 || entry.id >= self.next_id || !entry.path.is_absolute() || !ids.insert(entry.id))
        {
            return Err(catalog_error("The catalog contains invalid media references."));
        }
        Ok(())
    }

    fn encode(&self) -> Result<Vec<u8>> {
        self.validate()?;
        let data = serde_json::to_vec_pretty(self).map_err(|error| catalog_error(error.to_string()))?;
        if data.len() as u64 > MAX_BYTES {
            return Err(catalog_error("The catalog exceeds the 4 MiB size limit."));
        }
        Ok(data)
    }
}

fn validate_name(name: &str) -> Result<()> {
    if name.trim().is_empty() || name.len() > MAX_NAME {
        return Err(catalog_error("Enter a catalog name of up to 255 bytes."));
    }
    Ok(())
}

fn catalog_error(message: impl Into<String>) -> EngineError {
    EngineError::Io(message.into())
}
