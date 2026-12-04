use crate::file_access::{self, AutomationRoots};
use crate::io::{self, PathKind, PortableSessionOptions};
use crate::{Engine, EngineError, Result};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

const MAX_METADATA: u64 = 16_384;

pub(super) fn leaf_path(path: &Path) -> Result<&str> {
    path.to_str().ok_or_else(|| EngineError::Io("Shared project paths must be valid Unicode".into()))
}

pub(super) fn error(path: &Path, why: impl std::fmt::Display) -> EngineError {
    EngineError::Io(format!("{}: {why}", path.display()))
}

pub(super) fn existing_dir(path: &Path, write: bool) -> Result<PathBuf> {
    if !path.is_absolute() {
        return Err(error(path, "choose an absolute directory"));
    }
    file_access::check_read(path).map_err(EngineError::Io)?;
    if write {
        file_access::check_write(path).map_err(EngineError::Io)?;
    }
    let canonical = io::canonical_path(path)?;
    if !matches!(io::path_kind(&canonical), Ok(PathKind::Directory)) {
        return Err(error(path, "expected a directory"));
    }
    Ok(canonical)
}

pub(super) fn child_dir(parent: &Path, child: &str, create: bool) -> Result<PathBuf> {
    let path = parent.join(child);
    if create {
        file_access::check_write(&path).map_err(EngineError::Io)?;
        if let Err(why) = io::create_dir_checked(&path)
            && why.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(error(&path, why));
        }
    }
    file_access::check_read(&path).map_err(EngineError::Io)?;
    if io::path_kind(&path).map_err(|why| error(&path, why))? != PathKind::Directory {
        return Err(error(&path, "expected a managed directory"));
    }
    Ok(path)
}

pub(super) fn transaction<T>(lock: &Path, operation: impl FnOnce() -> Result<T>) -> Result<T> {
    match io::path_kind(lock) {
        Ok(PathKind::File) => {}
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => {}
        Ok(_) => return Err(error(lock, "expected a regular transaction lock")),
        Err(why) => return Err(error(lock, why)),
    }
    io::with_exclusive_file(lock, operation)
}

pub(super) fn read_metadata<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let (file, resolved) = io::open_checked_file(path)?;
    if resolved.parent() != path.parent() {
        return Err(error(path, "metadata points outside its project folder"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_METADATA + 1).read_to_end(&mut bytes).map_err(|why| error(path, why))?;
    if bytes.len() as u64 > MAX_METADATA {
        return Err(error(path, "shared project metadata exceeds the size limit"));
    }
    serde_json::from_slice(&bytes).map_err(|why| error(path, why))
}

pub(super) fn write_metadata(path: &Path, document: &impl Serialize, replace: bool) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(document).map_err(|why| error(path, why))?;
    if bytes.len() as u64 > MAX_METADATA {
        return Err(error(path, "shared project metadata exceeds the size limit"));
    }
    if replace { io::replace_with_owned_temp(path, &bytes) } else { io::write_new_session_file(path, &bytes) }
}

pub(super) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(super) fn stamp() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()
}

pub(super) fn parent(path: &Path) -> Result<&Path> {
    path.parent().ok_or_else(|| error(path, "a parent directory is required"))
}

pub(super) fn load_complete(path: &Path) -> Result<Engine> {
    let source = existing_dir(parent(path)?, false)?;
    let expected = source.join(path.file_name().ok_or_else(|| error(path, "a project filename is required"))?);
    let resolved = io::canonical_path(path)?;
    file_access::check_read(&resolved).map_err(EngineError::Io)?;
    if resolved != expected || !matches!(io::path_kind(&expected), Ok(PathKind::File)) {
        return Err(error(path, "choose a regular SoundCraft project file"));
    }
    let scope = AutomationRoots::new(&[&source], &[]).map_err(|why| error(path, why))?;
    let mut loader = Engine::default();
    let missing = file_access::confine(scope.as_ref(), || io::open_session_linked(&mut loader, &expected, &expected))?;
    if let Some(missing) = missing.first() {
        return Err(error(path, format!("shared project media is unavailable: {missing}")));
    }
    Ok(loader)
}

