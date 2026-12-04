use super::{deck_device, require_online_serial};
use crate::cmd::{bad, more_util, track_param, tracks_required};
use crate::deck::{DeckChannelProfiles, SELECTED};
use crate::{Engine, Result};
use serde_json::{Value, json};

const SETUP: &str = "setup.deck_channel_profile";
const ARM: &str = "transport.deck_arm";

pub(super) fn configure(engine: &mut Engine, params: &Value) -> Result<Value> {
    let profiles = DeckChannelProfiles::from_session(engine.session());
    if let Some(select) = params.get("select") {
        if params.get("name").is_some() || params.get("track").is_some() || params.get("channel").is_some() {
            return Err(bad(SETUP, "select a profile separately from changing a mapping"));
        }
        let selected = match select {
            Value::Null => None,
            Value::String(name) if profiles.profiles.contains_key(name) => Some(name.as_str()),
            _ => return Err(bad(SETUP, "select the name of a configured deck profile")),
        };
        more_util::set_text(&mut engine.session_mut().edit, SELECTED, selected);
    } else if params.get("name").is_some() || params.get("track").is_some() || params.get("channel").is_some() {
        map_channel(engine, params, &profiles)?;
    } else {
        return Ok(json!(profiles));
    }
    Ok(json!(DeckChannelProfiles::from_session(engine.session())))
}

fn map_channel(engine: &mut Engine, params: &Value, profiles: &DeckChannelProfiles) -> Result<()> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty() && name.chars().count() <= 200 && !name.chars().any(char::is_control))
        .ok_or_else(|| bad(SETUP, "enter a profile name"))?;
    let track = track_param(engine, SETUP, params, "track")?
        .filter(|id| engine.session().track(*id).is_some_and(|track| track.kind.has_playlist()))
        .ok_or_else(|| bad(SETUP, "select a track with a playlist"))?;
    let key = DeckChannelProfiles::key(name, track);
    let channel = params.get("channel").ok_or_else(|| bad(SETUP, "choose a deck channel or null to remove the mapping"))?;
    if channel.is_null() {
        if engine.session().edit.values.contains_key(&key) {
            let edit = &mut engine.session_mut().edit;
            edit.values.remove(&key);
            if profiles.selected.as_deref() == Some(name) && profiles.profiles.get(name).is_some_and(|map| map.len() == 1) {
                more_util::set_text(edit, SELECTED, None);
            }
        }
        return Ok(());
    }
    let channel =
        channel.as_u64().filter(|channel| (1..=64).contains(channel)).ok_or_else(|| bad(SETUP, "select a deck channel from 1 to 64"))? as u8;
    if profiles.profiles.get(name).is_some_and(|map| map.iter().any(|(&id, &other)| id != track && other == channel)) {
        return Err(bad(SETUP, "that deck channel is already mapped in this profile"));
    }
    if engine.session().edit.values.get(&key).copied() != Some(f64::from(channel)) {
        engine.session_mut().edit.values.insert(key, f64::from(channel));
    }
    Ok(())
}

pub(super) fn arm(engine: &mut Engine, params: &Value) -> Result<Value> {
    require_online_serial(engine, ARM)?;
    let device = deck_device(ARM, params)?;
    let armed = params.get("value").and_then(Value::as_bool).ok_or_else(|| bad(ARM, "choose arm or disarm explicitly"))?;
    if params.get("tracks").is_some_and(|tracks| !tracks.is_array() || params.get("track").is_some()) {
        return Err(bad(ARM, "pass a track or an array of tracks"));
    }
    let profiles = DeckChannelProfiles::from_session(engine.session());
    let map =
        profiles.selected.as_ref().and_then(|name| profiles.profiles.get(name)).ok_or_else(|| bad(ARM, "select a deck channel profile first"))?;
    let mut channels = tracks_required(engine, ARM, params)?
        .iter()
        .map(|track| map.get(track).copied().ok_or_else(|| bad(ARM, format!("track {} has no deck channel in the selected profile", track.0))))
        .collect::<Result<Vec<_>>>()?;
    channels.sort_unstable();
    let mask = channels.iter().fold(0u64, |mask, &channel| mask | (1u64 << (channel - 1)));
    engine.deck.arm(device.to_owned(), mask, channels.clone(), armed)?;
    Ok(json!({"state":"arm_pending","armed":armed,"channels":channels}))
}
