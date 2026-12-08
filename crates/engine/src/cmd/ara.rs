use super::{CommandSpec, always, bad, clip_id};
use crate::{Engine, Result, ara_clip, cmd};
use serde_json::{Value, json};

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        @spec false, true, false;
        "clip.ara_store",
        "Store Integrated Editor State",
        [],
        None,
        "{clip, archive: {plugin, source, factory_id, archive_id, data: base64}}",
        always,
        store
    )]
}

fn store(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "clip.ara_store";
    let clip = clip_id(p, ID)?;
    let archive = serde_json::from_value(p["archive"].clone()).map_err(|_| bad(ID, "The integrated editor archive is invalid"))?;
    ara_clip::store(e.session_mut(), clip, archive).map_err(|reason| bad(ID, reason))?;
    Ok(json!({"clip": clip}))
}
