use super::{CommandSpec, always, bad, position_param, str_param, track_param, valid_declared_tempo};
use crate::{Engine, Result, cmd, io::sliced_loop};
use serde_json::{Value, json};
use soundcraft_model::FadeShape;
use std::path::Path;

const WAVE: &str = "file.import_wave_slices";
#[cfg(not(target_arch = "wasm32"))]
const REX: &str = "file.import_rex";

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "file.import_wave_slices",
            "Sliced WAVE Loop…",
            ["File", "Import"],
            None,
            "{path, at?: position, track?: audio track, source_bpm?: 5..1000, fade_ms?: 0..1000, fade_shape?: linear|equal_power|s_curve|exponential|logarithmic}",
            always,
            |e, p| import(e, p, WAVE)
        ),
        #[cfg(not(target_arch = "wasm32"))]
        cmd!(
            "file.import_rex",
            "Sliced REX Loop…",
            ["File", "Import"],
            None,
            "{path, at?: position, track?: audio track, source_bpm?: 5..1000, fade_ms?: 0..1000, fade_shape?: linear|equal_power|s_curve|exponential|logarithmic}",
            always,
            |e, p| import(e, p, REX)
        ),
    ]
}

fn import(engine: &mut Engine, p: &Value, id: &str) -> Result<Value> {
    if engine.transport.recording {
        return Err(bad(id, "Stop recording before importing a sliced loop"));
    }
    let path = str_param(p, "path").filter(|path| !path.trim().is_empty()).ok_or_else(|| bad(id, "Choose a sliced loop"))?;
    let at = position_param(engine, id, p, "at")?.unwrap_or(engine.session().edit.selection.start);
    let track = track_param(engine, id, p, "track")?;
    let source_bpm = p
        .get("source_bpm")
        .map(|value| value.as_f64().filter(|bpm| valid_declared_tempo(*bpm)).ok_or_else(|| bad(id, "Source tempo must be 5 to 1000 BPM")))
        .transpose()?;
    let fade_ms = p.get("fade_ms").map_or(Ok(0.), |value| {
        value.as_f64().filter(|ms| (0. ..=sliced_loop::MAX_FADE_MS).contains(ms)).ok_or_else(|| bad(id, "Slice fades must be 0 to 1000 ms"))
    })?;
    let shape = p.get("fade_shape").map_or(Ok(FadeShape::default()), |value| {
        value.as_str().and_then(FadeShape::from_id).ok_or_else(|| bad(id, "Choose a supported slice fade shape"))
    })?;
    let options = sliced_loop::Options { at, track, source_bpm, fade_ms, shape };
    #[cfg(not(target_arch = "wasm32"))]
    if id == REX {
        return Ok(json!(sliced_loop::import_rex(engine.session_mut(), Path::new(path), options)?));
    }
    let report = sliced_loop::import(engine.session_mut(), Path::new(path), options)?;
    Ok(json!(report))
}
