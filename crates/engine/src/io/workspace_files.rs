//! Scoped filesystem actions on selected Workspace files.
use super::{
    File, MediaWrites, canonical_path, copy_open_file_new, create_dir_new, is_regular_read_entry, move_file_new, open_checked_file,
    read_directory_metadata, same_volume, sync_dir, write_entry_exists,
};
use crate::{EngineError, Result, file_access};
use std::collections::BTreeSet;
use std::io;
use std::path::{Component, Path, PathBuf};

const MAX_BATCH: usize = 128;
const MAX_NAMES: usize = 10_000;

/// Create one named Workspace subfolder and leave any existing entry in place.
pub(crate) fn create_workspace_folder(parent: &Path, name: &str) -> Result<PathBuf> {
    let name_path = Path::new(name);
    if !matches!(name_path.components().next(), Some(Component::Normal(component)) if component == name_path.as_os_str()) || name.trim().is_empty() {
        return Err(EngineError::Io("Enter a single folder name.".into()));
    }
    let folder = parent.join(name_path);
    file_access::check_read(parent).map_err(EngineError::Io)?;
    // Check the entry itself so an existing link is also treated as a conflict.
    if write_entry_exists(&folder)? {
        return Err(EngineError::Io("A file or folder already has that name.".into()));
    }
    match create_dir_new(&folder)? {
        Ok(()) => {
            sync_dir(parent);
            Ok(folder)
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(EngineError::Io("A file or folder already has that name.".into())),
        Err(error) => Err(file_error(&folder, error)),
    }
}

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

#[derive(serde::Serialize)]
#[serde(tag = "status", content = "path", rename_all = "snake_case")]
pub(crate) enum WorkspaceTransfer {
    Moved(PathBuf),
    Copied(PathBuf),
    Conflict(PathBuf),
    Unchanged,
}

/// Transfer one file to an explicit folder. Same-volume drops move unless copy is requested.
pub(crate) fn transfer_workspace_file(source: &Path, folder: &Path, copy: bool, keep_both: bool) -> Result<WorkspaceTransfer> {
    let (mut file, source) = checked_workspace_file(source)?;
    let folder = canonical_path(folder)?;
    let metadata = read_directory_metadata(&folder)?;
    let parent = source.parent().ok_or_else(|| EngineError::Io("Workspace file has no parent folder".into()))?;
    let name = source.file_name().ok_or_else(|| EngineError::Io("Workspace file has no name".into()))?;
    let destination = folder.join(name);
    let mut copy = copy || !same_volume(&file, &source, &folder, &metadata).map_err(|error| file_error(&folder, error))?;
    if destination == source && !copy {
        return Ok(WorkspaceTransfer::Unchanged);
    }
    file_access::check_write(&folder).map_err(EngineError::Io)?;

    for number in 0..=MAX_NAMES {
        let target = if number == 0 { destination.clone() } else { folder.join(copy_name(&source, number)) };
        let result = if write_entry_exists(&target)? {
            Err(io::ErrorKind::AlreadyExists.into())
        } else {
            file_access::check_write(&target).map_err(EngineError::Io)?;
            if copy {
                copy_open_file_new(&mut file, &target)
            } else {
                match move_file_new(&source, &target)? {
                    Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
                        copy = true;
                        copy_open_file_new(&mut file, &target)
                    }
                    other => other,
                }
            }
        };
        match result {
            Ok(()) => {
                sync_dir(&folder);
                if !copy {
                    sync_dir(parent);
                }
                return Ok(if copy { WorkspaceTransfer::Copied(target) } else { WorkspaceTransfer::Moved(target) });
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                if !keep_both {
                    return Ok(WorkspaceTransfer::Conflict(target));
                }
            }
            Err(error) => return Err(file_error(&target, error)),
        }
    }
    Err(EngineError::Io(format!("{}: no unused copy name", source.display())))
}

fn workspace_file_paths(paths: &[PathBuf]) -> Result<BTreeSet<PathBuf>> {
    if paths.is_empty() || paths.len() > MAX_BATCH || paths.iter().any(|path| path.as_os_str().is_empty()) {
        return Err(EngineError::Io(format!("Select between one and {MAX_BATCH} Workspace files")));
    }
    paths.iter().map(|path| std::path::absolute(path).map_err(|error| file_error(path, error))).collect()
}

fn checked_workspace_file(path: &Path) -> Result<(File, PathBuf)> {
    file_access::check_read(path).map_err(EngineError::Io)?;
    if !is_regular_read_entry(path) {
        return Err(EngineError::Io(format!("{}: select a regular file", path.display())));
    }
    open_checked_file(path)
}

fn duplicate_file(file: &mut File, source: &Path, folder: &Path) -> Result<PathBuf> {
    for number in 1..=MAX_NAMES {
        let path = folder.join(copy_name(source, number));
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

fn copy_name(source: &Path, number: usize) -> std::ffi::OsString {
    let mut name = source.file_stem().unwrap_or_default().to_os_string();
    name.push(" copy");
    if number > 1 {
        name.push(format!(" {number}"));
    }
    if let Some(extension) = source.extension() {
        name.push(".");
        name.push(extension);
    }
    name
}

fn scoped_copy(file: &mut File, path: &Path) -> Result<io::Result<()>> {
    file_access::check_write(path).map_err(EngineError::Io)?;
    Ok(copy_open_file_new(file, path))
}

fn file_error(path: &Path, error: io::Error) -> EngineError {
    EngineError::Io(format!("{}: {error}", path.display()))
}
