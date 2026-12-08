use crate::cmd::{CommandSpec, always, bad, track_param};
use crate::{Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_model::{ChannelFormat, Route, TrackKind, renderer_returns as returns};

pub(super) fn specs() -> [CommandSpec; 4] {
    [
        cmd!(query "setup.renderer_returns", "List Renderer Return Feeds", [], None, "{}", always, list),
        cmd!(
            "setup.renderer_return",
            "Set Renderer Return Feed",
            [],
            None,
            "{id?: existing feed, name, format, first_channel: 1..256}",
            always,
            configure
        ),
        cmd!("setup.renderer_return_online", "Enable Renderer Return Feed", [], None, "{id, online: bool}", always, online),
        cmd!("mix.renderer_return_input", "Assign Renderer Return Input", [], None, "{track, id: feed number or null for no input}", always, assign),
    ]
}

fn list(engine: &mut Engine, _: &Value) -> Result<Value> {
    let feeds = returns::feeds(&engine.session().edit).map(report).collect::<Vec<_>>();
    Ok(json!({"feeds":feeds}))
}

fn report(feed: returns::Feed<'_>) -> Value {
    json!({"id":feed.id,"name":feed.name,"format":feed.format.label(),"first_channel":feed.first + 1,"channels":feed.format.channels(),"online":feed.online})
}

fn required_id(value: Option<&Value>, command: &str) -> Result<u16> {
    value
        .and_then(Value::as_u64)
        .and_then(|id| u16::try_from(id).ok())
        .filter(|id| (1..=returns::MAX_FEEDS).contains(id))
        .ok_or_else(|| bad(command, "Choose a renderer return feed."))
}

fn require_stopped_capture(engine: &Engine, command: &str) -> Result<()> {
    if engine.transport.recording {
        return Err(bad(command, "Stop recording before changing renderer return feeds."));
    }
    Ok(())
}

fn configure(engine: &mut Engine, params: &Value) -> Result<Value> {
    const ID: &str = "setup.renderer_return";
    require_stopped_capture(engine, ID)?;
    let current = returns::feeds(&engine.session().edit).collect::<Vec<_>>();
    let (id, online) = if params.get("id").is_some() {
        let id = required_id(params.get("id"), ID)?;
        let feed = current.iter().find(|feed| feed.id == id).ok_or_else(|| bad(ID, "The renderer return feed is missing."))?;
        (id, feed.online)
    } else {
        let id = (1..=returns::MAX_FEEDS)
            .find(|id| !current.iter().any(|feed| feed.id == *id))
            .ok_or_else(|| bad(ID, "The renderer return feed limit has been reached."))?;
        (id, true)
    };
    let name = params.get("name").and_then(Value::as_str).ok_or_else(|| bad(ID, "Enter a unique renderer return name."))?.trim();
    let format = params
        .get("format")
        .and_then(Value::as_str)
        .and_then(ChannelFormat::from_id)
        .ok_or_else(|| bad(ID, "Choose the renderer return channel format."))?;
    let first = params
        .get("first_channel")
        .and_then(Value::as_u64)
        .and_then(|first| first.checked_sub(1))
        .and_then(|first| u16::try_from(first).ok())
        .ok_or_else(|| bad(ID, "Choose the first device input channel."))?;
    let feed = returns::Feed { id, name, format, first, online };
    if !feed.valid() {
        return Err(bad(ID, "The renderer return name, format, or channel range is invalid."));
    }
    if current.iter().any(|other| other.id != id && other.name.eq_ignore_ascii_case(name)) {
        return Err(bad(ID, "Enter a unique renderer return name."));
    }
    if engine.session().tracks.iter().any(|track| returns::id(&track.mixer.input) == Some(id) && track.format != format) {
        return Err(bad(ID, "Reassign tracks before changing the return format."));
    }
    let result = report(feed);
    returns::store(&mut engine.session_mut().edit, feed);
    Ok(result)
}

fn online(engine: &mut Engine, params: &Value) -> Result<Value> {
    const ID: &str = "setup.renderer_return_online";
    require_stopped_capture(engine, ID)?;
    let id = required_id(params.get("id"), ID)?;
    let feed = returns::feeds(&engine.session().edit).find(|feed| feed.id == id).ok_or_else(|| bad(ID, "The renderer return feed is missing."))?;
    let name = feed.name.to_owned();
    let online = params.get("online").and_then(Value::as_bool).ok_or_else(|| bad(ID, "Specify whether the renderer return is online."))?;
    let feed = returns::Feed { id: feed.id, first: feed.first, format: feed.format, name: &name, online };
    let result = report(feed);
    returns::store(&mut engine.session_mut().edit, feed);
    Ok(result)
}

fn assign(engine: &mut Engine, params: &Value) -> Result<Value> {
    const ID: &str = "mix.renderer_return_input";
    require_stopped_capture(engine, ID)?;
    let id = track_param(engine, ID, params, "track")?.ok_or_else(|| bad(ID, "Select one audio track."))?;
    let session = engine.session();
    let track = session.track(id).filter(|track| track.kind == TrackKind::Audio).ok_or_else(|| bad(ID, "Select one audio track."))?;
    let (route, chosen) = match params.get("id") {
        Some(Value::Null) if returns::is_return(&track.mixer.input) => (Route::None, None),
        Some(Value::Null) => return Ok(json!({"track":id,"id":null})),
        value => {
            let feed_id = required_id(value, ID)?;
            let feed =
                returns::feeds(&session.edit).find(|feed| feed.id == feed_id).ok_or_else(|| bad(ID, "The renderer return feed is missing."))?;
            if feed.format != track.format {
                return Err(bad(ID, "The track and renderer return must have the same channel format."));
            }
            (returns::route(feed_id), Some(feed_id))
        }
    };
    let session = engine.session_mut();
    session.edit.set_flag(&soundcraft_model::inactive_input_flag(id), false);
    let track = session.track_mut(id).ok_or_else(|| bad(ID, "Select one audio track."))?;
    track.mixer.input = route;
    track.mixer.input_monitor = chosen.is_some();
    Ok(json!({"track":id,"id":chosen}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renderer_return_profiles_keep_identity_and_exact_format_on_reopen() {
        let mut engine = Engine::default();
        let saved = engine.execute("setup.renderer_return", &json!({"name":"Room.5|Return","format":"5.1","first_channel":5})).unwrap();
        let id = saved["id"].as_u64().unwrap();
        let surround = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Surround51, Some("Print"));
        let same_width = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Surround60, Some("Wrong"));
        assert!(engine.execute("mix.renderer_return_input", &json!({"track":same_width,"id":id})).is_err());
        assert!(engine.execute("setup.renderer_return", &json!({"name":"Overflow","format":"5.1","first_channel":254})).is_err());
        engine.execute("mix.renderer_return_input", &json!({"track":surround,"id":id})).unwrap();
        engine.session_mut().track_mut(surround).unwrap().mixer.record_arm = true;
        let fixture = crate::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Renderer-Return-Plan").unwrap();
        let plan = crate::io::plan_takes(&engine, &fixture, 10).unwrap();
        assert_eq!((plan[0].0, plan[0].1.as_slice()), (surround, &[4, 5, 6, 7, 8, 9][..]));
        assert!(crate::io::plan_takes(&engine, &fixture, 9).is_err());
        engine.execute("setup.renderer_return_online", &json!({"id":id,"online":false})).unwrap();
        assert!(crate::io::plan_takes(&engine, &fixture, 10).is_err());
        let text = engine.session().to_json().unwrap();
        let mut reopened = Engine::new(soundcraft_model::Session::from_json(&text).unwrap());
        let route = &reopened.session().track(surround).unwrap().mixer.input;
        let feed = returns::selected(reopened.session(), route).unwrap();
        assert_eq!(feed.name, "Room.5|Return");
        assert!(!feed.online);
        assert!(returns::live(reopened.session(), reopened.session().track(surround).unwrap()).is_none());
        reopened.execute("setup.renderer_return_online", &json!({"id":id,"online":true})).unwrap();
        // Session open clears record arm, independently of the saved feed assignment.
        reopened.session_mut().track_mut(surround).unwrap().mixer.record_arm = true;
        assert_eq!(crate::io::plan_takes(&reopened, &fixture, 10).unwrap()[0].1, plan[0].1);
        std::fs::remove_dir_all(fixture).unwrap();
    }
}
