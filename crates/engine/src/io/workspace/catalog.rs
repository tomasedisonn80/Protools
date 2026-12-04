//! Standalone JSON collections of references to media on disk.

use super::WorkspaceFileVersion;
use crate::io::{
    MediaWrites, audio_hash, canonical_path, is_workspace_media, native_source, open_checked_file, probe_audio_file, replace_with_owned_temp,
    transfer_workspace_file, workspace_files::WorkspaceTransfer, write_new_session_file,
};
use crate::{EngineError, Result, file_access};
use serde::{Deserialize, Serialize};
use soundcraft_model::FileFormat;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};

const FORMAT: &str = "soundcraft-media-catalog";
const VERSION: u16 = 1;
const MAX_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ASSETS: usize = 8_192;
const MAX_FOLDERS: usize = 1_024;
const MAX_NAME: usize = 255;
const MAX_COMMENT: usize = 2_048;
const MAX_TAGS: usize = 32;
const MAX_TAG_BYTES: usize = 64;

#[derive(Clone, Deserialize, Serialize)]
pub struct WorkspaceCatalog {
    format: String,
    version: u16,
    pub name: String,
    next_id: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    portable: bool,
    pub assets: Vec<CatalogAsset>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<CatalogFolder>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct CatalogAsset {
    pub id: u64,
    pub path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<u64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub comment: String,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub tags: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<CatalogAudio>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct CatalogAudio {
    pub frames: u64,
    pub sample_rate: u32,
    pub channels: u16,
    pub format: FileFormat,
    pub fingerprint: String,
}

#[derive(Clone, Deserialize, Serialize)]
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
    Comment {
        asset: u64,
        comment: String,
    },
    Comments {
        assets: Vec<u64>,
        comment: String,
    },
    Tags {
        asset: u64,
        tags: Vec<String>,
    },
    Relink {
        asset: u64,
        file: PathBuf,
    },
}

/// Match all included tags and omit assets with any excluded tag.
pub struct CatalogTagQuery {
    include: BTreeSet<String>,
    exclude: BTreeSet<String>,
}

impl CatalogTagQuery {
    pub fn parse(include: &str, exclude: &str) -> Result<Self> {
        Ok(Self { include: parse_catalog_tags(include)?, exclude: parse_catalog_tags(exclude)? })
    }

    pub fn is_empty(&self) -> bool {
        self.include.is_empty() && self.exclude.is_empty()
    }

    pub fn matches(&self, asset: &CatalogAsset) -> bool {
        self.include.is_subset(&asset.tags) && self.exclude.is_disjoint(&asset.tags)
    }
}

pub fn parse_catalog_tags(input: &str) -> Result<BTreeSet<String>> {
    normalize_tags(input.split(','))
}

fn normalize_tags<'a>(input: impl IntoIterator<Item = &'a str>) -> Result<BTreeSet<String>> {
    let mut tags = BTreeSet::new();
    for value in input {
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        if value.len() > MAX_TAG_BYTES || value.contains(',') || value.chars().any(char::is_control) {
            return Err(catalog_error("Use tags of up to 64 bytes separated by commas."));
        }
        let canonical = value.to_lowercase();
        if canonical.len() > MAX_TAG_BYTES {
            return Err(catalog_error("Use tags of up to 64 bytes separated by commas."));
        }
        tags.insert(canonical);
        if tags.len() > MAX_TAGS {
            return Err(catalog_error("Use up to 32 distinct tags."));
        }
    }
    Ok(tags)
}

pub fn create_workspace_catalog(path: &Path, name: &str) -> Result<WorkspaceCatalog> {
    create_workspace_catalog_snapshot(path, name, Vec::new(), Vec::new())
}

pub(crate) fn create_workspace_catalog_snapshot(path: &Path, name: &str, files: Vec<PathBuf>, offline: Vec<PathBuf>) -> Result<WorkspaceCatalog> {
    let name = name.trim();
    validate_name(name)?;
    if files.len().saturating_add(offline.len()) > MAX_ASSETS {
        return Err(catalog_error("The search has too many files for one catalog."));
    }
    let mut catalog = WorkspaceCatalog {
        format: FORMAT.into(),
        version: VERSION,
        name: name.into(),
        next_id: 1,
        portable: false,
        assets: Vec::new(),
        folders: Vec::new(),
    };
    if !files.is_empty() {
        catalog.add(files, None)?;
    }
    if !offline.is_empty() {
        let mut paths: BTreeSet<PathBuf> = catalog.assets.iter().map(|asset| asset.path.clone()).collect();
        for file in offline {
            let path = std::path::absolute(&file).map_err(|error| catalog_error(error.to_string()))?;
            file_access::check_read(&path).map_err(EngineError::Io)?;
            if !is_workspace_media(&path) || path.to_str().is_none() {
                return Err(catalog_error("Choose a supported Workspace file with a Unicode path."));
            }
            if paths.insert(path.clone()) {
                let id = catalog.next_id()?;
                catalog.assets.push(CatalogAsset { id, path, folder: None, comment: String::new(), tags: BTreeSet::new(), audio: None });
            }
        }
    }
    write_new_session_file(path, &catalog.encode(path.parent())?)?;
    Ok(catalog)
}

