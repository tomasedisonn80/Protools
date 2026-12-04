use super::{CommandSpec, always, bad, has_selection, position_param, range_param, str_param, tracks_required};
use crate::{Engine, Result, cmd};
use serde_json::Value;
use std::path::Path;

const IMPORT: &str = "file.import_adm";
const PREVIEW: &str = "file.preview_adm";
const MOTION: &str = "file.apply_adm_motion";
const EXPORT: &str = "file.export_adm";
const BUNDLE: &str = "file.export_adm_bundle";

pub(super) fn specs() -> [CommandSpec; 5] {
    [
        cmd!(query "file.preview_adm", "Inspect ADM Master", [], None,
        "{path} — list ADM timing, beds, objects and physical channel assignments", always, |_, params| {
            let path = str_param(params, "path").ok_or_else(|| bad(PREVIEW, "`path` required"))?;
            crate::adm::preview(Path::new(path))
        }),
        cmd!(
            "file.import_adm",
            "ADM Master…",
            ["File", "Import"],
            None,
            "{path, at?: position, use_timestamp?: false, link_media?: false} — import editable beds and objects",
            stopped,
            import
        ),
        cmd!(
            "file.apply_adm_motion",
            "Apply ADM Object Motion",
            [],
            None,
            "{path, at?: position, use_timestamp?: false, targets: [{part: preview index, track: id}]} — update only surround automation",
            stopped,
            apply_motion
        ),
        cmd!(noundo "file.export_adm", "Selected Tracks as ADM Master…", ["File", "Export"], None,
            "{path, tracks?, start?, end?} — BW64 PCM and editable position metadata", has_selection, export),
        cmd!(noundo "file.export_adm_bundle", "ADM Master and Re-renders…", ["File", "Export"], None,
            "{path, tracks?, start?, end?, renders?: [stereo, 5.1]} — write the shared master and speaker versions", has_selection,
            |engine, params| export_with_renders(engine, params, BUNDLE)),
    ]
}

fn stopped(engine: &Engine) -> std::result::Result<(), String> {
    if engine.transport.playing || engine.transport.recording { Err("Stop playback and recording before importing ADM".into()) } else { Ok(()) }
}

fn import(engine: &mut Engine, params: &Value) -> Result<Value> {
    let (path, at, use_timestamp) = args(engine, params, IMPORT)?;
    let link_media =
        params.get("link_media").map_or(Ok(false), |value| value.as_bool().ok_or_else(|| bad(IMPORT, "`link_media` must be a boolean")))?;
    let (updated, report) = crate::adm::import(engine.session(), Path::new(path), at, use_timestamp, link_media)?;
    *engine.session_mut() = updated;
    Ok(report)
}

fn apply_motion(engine: &mut Engine, params: &Value) -> Result<Value> {
    let (path, at, use_timestamp) = args(engine, params, MOTION)?;
    let entries = params
        .get("targets")
        .and_then(Value::as_array)
        .filter(|rows| !rows.is_empty() && rows.len() <= 256)
        .ok_or_else(|| bad(MOTION, "choose one to 256 ADM object and track pairs"))?;
    let targets = entries
        .iter()
        .map(|entry| serde_json::from_value(entry.clone()).map_err(|error| bad(MOTION, error.to_string())))
        .collect::<Result<Vec<_>>>()?;
    let (updated, report) = crate::adm::apply_motion(engine.session(), Path::new(path), at, use_timestamp, &targets)?;
    *engine.session_mut() = updated;
    Ok(report)
}

fn args<'a>(engine: &Engine, params: &'a Value, id: &str) -> Result<(&'a str, soundcraft_time::Samples, bool)> {
    stopped(engine).map_err(|reason| bad(id, reason))?;
    let path = str_param(params, "path").ok_or_else(|| bad(id, "`path` required"))?;
    let use_timestamp =
        params.get("use_timestamp").map_or(Ok(false), |value| value.as_bool().ok_or_else(|| bad(id, "`use_timestamp` must be a boolean")))?;
    if use_timestamp && params.get("at").is_some() {
        return Err(bad(id, "choose a destination position or the Broadcast Wave timestamp"));
    }
    let at = position_param(engine, id, params, "at")?.unwrap_or(engine.session().edit.selection.start).max(0);
    Ok((path, at, use_timestamp))
}

fn export(engine: &mut Engine, params: &Value) -> Result<Value> {
    export_with_renders(engine, params, EXPORT)
}

fn export_with_renders(engine: &Engine, params: &Value, command: &str) -> Result<Value> {
    use soundcraft_model::ChannelFormat::{Stereo, Surround51};
    let path = str_param(params, "path").ok_or_else(|| bad(command, "`path` required"))?;
    let tracks = tracks_required(engine, command, params)?;
    let range = range_param(engine, command, params)?;
    let path = Path::new(path);
    let file = if path.extension().is_none() { path.with_extension("wav") } else { path.to_path_buf() };
    let formats = if command == BUNDLE {
        match params.get("renders") {
            None => vec![Stereo, Surround51],
            Some(value) => {
                let values = value
                    .as_array()
                    .filter(|values| (1..=2).contains(&values.len()))
                    .ok_or_else(|| bad(command, "choose stereo, 5.1, or both re-renders"))?;
                let mut formats = Vec::new();
                for value in values {
                    let format = match value.as_str() {
                        Some("stereo") => Stereo,
                        Some("5.1") => Surround51,
                        _ => return Err(bad(command, "supported ADM re-renders are stereo and 5.1")),
                    };
                    if formats.contains(&format) {
                        return Err(bad(command, "a re-render layout can only be requested once"));
                    }
                    formats.push(format);
                }
                formats
            }
        }
    } else {
        Vec::new()
    };
    crate::adm::export_master(engine.session(), &file, &tracks, range, &formats)
}
