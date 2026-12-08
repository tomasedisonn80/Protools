//! Native PTX I/O through an explicitly configured, separately installed converter.
use super::local_converter::{self, Directory, error as io_error};
use super::{Engine, Path, Result, session};
use serde_json::{Value, json};
use std::process::{Command, Stdio};

const CONVERTER: &str = "SOUNDCRAFT_PTX_CONVERTER";

pub(crate) fn is_ptx(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("ptx"))
}

fn convert(converter: &Path, input: &Path, output: &Path, args: &[&str]) -> Result<Value> {
    let mut command = Command::new(converter);
    command.arg(input).arg("-o").arg(output).arg("--strict").args(args);
    local_converter::run("PTX", &mut command, Stdio::null())?;
    if !super::is_regular_read_entry(output) {
        return Err(io_error("The PTX converter returned no session"));
    }
    let name = output.file_stem().ok_or_else(|| io_error("Choose a named PTX session"))?.to_string_lossy();
    let report = output.with_file_name(format!("{name}.ptx_convert.json"));
    let bytes = local_converter::read_metadata(&report)?;
    serde_json::from_slice(&bytes).map_err(io_error)
}

pub(crate) fn open(engine: &mut Engine, input: &Path) -> Result<Value> {
    let converter = local_converter::executable("PTX", CONVERTER, "ptxconv")?;
    let input = super::canonical_path(input)?;
    if !super::is_regular_read_entry(&input) {
        return Err(io_error("Choose a regular PTX session file"));
    }
    let staging = Directory::temp("ptx")?;
    let dir = staging.path();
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
    let converter = local_converter::executable("PTX", CONVERTER, "ptxconv")?;
    let path = std::path::absolute(path).map_err(io_error)?;
    let dir = path.parent().ok_or_else(|| io_error("Choose a PTX path inside a new project folder"))?;
    if !is_ptx(&path) {
        return Err(io_error("Choose a .ptx path inside a new project folder"));
    }
    let target = Directory::create(dir.to_path_buf())?;
    let staging = Directory::temp("ptx")?;
    let native = staging.path().join("Session.scraft");
    let native = native.to_str().ok_or_else(|| io_error("The temporary directory path must be valid Unicode"))?;
    session::save_portable_session(engine, native, Default::default())?;
    let report = convert(&converter, Path::new(native), &path, &["--media", "copy"])?;
    target.keep();
    Ok(json!({"path": path, "translation_report": report}))
}