pub fn open_workspace_catalog(path: &Path) -> Result<WorkspaceCatalog> {
    let (file, path) = open_checked_file(path)?;
    Ok(read(file, &path)?.visible())
}

pub fn edit_workspace_catalog(path: &Path, edit: CatalogEdit) -> Result<WorkspaceCatalog> {
    let (file, path) = open_checked_file(path)?;
    file_access::check_write(&path).map_err(EngineError::Io)?;
    // The lock covers updates to the opened version. A writer that opened the old inode before a
    // successful replacement checks the current revision again after taking the lock.
    file.try_lock().map_err(|error| catalog_error(error.to_string()))?;
    let version = WorkspaceFileVersion::from_metadata(&file.metadata().map_err(|error| catalog_error(error.to_string()))?);
    let mut catalog = read(&file, &path)?;
    catalog.apply(edit)?;
    let encoded = catalog.encode(path.parent())?;
    if WorkspaceFileVersion::read(&path)? != version {
        return Err(catalog_error("The catalog changed. Open it again before editing."));
    }
    replace_with_owned_temp(&path, &encoded)?;
    Ok(catalog.visible())
}

/// Make a new catalog and media folder in an explicitly selected destination tree.
pub fn collect_workspace_catalog(path: &Path, output: &Path) -> Result<WorkspaceCatalog> {
    let (input, path) = open_checked_file(path)?;
    let mut catalog = read(input, &path)?;
    let collection = output.parent().ok_or_else(|| catalog_error("Choose a collection folder."))?;
    let root = collection.parent().ok_or_else(|| catalog_error("Choose a destination for the new collection folder."))?;
    let collection_name = collection.file_name().ok_or_else(|| catalog_error("Name the new collection folder."))?;
    let name = output.file_name().ok_or_else(|| catalog_error("Name the collected catalog."))?;
    let collection = canonical_path(if root.as_os_str().is_empty() { Path::new(".") } else { root })?.join(collection_name);
    let output = collection.join(name);
    let media = collection.join("Media");
    let mut created = MediaWrites::default();
    created.mkdir(&collection, true)?;
    created.mkdir(&media, true)?;
    for entry in &mut catalog.assets {
        let version = WorkspaceFileVersion::read(&entry.path)?;
        let WorkspaceTransfer::Copied(target) = transfer_workspace_file(&entry.path, &media, true, true)? else {
            return Err(catalog_error("The catalog asset could not be copied."));
        };
        created.files.push(target.clone());
        if WorkspaceFileVersion::read(&entry.path)? != version {
            return Err(catalog_error("A catalog asset changed during the copy."));
        }
        entry.audio = catalog_audio(&target)?;
        entry.path = target;
    }
    catalog.portable = true;
    write_new_session_file(&output, &catalog.encode(Some(&collection))?)?;
    created.commit();
    Ok(catalog.visible())
}

