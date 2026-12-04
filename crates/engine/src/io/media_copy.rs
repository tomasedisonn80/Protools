//! Stage a cancellable media copy before publishing its complete destination.
use super::{WorkspaceFileVersion, canonical_path, move_file_new, open_checked_file, sync_dir};
use crate::{EngineError, Result, file_access};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

const COPY_BLOCK: usize = 256 * 1024;

#[derive(Clone, Copy)]
pub struct MediaCopyProgress {
    pub bytes: u64,
    pub total: u64,
}

/// Copy an existing file into a chosen directory. Returning false from `keep_copying`
/// cancels the operation. Readers see the complete file only after the final checkpoint.
pub fn copy_media_file(source: &Path, folder: &Path, mut keep_copying: impl FnMut(MediaCopyProgress) -> bool) -> Result<Option<PathBuf>> {
    let version = WorkspaceFileVersion::read(source)?;
    let (mut file, canonical) = open_checked_file(source)?;
    let folder = canonical_path(folder)?;
    let name = source.file_name().ok_or_else(|| EngineError::Io("Choose a named source media file.".into()))?;
    let destination = folder.join(name);
    file_access::check_write(&folder).map_err(EngineError::Io)?;
    file_access::check_write(&destination).map_err(EngineError::Io)?;
    if destination.symlink_metadata().is_ok() {
        return Err(at_path(&destination, io::Error::from(io::ErrorKind::AlreadyExists)));
    }

    let total = file.metadata().map_err(|error| at_path(&canonical, error))?.len();
    if !keep_copying(MediaCopyProgress { bytes: 0, total }) {
        return Ok(None);
    }
    let mut staging = StagedCopy::new(&folder)?;
    {
        let mut output = staging.open()?;
        if !write_copy(&mut file, &mut output, total, &mut keep_copying).map_err(|error| at_path(&destination, error))? {
            return Ok(None);
        }
        output.sync_all().map_err(|error| at_path(&destination, error))?;
    }
    if WorkspaceFileVersion::read(source)? != version {
        return Err(at_path(source, io::Error::other("The source media changed during the copy.")));
    }
    if !keep_copying(MediaCopyProgress { bytes: total, total }) {
        return Ok(None);
    }
    file_access::check_write(&destination).map_err(EngineError::Io)?;
    move_file_new(&staging.path, &destination)?.map_err(|error| at_path(&destination, error))?;
    staging.owns_part = false;
    sync_dir(&folder);
    Ok(Some(destination))
}

fn write_copy(source: &mut File, output: &mut File, total: u64, keep_copying: &mut impl FnMut(MediaCopyProgress) -> bool) -> io::Result<bool> {
    let mut source = source.take(total);
    let mut buffer = vec![0; COPY_BLOCK];
    let mut bytes = 0;
    loop {
        let count = match source.read(&mut buffer) {
            Ok(0) if bytes == total => return Ok(true),
            Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "The source media ended before the copy completed.")),
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        output.write_all(&buffer[..count])?;
        bytes += count as u64;
        if !keep_copying(MediaCopyProgress { bytes, total }) {
            return Ok(false);
        }
    }
}

struct StagedCopy {
    folder: PathBuf,
    path: PathBuf,
    owns_part: bool,
}

impl StagedCopy {
    fn new(destination: &Path) -> Result<Self> {
        let folder = crate::autosave::create_unique_folder(destination, ".soundcraft-media-copy").map_err(|error| at_path(destination, error))?;
        let path = folder.join("media.part");
        Ok(Self { folder, path, owns_part: false })
    }

    fn open(&mut self) -> Result<File> {
        file_access::check_write(&self.path).map_err(EngineError::Io)?;
        let file = OpenOptions::new().create_new(true).write(true).open(&self.path).map_err(|error| at_path(&self.path, error))?;
        self.owns_part = true;
        Ok(file)
    }
}

impl Drop for StagedCopy {
    fn drop(&mut self) {
        if self.owns_part {
            let _ = std::fs::remove_file(&self.path);
        }
        let _ = std::fs::remove_dir(&self.folder);
    }
}

fn at_path(path: &Path, error: io::Error) -> EngineError {
    EngineError::Io(format!("{}: {error}", path.display()))
}
