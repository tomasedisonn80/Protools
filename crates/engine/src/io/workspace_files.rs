//! Scoped filesystem actions on selected Workspace files.
use super::{MediaWrites, copy_open_file_new, open_checked_file, sync_dir};
use crate::{EngineError, Result, file_access};
use std::collections::BTreeSet;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

const MAX_BATCH: usize = 128;
const MAX_NAMES: usize = 10_000;

/// Make independent copies alongside each original. Existing entries are never overwritten.
pub(crate) fn duplicate_workspace_files(paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let paths = workspace_file_paths(paths)?;
    let mut created = MediaWrites::default();
    let mut copies = Vec::new();
    for path in paths {
        let (mut file, source) = checked_workspace_file(&path)?;
        let folder = source.parent().ok_or_else(|| EngineError::Io("Workspace file has no parent folder".into()))?;
        let copy = duplicate_file(&mut file, &source, folder)?;
        created.files.push(copy.clone());
        copies.push(copy);
    }
    created.commit();
    Ok(copies)
}

fn workspace_file_paths(paths: &[PathBuf]) -> Result<BTreeSet<PathBuf>> {
    if paths.is_empty() || paths.len() > MAX_BATCH || paths.iter().any(|path| path.as_os_str().is_empty()) {
        return Err(EngineError::Io(format!("Select between one and {MAX_BATCH} Workspace files")));
    }
    paths.iter().map(|path| std::path::absolute(path).map_err(|error| file_error(path, error))).collect()
}

fn checked_workspace_file(path: &Path) -> Result<(File, PathBuf)> {
    file_access::check_read(path).map_err(EngineError::Io)?;
    if !std::fs::symlink_metadata(path).is_ok_and(|info| info.is_file()) {
        return Err(EngineError::Io(format!("{}: select a regular file", path.display())));
    }
    open_checked_file(path)
}

fn duplicate_file(file: &mut File, source: &Path, folder: &Path) -> Result<PathBuf> {
    let stem = source.file_stem().and_then(std::ffi::OsStr::to_str).ok_or_else(|| EngineError::Io("The filename must be valid Unicode".into()))?;
    let extension = source.extension().and_then(std::ffi::OsStr::to_str);
    for number in 1..=MAX_NAMES {
        let name = if number == 1 { format!("{stem} copy") } else { format!("{stem} copy {number}") };
        let name = match extension {
            Some(extension) => format!("{name}.{extension}"),
            None => name,
        };
        let path = folder.join(name);
        match scoped_copy(file, &path)? {
            Ok(()) => {
                sync_dir(folder);
                return Ok(path);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(file_error(&path, error)),
        }
    }
    Err(EngineError::Io(format!("{}: no unused copy name", source.display())))
}

fn scoped_copy(file: &mut File, path: &Path) -> Result<io::Result<()>> {
    file_access::check_write(path).map_err(EngineError::Io)?;
    Ok(copy_open_file_new(file, path))
}

fn file_error(path: &Path, error: io::Error) -> EngineError {
    EngineError::Io(format!("{}: {error}", path.display()))
}
