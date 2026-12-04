//! A bounded profile index of audio metadata keyed by relative path and file revision.
use super::cache::with_profile_writer;
use super::metadata::{self, FileText, Header};
use super::{AudioFileProperties, EntryMatch, WorkspaceFileVersion, extension, walk, workspace_children};
use crate::io::{canonical_path, open_checked_file};
use crate::{EngineError, Result, file_access};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::Metadata;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

const FORMAT: u16 = 1;
const SLOTS: u8 = 16;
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
    #[serde(default)]
    library: Option<Library>,
    files: BTreeMap<String, IndexedFile>,
}

#[derive(Deserialize, Serialize)]
struct Library {
    path: PathBuf,
    identity: DirectoryIdentity,
}

#[derive(Deserialize, Eq, PartialEq, Serialize)]
struct DirectoryIdentity {
    created: Option<SystemTime>,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
}

impl DirectoryIdentity {
    fn new(info: &Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            created: info.created().ok(),
            #[cfg(unix)]
            device: info.dev(),
            #[cfg(unix)]
            inode: info.ino(),
        }
    }
}

fn root_key(root: &Path) -> [u8; 32] {
    Sha256::digest(root.as_os_str().as_encoded_bytes()).into()
}

fn slot_path(cache: &Path, slot: u8) -> PathBuf {
    cache.join(format!("{slot:x}.json"))
}

fn read_index(path: &Path) -> Option<Index> {
    let (file, _) = open_checked_file(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_INDEX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_INDEX_BYTES {
        return None;
    }
    let index: Index = serde_json::from_slice(&bytes).ok()?;
    (index.format == FORMAT && index.files.len() <= MAX_RECORDS).then_some(index)
}

fn root_slot(cache: &Path, key: &[u8; 32]) -> (Option<PathBuf>, Option<Index>) {
    let mut vacant = None;
    for offset in 0..SLOTS {
        let path = slot_path(cache, (key[0] % SLOTS + offset) % SLOTS);
        match read_index(&path) {
            Some(index) if index.root == *key => return (Some(path), Some(index)),
            Some(_) => {}
            None if vacant.is_none() => vacant = Some(path),
            None => {}
        }
    }
    (vacant, None)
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
    let info = std::fs::metadata(&root).map_err(|error| EngineError::Io(format!("{}: {error}", root.display())))?;
    let key = root_key(&root);
    let (slot, old) = root_slot(cache, &key);
    if slot.is_none() {
        return Err(EngineError::Io("The Workspace index already contains 16 libraries.".into()));
    }
    let files = old.map_or_else(BTreeMap::new, |index| index.files);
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
    let library = Library { path: root.clone(), identity: DirectoryIdentity::new(&info) };
    let bytes = serde_json::to_vec(&Index { format: FORMAT, root: key, library: Some(library), files: refresh.next })
        .map_err(|error| EngineError::Io(error.to_string()))?;
    if bytes.len() as u64 > MAX_INDEX_BYTES {
        return Err(EngineError::Io("The Workspace index is too large. Choose a smaller folder.".into()));
    }
    if canceled() {
        return Ok(None);
    }
    with_profile_writer(cache, || {
        // Choose the slot again while holding the writer lock so simultaneous updates of
        // different libraries cannot replace each other's records.
        let (slot, _) = root_slot(cache, &key);
        let slot = slot.ok_or_else(|| EngineError::Io("The Workspace index already contains 16 libraries.".into()))?;
        crate::io::replace_file(&cache.join("index.tmp"), &slot, &bytes)
    })?;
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
        Self(cache.and_then(|cache| canonical_path(root).ok().and_then(|root| root_slot(cache, &root_key(&root)).1)))
    }

    pub(super) fn header(&self, root: &Path, path: &Path, text_needed: bool) -> Option<Header> {
        let found = self.0.as_ref()?.files.get(relative_key(root, path)?)?;
        let version = WorkspaceFileVersion::read(path).ok()?;
        (current_record(found, &version) && (!text_needed || found.text_checked))
            .then(|| Header { properties: found.properties, text: found.text.clone() })
    }
}

