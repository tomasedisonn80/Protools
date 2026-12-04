//! Standalone JSON collections of references to media on disk.

use super::WorkspaceFileVersion;
use crate::io::{is_workspace_media, open_checked_file, replace_with_owned_temp, write_new_session_file};
use crate::{EngineError, Result, file_access};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};

const FORMAT: &str = "soundcraft-media-catalog";
const VERSION: u16 = 1;
const MAX_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ASSETS: usize = 8_192;
const MAX_FOLDERS: usize = 1_024;
const MAX_NAME: usize = 255;

#[derive(Deserialize, Serialize)]
pub struct WorkspaceCatalog {
    format: String,
    version: u16,
    pub name: String,
    next_id: u64,
    pub assets: Vec<CatalogAsset>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<CatalogFolder>,
}

#[derive(Deserialize, Serialize)]
pub struct CatalogAsset {
    pub id: u64,
    pub path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<u64>,
}

#[derive(Deserialize, Serialize)]
pub struct CatalogFolder {
    pub id: u64,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<u64>,
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum CatalogEdit {
    Add {
        files: Vec<PathBuf>,
        #[serde(default)]
        folder: Option<u64>,
    },
    Remove {
        asset: u64,
    },
    AddFolder {
        name: String,
        #[serde(default)]
        parent: Option<u64>,
    },
    MoveAsset {
        asset: u64,
        #[serde(default)]
        folder: Option<u64>,
    },
    MoveFolder {
        folder: u64,
        #[serde(default)]
        parent: Option<u64>,
    },
}

pub fn create_workspace_catalog(path: &Path, name: &str) -> Result<WorkspaceCatalog> {
    let name = name.trim();
    validate_name(name)?;
    let catalog =
        WorkspaceCatalog { format: FORMAT.into(), version: VERSION, name: name.into(), next_id: 1, assets: Vec::new(), folders: Vec::new() };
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
            CatalogEdit::Add { files, folder } => self.add(files, folder),
            CatalogEdit::Remove { asset } => {
                let id = self.asset_index(asset)?;
                self.assets.remove(id);
                Ok(())
            }
            CatalogEdit::AddFolder { name, parent } => {
                self.require_folder(parent)?;
                let id = self.next_id()?;
                self.folders.push(CatalogFolder { id, name: name.trim().into(), parent });
                Ok(())
            }
            CatalogEdit::MoveAsset { asset, folder } => {
                self.require_folder(folder)?;
                let id = self.asset_index(asset)?;
                self.assets[id].folder = folder;
                Ok(())
            }
            CatalogEdit::MoveFolder { folder, parent } => {
                self.require_folder(parent)?;
                let entry = self.folders.iter_mut().find(|entry| entry.id == folder).ok_or_else(|| catalog_error("Catalog folder was not found."))?;
                entry.parent = parent;
                Ok(())
            }
        }
    }

    fn next_id(&mut self) -> Result<u64> {
        let id = self.next_id;
        self.next_id = id.checked_add(1).ok_or_else(|| catalog_error("The catalog has no available entry IDs."))?;
        Ok(id)
    }

    fn asset_index(&self, asset: u64) -> Result<usize> {
        let index = self.assets.iter().position(|entry| entry.id == asset).ok_or_else(|| catalog_error("Catalog entry was not found."))?;
        file_access::check_read(&self.assets[index].path).map_err(EngineError::Io)?;
        Ok(index)
    }

    fn require_folder(&self, folder: Option<u64>) -> Result<()> {
        if folder.is_some_and(|id| !self.folders.iter().any(|folder| folder.id == id)) {
            return Err(catalog_error("Catalog folder was not found."));
        }
        Ok(())
    }

    fn add(&mut self, files: Vec<PathBuf>, folder: Option<u64>) -> Result<()> {
        self.require_folder(folder)?;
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
                let id = self.next_id()?;
                self.assets.push(CatalogAsset { id, path, folder });
            }
        }
        Ok(())
    }

    fn visible(mut self) -> Self {
        self.assets.retain(|entry| file_access::check_read(&entry.path).is_ok());
        self
    }

    fn validate(&self) -> Result<()> {
        if self.format != FORMAT || self.version != VERSION || self.assets.len() > MAX_ASSETS || self.folders.len() > MAX_FOLDERS {
            return Err(catalog_error("Unsupported media catalog format, version, or size."));
        }
        validate_name(&self.name)?;
        let folders = self.validate_folders()?;
        let mut ids: BTreeSet<u64> = folders.keys().copied().collect();
        if self.next_id == 0
            || self.assets.iter().any(|entry| {
                entry.id == 0
                    || entry.id >= self.next_id
                    || !entry.path.is_absolute()
                    || !ids.insert(entry.id)
                    || entry.folder.is_some_and(|folder| !folders.contains_key(&folder))
            })
        {
            return Err(catalog_error("The catalog contains invalid media references."));
        }
        Ok(())
    }

    fn validate_folders(&self) -> Result<BTreeMap<u64, Option<u64>>> {
        let mut folders = BTreeMap::new();
        let mut names = BTreeSet::new();
        for folder in &self.folders {
            validate_name(&folder.name)?;
            if folder.id == 0 || folder.id >= self.next_id || folders.insert(folder.id, folder.parent).is_some() {
                return Err(catalog_error("The catalog contains invalid folder IDs."));
            }
            if !names.insert((folder.parent, folder.name.trim().to_lowercase())) {
                return Err(catalog_error("A catalog folder already has that name here."));
            }
        }
        for folder in &self.folders {
            let mut ancestor = folder.parent;
            for _ in 0..self.folders.len() {
                let Some(id) = ancestor else { break };
                if id == folder.id {
                    return Err(catalog_error("A catalog folder cannot be moved inside itself."));
                }
                ancestor = *folders.get(&id).ok_or_else(|| catalog_error("The catalog references an unknown folder."))?;
            }
            if ancestor.is_some() {
                return Err(catalog_error("The catalog contains a folder cycle."));
            }
        }
        Ok(folders)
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