pub(super) fn copy_portable(engine: &Engine, path: &Path, readers: &[&Path]) -> Result<()> {
    let destination = existing_dir(parent(path)?, true)?;
    // Every installed read root was separately authorized by the caller. The writer can only
    // create files in this newly claimed destination.
    let readers = readers.iter().map(|reader| existing_dir(reader, false)).collect::<Result<Vec<_>>>()?;
    let readers: Vec<_> = readers.iter().map(PathBuf::as_path).collect();
    let scope = AutomationRoots::new(&readers, &[&destination]).map_err(|why| error(path, why))?;
    file_access::confine(scope.as_ref(), || write_portable(engine, path))
}

pub(super) fn write_portable(engine: &Engine, path: &Path) -> Result<()> {
    let options = PortableSessionOptions { pictures: true, preserve_folders: true, ..Default::default() };
    io::save_portable_session(engine, leaf_path(path)?, options)?;
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub(super) fn publish_directory(staged: &mut OwnedDirectory, target: &Path, _document: &Path) -> Result<()> {
    io::move_file_new(&staged.path, target)?.map_err(|why| error(target, why))?;
    staged.keep();
    io::sync_dir(parent(target)?);
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(super) fn publish_directory(staged: &mut OwnedDirectory, target: &Path, document: &Path) -> Result<()> {
    // These filesystems lack the no-replace directory rename. Claim a new directory and expose
    // its session document after all of its sibling media have been installed.
    let mut destination = OwnedDirectory::named(target.to_owned())?;
    for item in io::read_dir_checked(&staged.path).map_err(|why| error(&staged.path, why))? {
        let item = item.map_err(|why| error(&staged.path, why))?;
        let source = item.path();
        if source != document {
            let target = destination.path.join(item.file_name());
            io::rename_checked(&source, &target).map_err(|why| error(&target, why))?;
        }
    }
    let filename = document.file_name().ok_or_else(|| error(document, "missing project filename"))?;
    let delivered = destination.path.join(filename);
    io::move_file_new(document, &delivered)?.map_err(|why| error(&delivered, why))?;
    io::sync_dir(&destination.path);
    io::sync_dir(parent(target)?);
    destination.keep();
    Ok(())
}

pub(super) struct OwnedDirectory {
    pub(super) path: PathBuf,
    keep: bool,
}

impl OwnedDirectory {
    pub(super) fn named(path: PathBuf) -> Result<Self> {
        file_access::check_write(&path).map_err(EngineError::Io)?;
        io::create_dir_checked(&path).map_err(|why| error(&path, why))?;
        Ok(Self { path, keep: false })
    }

    pub(super) fn private(parent: &Path, prefix: &str) -> Result<Self> {
        file_access::check_write(parent).map_err(EngineError::Io)?;
        let path = crate::autosave::create_unique_folder(parent, prefix).map_err(|why| error(parent, why))?;
        Ok(Self { path, keep: false })
    }

    /// A version folder inherits the authorized directory's share permissions.
    pub(super) fn shared(parent: &Path, prefix: &str) -> Result<Self> {
        use std::hash::{BuildHasher, Hasher};
        for _ in 0..16 {
            let random = || std::collections::hash_map::RandomState::new().build_hasher().finish();
            let path = parent.join(format!("{prefix}-{:016x}{:016x}", random(), random()));
            file_access::check_write(&path).map_err(EngineError::Io)?;
            match io::create_dir_checked(&path) {
                Ok(()) => return Ok(Self { path, keep: false }),
                Err(why) if why.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(why) => return Err(error(&path, why)),
            }
        }
        Err(error(parent, "no unused shared version folder name"))
    }

    pub(super) fn keep(&mut self) {
        self.keep = true;
    }
}

impl Drop for OwnedDirectory {
    fn drop(&mut self) {
        if !self.keep {
            let _ = io::remove_tree_checked(&self.path);
        }
    }
}

pub(super) fn directory_id(path: &Path) -> Result<String> {
    path.file_name().and_then(|name| name.to_str()).map(str::to_owned).ok_or_else(|| error(path, "invalid managed folder name"))
}

pub(super) fn valid_id(value: &str, prefix: &str, digits: usize) -> bool {
    value.strip_prefix(prefix).is_some_and(|hex| hex.len() == digits && hex.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')))
}
