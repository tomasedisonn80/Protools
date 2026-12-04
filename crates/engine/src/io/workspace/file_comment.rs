use super::WorkspaceFileVersion;
use crate::io::{open_checked_file_with, replace_with_owned_temp_using};
use crate::{EngineError, Result, file_access};
use serde::Serialize;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

const DESCRIPTION_BYTES: usize = 256;
const MIN_BEXT_BYTES: u64 = 602;
const MAX_CHUNKS: usize = 65_536;

#[derive(Serialize)]
pub(crate) struct EditableFileComment {
    comment: String,
    revision: WorkspaceFileVersion,
}

pub(crate) fn workspace_file_comment_edit(path: &Path) -> Result<EditableFileComment> {
    let (mut source, path) = open_checked_file_with(path, true)?;
    file_access::check_write(&path).map_err(EngineError::Io)?;
    let info = source.metadata().map_err(|error| at_file(&path, error))?;
    let revision = WorkspaceFileVersion::from_metadata(&info);
    let (_, description) = description_field(&mut source, info.len()).map_err(|error| at_file(&path, error))?;
    if WorkspaceFileVersion::read(&path)? != revision {
        return Err(at_file(&path, changed()));
    }
    let end = description.iter().position(|&byte| byte == 0).unwrap_or(DESCRIPTION_BYTES);
    let comment = String::from_utf8_lossy(&description[..end]).trim_end().to_owned();
    Ok(EditableFileComment { comment, revision })
}

pub(crate) fn edit_workspace_file_comment(path: &Path, comment: &str, expected: Option<&WorkspaceFileVersion>) -> Result<()> {
    if comment.len() > DESCRIPTION_BYTES || comment.contains('\0') {
        return Err(EngineError::BadParams("workspace.set_file_comment".into(), "Enter at most 256 UTF-8 bytes and no NUL characters.".into()));
    }
    let (mut source, path) = open_checked_file_with(path, true)?;
    file_access::check_write(&path).map_err(EngineError::Io)?;
    source.try_lock().map_err(|error| at_file(&path, error))?;
    let info = source.metadata().map_err(|error| at_file(&path, error))?;
    let revision = WorkspaceFileVersion::from_metadata(&info);
    if expected.is_some_and(|expected| expected != &revision) || WorkspaceFileVersion::read(&path)? != revision {
        return Err(at_file(&path, changed()));
    }
    let properties = info.permissions();
    if properties.readonly() {
        return Err(at_file(&path, "The audio file is read-only."));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if info.nlink() > 1 {
            return Err(at_file(&path, "The audio file has hard links. Edit a standalone copy."));
        }
    }
    let (offset, old) = description_field(&mut source, info.len()).map_err(|error| at_file(&path, error))?;
    let mut replacement = [0; DESCRIPTION_BYTES];
    replacement[..comment.len()].copy_from_slice(comment.as_bytes());
    if old == replacement {
        return Ok(());
    }
    replace_with_owned_temp_using(
        &path,
        |target| {
            source.rewind()?;
            copy_audio_bytes(&mut source, target, offset)?;
            target.write_all(&replacement)?;
            source.seek(SeekFrom::Current(DESCRIPTION_BYTES as i64))?;
            copy_audio_bytes(&mut source, target, info.len() - offset - DESCRIPTION_BYTES as u64)?;
            target.set_permissions(properties)
        },
        || {
            if WorkspaceFileVersion::read(&path).is_ok_and(|current| current == revision) { Ok(()) } else { Err(changed()) }
        },
    )
}

fn copy_audio_bytes(source: &mut File, target: &mut File, len: u64) -> io::Result<()> {
    if io::copy(&mut source.take(len), target)? != len {
        return Err(changed());
    }
    Ok(())
}

// Only the fixed-width description can be changed. Walk the RIFF chunk envelope to
// validate all offsets and keep the original headers, padding and payloads as opaque bytes.
fn description_field(source: &mut File, len: u64) -> io::Result<(u64, [u8; DESCRIPTION_BYTES])> {
    let mut header = [0; 12];
    source.read_exact(&mut header)?;
    if &header[..4] != b"RIFF" || &header[8..] != b"WAVE" {
        return Err(invalid("Comment editing requires a RIFF Broadcast Wave file."));
    }
    let end = u64::from(u32::from_le_bytes([header[4], header[5], header[6], header[7]])) + 8;
    if !(12..=len).contains(&end) {
        return Err(invalid("The Broadcast Wave file has an invalid RIFF size."));
    }
    let mut offset = 12;
    let mut description = None;
    let mut chunks = 0;
    while offset < end {
        if chunks == MAX_CHUNKS || end - offset < 8 {
            return Err(invalid("The Broadcast Wave chunk layout is invalid or too complex."));
        }
        source.seek(SeekFrom::Start(offset))?;
        let mut name = [0; 4];
        let mut size = [0; 4];
        source.read_exact(&mut name)?;
        source.read_exact(&mut size)?;
        let size = u64::from(u32::from_le_bytes(size));
        let body = offset + 8;
        offset = body + size + (size % 2);
        if offset > end {
            return Err(invalid("A Broadcast Wave chunk extends beyond the RIFF size."));
        }
        if &name == b"bext" {
            if size < MIN_BEXT_BYTES || description.is_some() {
                return Err(invalid("The Broadcast Wave description is malformed or ambiguous."));
            }
            let mut bytes = [0; DESCRIPTION_BYTES];
            source.read_exact(&mut bytes)?;
            description = Some((body, bytes));
        }
        chunks += 1;
    }
    description.ok_or_else(|| invalid("This file has no embedded Broadcast Wave description to edit."))
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

fn changed() -> io::Error {
    io::Error::other("The audio file changed. Open the comment again before editing.")
}

fn at_file(path: &Path, error: impl std::fmt::Display) -> EngineError {
    EngineError::Io(format!("{}: {error}", path.display()))
}
