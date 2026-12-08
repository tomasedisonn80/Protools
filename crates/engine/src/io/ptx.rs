//! Native PTX I/O through an explicitly configured, separately installed converter.
use super::{Engine, EngineError, Path, PathBuf, Result, session};
use serde_json::{Value, json};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const CONVERTER: &str = "SOUNDCRAFT_PTX_CONVERTER";

pub(crate) fn is_ptx(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("ptx"))
}

fn io_error(error: impl std::fmt::Display) -> EngineError {
    EngineError::Io(error.to_string())
}

fn converter() -> Result<PathBuf> {
    // An external converter follows media references itself. It cannot inherit engine-level
    // automation folder permissions, so never invoke it for an automation client using them.
    if crate::file_access::current().is_some() {
        return Err(io_error("PTX conversion is unavailable in file-scoped automation"));
    }
    let path = std::env::var_os(CONVERTER)
        .map(PathBuf::from)
        .ok_or_else(|| io_error(format!("Set {CONVERTER} to the absolute path of an installed ptxconv executable")))?;
    if !path.is_absolute() || !path.is_file() {
        return Err(io_error(format!("{CONVERTER} must point to an existing executable by absolute path")));
    }
    Ok(path)
}

// The directory is newly created and owned by this operation. Never clean an existing path.
struct NewDirectory(Option<PathBuf>);

impl NewDirectory {
    fn create(path: PathBuf) -> Result<Self> {
        std::fs::create_dir(&path).map_err(|error| io_error(format!("{}: {error}", path.display())))?;
        Ok(Self(Some(path)))
    }

    fn temp() -> Result<Self> {
        let mut token = [0; 16];
        getrandom::fill(&mut token).map_err(io_error)?;
        let path = std::env::temp_dir().join(format!("soundcraft-ptx-{:032x}", u128::from_ne_bytes(token)));
        let builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        builder.create(&path).map_err(io_error)?;
        Ok(Self(Some(path)))
    }
}

impl Drop for NewDirectory {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

fn convert(converter: &Path, input: &Path, output: &Path, args: &[&str]) -> Result<Value> {
    let mut child = Command::new(converter)
        .arg(input)
        .arg("-o")
        .arg(output)
        .arg("--strict")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| io_error(format!("Could not start PTX converter: {error}")))?;
    let deadline = Instant::now() + Duration::from_secs(120);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(result.err().map_or_else(|| io_error("PTX conversion timed out"), io_error));
            }
        }
    };
    if !status.success() {
        return Err(io_error(format!("PTX converter exited with {status}. Check that the session and linked media are supported in strict mode.")));
    }
    if !output.is_file() {
        return Err(io_error("The PTX converter returned no session"));
    }
    let name = output.file_stem().ok_or_else(|| io_error("Choose a named PTX session"))?.to_string_lossy();
    let report = output.with_file_name(format!("{name}.ptx_convert.json"));
    let bytes = super::read_file(report)?;
    serde_json::from_slice(&bytes).map_err(io_error)
}

pub(crate) fn open(engine: &mut Engine, input: &Path) -> Result<Value> {
    let converter = converter()?;
    let input = super::canonical_path(input)?;
    if !input.is_file() {
        return Err(io_error("Choose a regular PTX session file"));
    }
    let staging = NewDirectory::temp()?;
    let dir = staging.0.as_ref().ok_or_else(|| io_error("Could not create PTX staging"))?;
    let output = dir.join("Imported.scraft");
    let report = convert(&converter, &input, &output, &["--sc-format", "file", "--media", "relative"])?;
    let (mut imported, missing) = session::read_linked_session(&output, &output)?;
    if let Some(error) = missing.first() {
        return Err(io_error(format!("Could not load PTX linked media: {error}")));
    }
    session::detach_writer_session(&mut imported, &output);
    for source in &mut imported.sources {
        if Path::new(&source.path).starts_with(dir) {
            // Converted media generated inside staging is now decoded in the in-memory pool.
            source.path.clear();
            source.unsaved = true;
        }
    }
    engine.replace_session(imported);
    engine.path = None;
    engine.dirty = true;
    Ok(report)
}

pub(crate) fn export(engine: &Engine, path: &Path) -> Result<Value> {
    let converter = converter()?;
    let path = std::path::absolute(path).map_err(io_error)?;
    let dir = path.parent().ok_or_else(|| io_error("Choose a PTX path inside a new project folder"))?;
    if !is_ptx(&path) {
        return Err(io_error("Choose a .ptx path inside a new project folder"));
    }
    let mut target = NewDirectory::create(dir.to_path_buf())?;
    let staging = NewDirectory::temp()?;
    let native = staging.0.as_ref().ok_or_else(|| io_error("Could not create PTX staging"))?.join("Session.scraft");
    let native = native.to_str().ok_or_else(|| io_error("The temporary directory path must be valid Unicode"))?;
    session::save_portable_session(engine, native, Default::default())?;
    let report = convert(&converter, Path::new(native), &path, &["--media", "copy"])?;
    target.0 = None;
    Ok(json!({"path": path, "translation_report": report}))
}
