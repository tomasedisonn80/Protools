use super::{CommandSpec, always, bad, position_param, str_param};
use crate::{Engine, Result, cmd};
use serde_json::Value;
use std::path::Path;

const IMPORT: &str = "file.import_adm";
const PREVIEW: &str = "file.preview_adm";

pub(super) fn specs() -> [CommandSpec; 2] {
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
            "{path, at?: position, use_timestamp?: false} — copy managed PCM into editable bed and object tracks",
            stopped,
            import
        ),
    ]
}

fn stopped(engine: &Engine) -> std::result::Result<(), String> {
    if engine.transport.playing || engine.transport.recording { Err("Stop playback and recording before importing ADM".into()) } else { Ok(()) }
}

fn import(engine: &mut Engine, params: &Value) -> Result<Value> {
    stopped(engine).map_err(|reason| bad(IMPORT, reason))?;
    let path = str_param(params, "path").ok_or_else(|| bad(IMPORT, "`path` required"))?;
    let use_timestamp =
        params.get("use_timestamp").map_or(Ok(false), |value| value.as_bool().ok_or_else(|| bad(IMPORT, "`use_timestamp` must be a boolean")))?;
    if use_timestamp && params.get("at").is_some() {
        return Err(bad(IMPORT, "choose a destination position or the Broadcast Wave timestamp"));
    }
    let at = position_param(engine, IMPORT, params, "at")?.unwrap_or(engine.session().edit.selection.start).max(0);
    let (updated, report) = crate::adm::import(engine.session(), Path::new(path), at, use_timestamp)?;
    *engine.session_mut() = updated;
    Ok(report)
}
