//! A bounded profile index of audio metadata keyed by relative path and file revision.
use super::cache::write_profile_slot;
use super::metadata::{self, FileText, Header};
use super::{AudioFileProperties, EntryMatch, WorkspaceFileVersion, extension, walk, workspace_children};
use crate::io::{canonical_path, open_checked_file};
use crate::{EngineError, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

const FORMAT: u16 = 1;
const MAX_RECORDS: usize = 8_192;
const MAX_INDEX_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
struct IndexedFile {
    version: WorkspaceFileVersion,
    properties: AudioFileProperties,
    #[serde(default)]
    text: Option<FileText>,
    #[serde(default)]
    text_checked: bool,
}

#[derive(Deserialize, Serialize)]
struct Index {
    format: u16,
    root: [u8; 32],
    files: BTreeMap<String, IndexedFile>,
}

struct Slot {
    root: [u8; 32],
    file: PathBuf,
}

impl Slot {
    fn for_root(root: &Path, cache: &Path) -> Result<Self> {
        let root: [u8; 32] = Sha256::digest(canonical_path(root)?.as_os_str().as_encoded_bytes()).into();
        // A fixed set of 16 profile files keeps storage bounded across large library workflows.
        let file = cache.join(format!("{:x}.json", root[0] & 0x0f));
        Ok(Self { root, file })
    }

    fn load(&self) -> Option<Index> {
        let (file, _) = open_checked_file(&self.file).ok()?;
        let mut bytes = Vec::new();
        file.take(MAX_INDEX_BYTES + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 > MAX_INDEX_BYTES {
            return None;
        }
        let index: Index = serde_json::from_slice(&bytes).ok()?;
        (index.format == FORMAT && index.root == self.root && index.files.len() <= MAX_RECORDS).then_some(index)
    }
}

#[derive(Debug, Serialize)]
pub struct WorkspaceIndexReport {
    pub indexed: usize,
    pub reused: usize,
    pub probed: usize,
    pub removed: usize,
    pub unavailable: usize,
    pub limited: bool,
}

/// Refresh the selected library tree. An ordinary refresh opens headers only for changed,
/// previously unavailable and newly found audio. A forced refresh ignores old measurements.
pub fn refresh_workspace_index(root: &Path, cache: &Path, force: bool, canceled: impl Fn() -> bool) -> Result<Option<WorkspaceIndexReport>> {
    if canceled() {
        return Ok(None);
    }
    let root = canonical_path(root)?;
    crate::file_access::check_write(cache).map_err(EngineError::Io)?;
    let slot = Slot::for_root(&root, cache)?;
    let files = slot.load().map_or_else(BTreeMap::new, |index| index.files);
    let mut refresh = Refresh { root: &root, force, previous: files, next: BTreeMap::new(), reused: 0, probed: 0, unavailable: 0 };
    let Some(walked) = walk(&root, &canceled, workspace_children, |path| refresh.inspect(path))? else { return Ok(None) };
    // An incomplete listing cannot establish which unvisited files were removed. Keep their
    // old metadata, subject to the same record limit and lookup validation on later searches.
    let incomplete = walked.limited || walked.skipped > 0;
    let removed = if incomplete { 0 } else { refresh.previous.len() };
    if incomplete {
        refresh.next.extend(refresh.previous.into_iter().take(MAX_RECORDS.saturating_sub(refresh.next.len())));
    }
    let indexed = refresh.next.len();
    let bytes =
        serde_json::to_vec(&Index { format: FORMAT, root: slot.root, files: refresh.next }).map_err(|error| EngineError::Io(error.to_string()))?;
    if bytes.len() as u64 > MAX_INDEX_BYTES {
        return Err(EngineError::Io("The Workspace index is too large. Choose a smaller folder.".into()));
    }
    if canceled() {
        return Ok(None);
    }
    write_profile_slot(cache, &slot.file, "index.tmp", &bytes)?;
    Ok(Some(WorkspaceIndexReport {
        indexed,
        reused: refresh.reused,
        probed: refresh.probed,
        removed,
        unavailable: refresh.unavailable + walked.skipped,
        limited: walked.limited,
    }))
}

struct Refresh<'a> {
    root: &'a Path,
    force: bool,
    previous: BTreeMap<String, IndexedFile>,
    next: BTreeMap<String, IndexedFile>,
    reused: usize,
    probed: usize,
    unavailable: usize,
}

impl Refresh<'_> {
    fn inspect(&mut self, path: &Path) -> Result<EntryMatch> {
        if !craft_audio::DECODE_EXTENSIONS.contains(&extension(path).as_str()) {
            return Ok(EntryMatch::Excluded);
        }
        if self.next.len() == MAX_RECORDS || self.probed == MAX_RECORDS {
            return Ok(EntryMatch::Limit);
        }
        let Some(key) = relative_key(self.root, path) else {
            self.unavailable += 1;
            return Ok(EntryMatch::Excluded);
        };
        let old = self.previous.remove(key);
        let version = WorkspaceFileVersion::read(path)?;
        if !self.force
            && let Some(old) = old.filter(|record| record.text_checked && current_record(record, &version))
        {
            self.next.insert(key.to_owned(), old);
            self.reused += 1;
            return Ok(EntryMatch::Excluded);
        }
        self.probed += 1;
        match metadata::probe(path) {
            Ok(header) if WorkspaceFileVersion::read(path).is_ok_and(|after| after == version) => {
                self.next.insert(key.to_owned(), IndexedFile { version, properties: header.properties, text: header.text, text_checked: true });
            }
            _ => self.unavailable += 1,
        }
        Ok(EntryMatch::Excluded)
    }
}

pub(super) struct MetadataIndex(Option<Index>);

impl MetadataIndex {
    pub(super) fn load(root: &Path, cache: Option<&Path>) -> Self {
        Self(cache.and_then(|cache| Slot::for_root(root, cache).ok()).and_then(|slot| slot.load()))
    }

    pub(super) fn header(&self, root: &Path, path: &Path, text_needed: bool) -> Option<Header> {
        let found = self.0.as_ref()?.files.get(relative_key(root, path)?)?;
        let version = WorkspaceFileVersion::read(path).ok()?;
        (current_record(found, &version) && (!text_needed || found.text_checked))
            .then(|| Header { properties: found.properties, text: found.text.clone() })
    }
}

fn relative_key<'a>(root: &Path, path: &'a Path) -> Option<&'a str> {
    path.strip_prefix(root).ok()?.to_str()
}

fn current_record(record: &IndexedFile, version: &WorkspaceFileVersion) -> bool {
    version.has_modified_time() && record.version == *version && record.properties.sample_rate > 0 && record.properties.channels > 0
}
