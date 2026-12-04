use super::{CommandSpec, Engine, Result, Value, always, bad, cmd, json, str_param, tracks_required};
use soundcraft_model::{Session, delivery_groups};

const ID: &str = "mix.delivery_group";

pub(super) fn specs() -> [CommandSpec; 2] {
    [
        cmd!(query "mix.delivery_groups", "List Delivery Groups", [], None, "{}", always, |engine, _| Ok(report(engine.session()))),
        cmd!(
            "mix.delivery_group",
            "Edit Delivery Group",
            [],
            None,
            "{action: create|rename|remove|assign, name?, group?: id|null, tracks?}",
            always,
            edit
        ),
    ]
}

fn report(session: &Session) -> Value {
    let rows = delivery_groups::groups(&session.edit)
        .into_iter()
        .map(|group| {
            let members = session
                .tracks
                .iter()
                .filter(|track| delivery_groups::membership(&session.edit, track.id) == Some(group.id))
                .map(|track| track.id)
                .collect::<Vec<_>>();
            json!({"id":group.id,"name":group.name,"tracks":members})
        })
        .collect::<Vec<_>>();
    json!(rows)
}

fn existing(session: &Session, params: &Value) -> Result<u16> {
    params["group"]
        .as_u64()
        .and_then(|id| u16::try_from(id).ok())
        .filter(|id| delivery_groups::groups(&session.edit).iter().any(|group| group.id == *id))
        .ok_or_else(|| bad(ID, "choose an existing delivery group"))
}

fn edit(engine: &mut Engine, params: &Value) -> Result<Value> {
    let session = engine.session();
    match str_param(params, "action") {
        Some(action @ ("create" | "rename")) => {
            let name = str_param(params, "name")
                .map(str::trim)
                .filter(|name| !name.is_empty() && name.chars().count() <= 80 && !name.chars().any(char::is_control))
                .ok_or_else(|| bad(ID, "enter a delivery group name of up to 80 characters"))?;
            let id = if action == "rename" {
                existing(session, params)?
            } else {
                delivery_groups::next_id(&session.edit).ok_or_else(|| bad(ID, "there are no unused delivery group IDs"))?
            };
            if delivery_groups::groups(&session.edit).iter().any(|group| group.id != id && group.name.eq_ignore_ascii_case(name)) {
                return Err(bad(ID, "that delivery group name already exists"));
            }
            delivery_groups::store(&mut engine.session_mut().edit, id, name);
            Ok(json!({"id":id,"name":name}))
        }
        Some("remove") => {
            let id = existing(session, params)?;
            delivery_groups::remove(&mut engine.session_mut().edit, id);
            Ok(json!({"removed":id}))
        }
        Some("assign") => {
            let group = if params.get("group").is_some_and(Value::is_null) { None } else { Some(existing(session, params)?) };
            let tracks = tracks_required(engine, ID, params)?;
            if tracks.iter().any(|id| !session.track(*id).is_some_and(|track| delivery_groups::supports(track.kind))) {
                return Err(bad(ID, "only audio-path tracks can belong to delivery groups"));
            }
            let edit = &mut engine.session_mut().edit;
            for track in &tracks {
                delivery_groups::assign(edit, *track, group);
            }
            Ok(json!({"group":group,"tracks":tracks}))
        }
        _ => Err(bad(ID, "choose create, rename, remove or assign")),
    }
}
