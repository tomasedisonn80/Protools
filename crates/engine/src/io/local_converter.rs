//! Shared host-side staging and execution for separately installed converters.
use super::{EngineError, Path, PathBuf, Result};
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub(super) fn error(detail: impl std::fmt::Display) -> EngineError {
    EngineError::Io(detail.to_string())
}

pub(super) fn executable(format: &str, variable: &str, program: &str) -> Result<PathBuf> {
    // External tools follow media references themselves and cannot enforce engine-local limits.
    if crate::file_access::current().is_some() {
        return Err(error(format!("{format} conversion is unavailable in file-scoped automation")));
    }
    let path = std::env::var_os(variable)
        .map(PathBuf::from)
        .ok_or_else(|| error(format!("Set {variable} to the absolute path of an installed {program} executable")))?;
    if !path.is_absolute() {
        return Err(error(format!("{variable} must point to an existing executable by absolute path")));
    }
    let resolved = super::canonical_path(&path).map_err(|why| error(format!("{variable}: {why}")))?;
    if !super::is_regular_read_entry(&resolved) {
        return Err(error(format!("{variable} must point to a regular executable file")));
    }
    Ok(resolved)
}

/// Cleans only a directory that this operation created exclusively.
pub(super) struct Directory {
    path: PathBuf,
    keep: bool,
}

impl Directory {
    pub(super) fn create(path: PathBuf) -> Result<Self> {
        super::create_dir_checked(&path).map_err(|why| error(format!("{}: {why}", path.display())))?;
        Ok(Self { path, keep: false })
    }

    pub(super) fn temp(prefix: &str) -> Result<Self> {
        let mut token = [0; 16];
        getrandom::fill(&mut token).map_err(error)?;
        let path = std::env::temp_dir().join(format!("soundcraft-{prefix}-{:032x}", u128::from_ne_bytes(token)));
        super::create_private_dir_checked(&path).map_err(error)?;
        Ok(Self { path, keep: false })
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn keep(mut self) {
        self.keep = true;
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        if !self.keep {
            let _ = super::remove_tree_checked(&self.path);
        }
    }
}

pub(super) fn run(format: &str, command: &mut Command, stdout: Stdio) -> Result<()> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(Stdio::null())
        .spawn()
        .map_err(|why| error(format!("Could not start {format} converter: {why}")))?;
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(error(format!("{format} converter exited with {status}"))),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(result.err().map_or_else(|| error(format!("{format} conversion timed out")), error));
            }
        }
    }
}

pub(super) fn read_metadata(path: &Path) -> Result<Vec<u8>> {
    const MAX_BYTES: u64 = 8 * 1024 * 1024;
    let (file, _) = super::open_checked_file(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).map_err(error)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(error("Converter metadata exceeds the supported size"));
    }
    Ok(bytes)
}