pub(super) fn search_catalog(cache: &Path, query: &super::MediaQuery, canceled: impl Fn() -> bool) -> Result<Option<super::WorkspaceMatches>> {
    file_access::check_read(cache).map_err(EngineError::Io)?;
    let mut result = super::WorkspaceMatches::default();
    let mut probes = 0;
    for slot in 0..SLOTS {
        if canceled() {
            return Ok(None);
        }
        let Some(mut index) = read_index(&slot_path(cache, slot)) else { continue };
        let Some(library) = index.library.take().filter(|library| authorized(library, &index.root)) else { continue };
        let online = library.online(&index.files);
        for (key, file) in index.files {
            if canceled() {
                return Ok(None);
            }
            if !query.filename.matches(Path::new(&key)) {
                continue;
            }
            let Some(path) = entry_path(&library.path, &key) else { continue };
            let matched = if online {
                match online_match(&path, file, query, &mut probes) {
                    Some(matched) => matched,
                    None => continue,
                }
            } else {
                query.header_matches(&Header { properties: file.properties, text: file.text })
            };
            match matched {
                EntryMatch::Confirmed if online => result.paths.push(path),
                EntryMatch::Confirmed => result.offline.push(path),
                EntryMatch::MetadataUnavailable if online => result.metadata_unavailable.push(path),
                EntryMatch::Limit => result.limited = true,
                _ => {}
            }
            if result.paths.len() + result.offline.len() + result.metadata_unavailable.len() >= super::MAX_MATCHES {
                result.limited = true;
                break;
            }
        }
        if result.limited {
            break;
        }
    }
    result.paths.sort();
    result.paths.dedup();
    result.offline.sort();
    result.offline.dedup();
    result.offline.retain(|path| result.paths.binary_search(path).is_err());
    result.metadata_unavailable.sort();
    result.metadata_unavailable.dedup();
    result.metadata_unavailable.retain(|path| result.paths.binary_search(path).is_err() && result.offline.binary_search(path).is_err());
    Ok(Some(result))
}

fn online_match(path: &Path, file: IndexedFile, query: &super::MediaQuery, probes: &mut usize) -> Option<EntryMatch> {
    let info = std::fs::symlink_metadata(path).ok()?.is_file();
    if !info {
        return None;
    }
    if !query.uses_header() {
        return Some(EntryMatch::Confirmed);
    }
    let revision = WorkspaceFileVersion::read(path).ok()?;
    if current_record(&file, &revision) && (query.metadata.is_empty() || file.text_checked) {
        return Some(query.header_matches(&Header { properties: file.properties, text: file.text }));
    }
    if *probes == super::MAX_METADATA_PROBES {
        return Some(EntryMatch::Limit);
    }
    *probes += 1;
    Some(metadata::probe(path).map_or(EntryMatch::MetadataUnavailable, |header| query.header_matches(&header)))
}

fn authorized(library: &Library, key: &[u8; 32]) -> bool {
    library.path.is_absolute() && root_key(&library.path) == *key && file_access::check_read(&library.path).is_ok()
}

fn entry_path(root: &Path, key: &str) -> Option<PathBuf> {
    let relative = Path::new(key);
    if key.is_empty() || !relative.components().all(|component| matches!(component, Component::Normal(_))) {
        return None;
    }
    let path = root.join(relative);
    file_access::check_read(&path).ok()?;
    Some(path)
}

impl Library {
    fn online(&self, files: &BTreeMap<String, IndexedFile>) -> bool {
        let Ok(info) = std::fs::metadata(&self.path) else { return false };
        if !info.is_dir() {
            return false;
        }
        if DirectoryIdentity::new(&info) == self.identity {
            return true;
        }
        // Some systems assign a different device number on remount. Look for unchanged
        // library files before treating a replacement mount point as the original volume.
        files.iter().take(32).any(|(key, file)| {
            entry_path(&self.path, key)
                .and_then(|path| WorkspaceFileVersion::read(&path).ok())
                .is_some_and(|revision| revision.same_content_revision(&file.version))
        })
    }
}

fn relative_key<'a>(root: &Path, path: &'a Path) -> Option<&'a str> {
    path.strip_prefix(root).ok()?.to_str()
}

fn current_record(record: &IndexedFile, version: &WorkspaceFileVersion) -> bool {
    version.has_modified_time() && record.version == *version && record.properties.sample_rate > 0 && record.properties.channels > 0
}
