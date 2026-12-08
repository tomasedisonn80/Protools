use super::{CommandSpec, always, bad, has_selection, position_param, range_param, str_param, tracks_required};
use crate::{Engine, Result, cmd};
use serde_json::Value;
use std::path::Path;

const IMPORT: &str = "file.import_adm";
const PREVIEW: &str = "file.preview_adm";
const MOTION: &str = "file.apply_adm_motion";
const EXPORT: &str = "file.export_adm";
const PRESENTATIONS: &str = "file.export_adm_presentations";
const BUNDLE: &str = "file.export_adm_bundle";

pub(super) fn specs() -> [CommandSpec; 9] {
    [
        cmd!(query "file.preview_adm", "Inspect ADM Master", [], None,
        "{path} — list ADM timing, beds, objects, physical channel assignments and optional program metadata", always, |_, params| {
            let path = str_param(params, "path").ok_or_else(|| bad(PREVIEW, "`path` required"))?;
            crate::adm::preview(Path::new(path))
        }),
        cmd!(
            "file.import_adm",
            "ADM Master…",
            ["File", "Import"],
            None,
            "{path, at?: position, use_timestamp?: false, link_media?: false, programme?: APR_…} — import editable beds and objects",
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
        cmd!(
            "file.program_downmix",
            "Program Stereo Downmix",
            [],
            None,
            "{path: version 1 JSON} or {clear: true} — import or clear the stereo delivery matrix",
            always,
            program_downmix
        ),
        cmd!(query "file.program_downmix_info", "Inspect Program Stereo Downmix", [], None,
        "{} — read the configured stereo delivery matrix", always, |engine, _| {
            Ok(serde_json::json!({"profile":crate::adm::ProgramDownmix::in_session(&engine.session().edit)?}))
        }),
        cmd!(noundo "file.render_adm_group", "Render Delivery Group", [], None,
            "{group: id, path, format?: stereo|5.1|7.1.4, start?, end?} — aligned speaker delivery for the selected group", always, render_group),
        cmd!(noundo "file.export_adm", "Selected Tracks as ADM Master…", ["File", "Export"], None,
            "{path, tracks?, start?, end?, program_metadata?: {source: defaults|current_renderer|previous_master, path?}} — BW64 PCM and editable position metadata", has_selection, export),
        cmd!(noundo "file.export_adm_presentations", "Export ADM Language Programmes", [], None,
            "{path, start, end, bed: audio track id, dialogue: [{track: mono audio object id, language: ISO code, name?}]} — one shared bed and a dialogue track for each programme",
            always, export_presentations),
        cmd!(noundo "file.export_adm_bundle", "ADM Master and Re-renders…", ["File", "Export"], None,
            "{path, tracks?, start?, end?, renders?: [stereo, 5.1], program_metadata?: {source: defaults|current_renderer|previous_master, path?}} — write the shared master and speaker versions", has_selection,
            |engine, params| export_with_renders(engine, params, BUNDLE)),
    ]
}

fn program_downmix(engine: &mut Engine, params: &Value) -> Result<Value> {
    use crate::adm::ProgramDownmix;
    const ID: &str = "file.program_downmix";
    match (params.get("path"), params.get("clear")) {
        (Some(path), None) => {
            let path = path.as_str().filter(|path| !path.trim().is_empty()).ok_or_else(|| bad(ID, "choose a configuration file"))?;
            let profile = ProgramDownmix::read_file(Path::new(path))?;
            ProgramDownmix::set(&mut engine.session_mut().edit, Some(&profile))?;
        }
        (None, Some(clear)) if clear.as_bool() == Some(true) => ProgramDownmix::set(&mut engine.session_mut().edit, None)?,
        _ => return Err(bad(ID, "pass a configuration path or clear: true")),
    }
    Ok(serde_json::json!({"profile":ProgramDownmix::in_session(&engine.session().edit)?}))
}

fn stopped(engine: &Engine) -> std::result::Result<(), String> {
    if engine.transport.playing || engine.transport.recording { Err("Stop playback and recording before importing ADM".into()) } else { Ok(()) }
}

fn import(engine: &mut Engine, params: &Value) -> Result<Value> {
    let (path, at, use_timestamp) = args(engine, params, IMPORT)?;
    let link_media =
        params.get("link_media").map_or(Ok(false), |value| value.as_bool().ok_or_else(|| bad(IMPORT, "`link_media` must be a boolean")))?;
    let programme = params
        .get("programme")
        .map(|value| value.as_str().filter(|id| !id.trim().is_empty()).ok_or_else(|| bad(IMPORT, "choose a valid ADM programme ID")))
        .transpose()?;
    let (updated, report) = crate::adm::import(engine.session(), Path::new(path), at, use_timestamp, link_media, programme)?;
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

fn export_presentations(engine: &mut Engine, params: &Value) -> Result<Value> {
    let path = str_param(params, "path").filter(|path| !path.trim().is_empty()).ok_or_else(|| bad(PRESENTATIONS, "`path` required"))?;
    let range = range_param(engine, PRESENTATIONS, params)?;
    let path = Path::new(path);
    let file = if path.extension().is_none() { path.with_extension("wav") } else { path.to_path_buf() };
    if !file.extension().and_then(std::ffi::OsStr::to_str).is_some_and(|ext| ext.eq_ignore_ascii_case("wav") || ext.eq_ignore_ascii_case("bw64")) {
        return Err(bad(PRESENTATIONS, "Use a .wav or .bw64 path for the ADM master"));
    }
    let plan: crate::adm::AudioPresentationPlan = serde_json::from_value(serde_json::json!({
        "bed": params["bed"], "dialogue": params["dialogue"],
    }))
    .map_err(|error| bad(PRESENTATIONS, error.to_string()))?;
    crate::adm::export_presentations(engine.session(), &file, range, &plan)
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
    let program = params
        .get("program_metadata")
        .map(|value| {
            let source: crate::adm::ProgramMetadataSource = serde_json::from_value(value.clone()).map_err(|error| bad(command, error.to_string()))?;
            source.resolve(engine.session(), &file, &formats)
        })
        .transpose()?;
    crate::adm::export_master(engine.session(), &file, &tracks, range, &formats, program)
}

fn render_group(engine: &mut Engine, params: &Value) -> Result<Value> {
    use soundcraft_model::ChannelFormat;
    const ID: &str = "file.render_adm_group";
    let group = params["group"].as_u64().and_then(|id| u16::try_from(id).ok()).ok_or_else(|| bad(ID, "choose a delivery group"))?;
    let format = match str_param(params, "format").unwrap_or("5.1") {
        "stereo" => ChannelFormat::Stereo,
        "5.1" => ChannelFormat::Surround51,
        "7.1.4" => ChannelFormat::Atmos714,
        _ => return Err(bad(ID, "choose stereo, 5.1, or 7.1.4")),
    };
    let range = range_param(engine, ID, params)?;
    let path = str_param(params, "path").map(Path::new).ok_or_else(|| bad(ID, "choose a destination WAV"))?;
    let path = if path.extension().is_none() { path.with_extension("wav") } else { path.to_path_buf() };
    if !path.extension().and_then(std::ffi::OsStr::to_str).is_some_and(|ext| ext.eq_ignore_ascii_case("wav")) {
        return Err(bad(ID, "the output file must use the .wav extension"));
    }
    crate::adm::render_group(engine.session(), &path, group, range, format)
}
