use super::{INSERT_SLOTS, track_slot};
use crate::cmd::bad;
use crate::{Clipboard, Engine, Result};
use serde_json::{Value, json};

const COPY: &str = "mix.insert_settings_copy";
const PASTE: &str = "mix.insert_settings_paste";

pub(super) fn copy(e: &mut Engine, p: &Value) -> Result<Value> {
    let (track, slot) = track_slot(e, p, COPY, INSERT_SLOTS)?;
    let snapshot = e.session().track(track).and_then(|track| track.mixer.inserts[slot].as_ref()).ok_or_else(|| bad(COPY, "empty insert slot"))?;
    let plugin = snapshot.plugin.clone();
    e.clipboard = Clipboard { plugin_settings: Some(snapshot.clone()), ..Default::default() };
    Ok(json!({"plugin": plugin}))
}

pub(super) fn paste(e: &mut Engine, p: &Value) -> Result<Value> {
    let (track, slot) = track_slot(e, p, PASTE, INSERT_SLOTS)?;
    let snapshot = e.clipboard.plugin_settings.as_ref().ok_or_else(|| bad(PASTE, "copy plug-in settings first"))?;
    let insert = e.session().track(track).and_then(|track| track.mixer.inserts[slot].as_ref()).ok_or_else(|| bad(PASTE, "empty insert slot"))?;
    if insert.plugin != snapshot.plugin {
        return Err(bad(PASTE, "the destination must use the same plug-in"));
    }
    let output = json!({"plugin": snapshot.plugin});
    if insert.params != snapshot.params || insert.preset != snapshot.preset || insert.state != snapshot.state {
        let (params, preset, state) = (snapshot.params.clone(), snapshot.preset.clone(), snapshot.state.clone());
        let insert =
            e.session_mut().track_mut(track).and_then(|track| track.mixer.inserts[slot].as_mut()).ok_or_else(|| bad(PASTE, "empty insert slot"))?;
        insert.params = params;
        insert.preset = preset;
        insert.state = state;
    }
    Ok(output)
}
