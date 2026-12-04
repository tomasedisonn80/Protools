//! Scoped filesystem actions on selected Workspace files.
use super::{MediaWrites, canonical_path, copy_open_file_new, open_checked_file, sync_dir};
use crate::{EngineError, Result, file_access};
use std::collections::BTreeSet;
use std::fs::File;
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
    file_access::check_write(parent).map_err(EngineError::Io)?;
    // Check the entry itself so an existing link is also treated as a conflict.
    if folder.symlink_metadata().is_ok() {
        return Err(EngineError::Io("A file or folder already has that name.".into()));
    }
    file_access::check_write(&folder).map_err(EngineError::Io)?;
    match std::fs::create_dir(&folder) {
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
    let metadata = std::fs::metadata(&folder).map_err(|error| file_error(&folder, error))?;
    if !metadata.is_dir() {
        return Err(EngineError::Io(format!("{}: select a folder", folder.display())));
    }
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
        let result = if target.symlink_metadata().is_ok() {
            Err(io::ErrorKind::AlreadyExists.into())
        } else {
            file_access::check_write(&target).map_err(EngineError::Io)?;
            if copy {
                copy_open_file_new(&mut file, &target)
            } else {
                file_access::check_write(&source).map_err(EngineError::Io)?;
                match move_new(&source, &target) {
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

#[cfg(unix)]
fn same_volume(file: &File, _source: &Path, _folder: &Path, destination: &std::fs::Metadata) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    Ok(file.metadata()?.dev() == destination.dev())
}

#[cfg(windows)]
fn same_volume(_file: &File, source: &Path, folder: &Path, _destination: &std::fs::Metadata) -> io::Result<bool> {
    fn mount(path: &Path) -> io::Result<String> {
        let name = windows_path(path)?;
        winsafe::GetVolumePathName(name).map_err(|error| io::Error::from_raw_os_error(error.raw() as i32))
    }
    Ok(mount(source)?.eq_ignore_ascii_case(&mount(folder)?))
}

#[cfg(not(any(unix, windows)))]
fn same_volume(_file: &File, _source: &Path, _folder: &Path, _destination: &std::fs::Metadata) -> io::Result<bool> {
    Ok(true)
}

#[cfg(windows)]
fn windows_path(path: &Path) -> io::Result<&str> {
    path.to_str().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "The filename must be valid Unicode"))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn move_new(source: &Path, target: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, source, CWD, target, RenameFlags::NOREPLACE).map_err(|error| io::Error::from_raw_os_error(error.raw_os_error()))
}

#[cfg(windows)]
fn move_new(source: &Path, target: &Path) -> io::Result<()> {
    winsafe::MoveFileEx(windows_path(source)?, Some(windows_path(target)?), winsafe::co::MOVEFILE::WRITE_THROUGH)
        .map_err(|error| io::Error::from_raw_os_error(error.raw() as i32))
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn move_new(source: &Path, target: &Path) -> io::Result<()> {
    std::fs::hard_link(source, target)?;
    if let Err(error) = std::fs::remove_file(source) {
        let _ = std::fs::remove_file(target);
        return Err(error);
    }
    Ok(())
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