fn read(file: impl Read, path: &Path) -> Result<WorkspaceCatalog> {
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|error| catalog_error(error.to_string()))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(catalog_error("The catalog exceeds the 4 MiB size limit."));
    }
    let mut catalog: WorkspaceCatalog = serde_json::from_slice(&bytes).map_err(|error| catalog_error(error.to_string()))?;
    catalog.validate()?;
    if let Some(folder) = path.parent() {
        for entry in &mut catalog.assets {
            if entry.path.is_relative() {
                entry.path = folder.join(&entry.path);
            }
        }
    }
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
            CatalogEdit::Comment { asset, comment } => {
                let index = self.asset_index(asset)?;
                self.assets[index].comment = comment;
                Ok(())
            }
            CatalogEdit::Comments { assets, comment } => self.set_comments(assets, &comment),
            CatalogEdit::Tags { asset, tags } => {
                let index = self.asset_index(asset)?;
                self.assets[index].tags = normalize_tags(tags.iter().map(String::as_str))?;
                Ok(())
            }
            CatalogEdit::Relink { asset, file } => self.relink(asset, &file),
        }
    }

    fn set_comments(&mut self, assets: Vec<u64>, comment: &str) -> Result<()> {
        if assets.is_empty() || assets.len() > MAX_ASSETS {
            return Err(catalog_error("Select catalog entries to update."));
        }
        if comment.len() > MAX_COMMENT {
            return Err(catalog_error("Enter a catalog comment of up to 2,048 bytes."));
        }
        let positions = assets.into_iter().map(|id| self.asset_index(id)).collect::<Result<BTreeSet<_>>>()?;
        for index in positions {
            comment.clone_into(&mut self.assets[index].comment);
        }
        Ok(())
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
            let path = checked_asset_path(&file)?;
            if paths.insert(path.clone()) {
                let id = self.next_id()?;
                let audio = catalog_audio(&path)?;
                self.assets.push(CatalogAsset { id, path, folder, comment: String::new(), tags: BTreeSet::new(), audio });
            }
        }
        Ok(())
    }

    fn relink(&mut self, asset: u64, file: &Path) -> Result<()> {
        let index = self.asset_index(asset)?;
        let path = checked_asset_path(file)?;
        if self.assets.iter().any(|entry| entry.id != asset && entry.path == path) {
            return Err(catalog_error("The file is already represented by another entry in this catalog."));
        }
        let saved = &self.assets[index].audio;
        let audio = catalog_audio(&path)?;
        if saved.as_ref().is_some_and(|original| audio.as_ref().is_none_or(|candidate| candidate.fingerprint != original.fingerprint)) {
            return Err(catalog_error("The replacement does not match the catalog's saved audio identity."));
        }
        self.assets[index].path = path;
        self.assets[index].audio = audio;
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
                    || !(entry.path.is_absolute() || self.portable && is_relative_asset_path(&entry.path))
                    || !ids.insert(entry.id)
                    || entry.folder.is_some_and(|folder| !folders.contains_key(&folder))
                    || entry.comment.len() > MAX_COMMENT
                    || !normalize_tags(entry.tags.iter().map(String::as_str)).is_ok_and(|tags| tags == entry.tags)
                    || entry.audio.as_ref().is_some_and(|audio| !audio.valid())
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

    fn encode(&self, root: Option<&Path>) -> Result<Vec<u8>> {
        self.validate()?;
        let mut portable;
        let document = if self.portable
            && let Some(root) = root
        {
            portable = self.clone();
            for entry in &mut portable.assets {
                if let Ok(path) = entry.path.strip_prefix(root)
                    && is_relative_asset_path(path)
                {
                    entry.path = path.to_owned();
                }
            }
            &portable
        } else {
            self
        };
        let data = serde_json::to_vec_pretty(document).map_err(|error| catalog_error(error.to_string()))?;
        if data.len() as u64 > MAX_BYTES {
            return Err(catalog_error("The catalog exceeds the 4 MiB size limit."));
        }
        Ok(data)
    }
}

fn is_relative_asset_path(path: &Path) -> bool {
    !path.as_os_str().is_empty() && path.components().all(|segment| matches!(segment, std::path::Component::Normal(_)))
}

impl CatalogAudio {
    fn valid(&self) -> bool {
        self.frames > 0
            && self.sample_rate > 0
            && self.channels > 0
            && native_source::extension(self.format).is_some()
            && self.fingerprint.split_once(':').is_some_and(|(size, hash)| {
                size.parse::<u64>().is_ok_and(|size| size > 0 && size <= native_source::MAX_NATIVE_BYTES)
                    && hash.len() == 64
                    && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
    }
}

fn checked_asset_path(file: &Path) -> Result<PathBuf> {
    let (_, path) = open_checked_file(file)?;
    if !is_workspace_media(&path) || path.to_str().is_none() {
        return Err(catalog_error("Choose a supported Workspace file with a Unicode path."));
    }
    Ok(path)
}

fn catalog_audio(path: &Path) -> Result<Option<CatalogAudio>> {
    let pcm_file = path
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|extension| ["wav", "wave", "aif", "aiff", "aifc"].iter().any(|kind| extension.eq_ignore_ascii_case(kind)));
    if !pcm_file {
        return Ok(None);
    }
    let (file, _) = open_checked_file(path)?;
    let info = file.metadata().map_err(|error| catalog_error(error.to_string()))?;
    let size = info.len();
    if size == 0 || size > native_source::MAX_NATIVE_BYTES {
        return Ok(None);
    }
    let before = WorkspaceFileVersion::from_metadata(&info);
    let Ok((info, length_known)) = probe_audio_file(path) else { return Ok(None) };
    let format = FileFormat::of(&info);
    if !length_known || info.frames == 0 || info.codec != craft_audio::CodecId::Pcm || native_source::extension(format).is_none() {
        return Ok(None);
    }
    let fingerprint = format!("{size}:{}", audio_hash(path, size, &|| false)?);
    if WorkspaceFileVersion::read(path)? != before {
        return Err(catalog_error("The audio file changed while the catalog was reading it."));
    }
    Ok(Some(CatalogAudio { frames: info.frames, sample_rate: info.sample_rate, channels: info.channels, format, fingerprint }))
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
