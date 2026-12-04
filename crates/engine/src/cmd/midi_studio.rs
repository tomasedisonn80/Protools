//! Saved MIDI input profiles. Tracks keep a resolved hardware route for real-time processing.
pub(super) mod transfer;

use super::more_util::{set_text, text};
use super::{bad, str_param, track_param};
use crate::{Engine, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use soundcraft_model::{MAX_NAME_CHARS, MidiInput, Route, Session, TrackId};

const PROFILES: &str = "midi.studio.profiles";
const DEVICES: &str = "midi.studio.devices";
const STUDIO: &str = "setup.midi_studio";
const SAVE: &str = "setup.midi_studio_save_profile";
const REMOVE: &str = "setup.midi_studio_remove_profile";
const BIND: &str = "track.midi_studio_input";
const MAX_PROFILES: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MidiStudioProfile {
    pub alias: String,
    pub port: String,
    /// Channel 1 through 16, or all channels.
    pub channel: Option<u8>,
}

impl MidiStudioProfile {
    fn route(&self) -> Route {
        MidiInput { device: Some(&self.port), channel: self.channel.map(|channel| channel - 1) }.route()
    }
}

fn name(value: &str) -> bool {
    !value.trim().is_empty() && value.chars().count() <= MAX_NAME_CHARS && !value.chars().any(char::is_control)
}

pub(super) fn validate_profiles(command: &str, profiles: &[MidiStudioProfile]) -> Result<()> {
    let mut names = std::collections::BTreeSet::new();
    if profiles.len() > MAX_PROFILES {
        return Err(bad(command, "a MIDI studio can hold up to 64 profiles"));
    }
    for profile in profiles {
        if !name(&profile.alias) || profile.alias.trim() != profile.alias || !name(&profile.port) || profile.port == "*" {
            return Err(bad(command, "enter a profile name and a specific MIDI input port"));
        }
        if profile.channel.is_some_and(|channel| !(1..=16).contains(&channel)) {
            return Err(bad(command, "a MIDI input channel must be from 1 through 16 or all channels"));
        }
        if !names.insert(profile.alias.to_lowercase()) {
            return Err(bad(command, "choose distinct MIDI profile names"));
        }
    }
    Ok(())
}

pub fn midi_studio_profiles(session: &Session) -> Vec<MidiStudioProfile> {
    text(&session.edit, PROFILES)
        .and_then(|encoded| serde_json::from_str::<Vec<MidiStudioProfile>>(&encoded).ok())
        .filter(|profiles| validate_profiles(STUDIO, profiles).is_ok())
        .unwrap_or_default()
}

// Profiles and their aliases already have domain-specific limits. The generic text setting
// truncates at 200 characters, which would corrupt a serialized studio.
fn set_setting(session: &mut Session, key: &str, value: Option<&str>) {
    let prefix = format!("{key}=");
    session.edit.flags.retain(|flag| !flag.starts_with(&prefix));
    if let Some(value) = value {
        session.edit.flags.insert(format!("{prefix}{value}"));
    }
}

fn key(track: TrackId) -> String {
    format!("midi.studio.track_input.{}", track.0)
}

pub(super) fn forget_binding(session: &mut Session, track: TrackId) {
    set_setting(session, &key(track), None);
}

/// The linked alias, if its resolved route is still the track input.
pub fn midi_studio_input_alias(session: &Session, track: TrackId) -> Option<String> {
    let alias = text(&session.edit, &key(track))?;
    let input = &session.track(track)?.mixer.input;
    midi_studio_profiles(session).iter().any(|profile| profile.alias == alias && profile.route() == *input).then_some(alias)
}

fn remember(session: &mut Session, track: TrackId, profile: &MidiStudioProfile) {
    if let Some(track) = session.track_mut(track) {
        track.mixer.input = profile.route();
    }
    set_setting(session, &key(track), Some(&profile.alias));
}

fn store(session: &mut Session, command: &str, profiles: &[MidiStudioProfile]) -> Result<()> {
    validate_profiles(command, profiles)?;
    let encoded = serde_json::to_string(profiles).map_err(|error| bad(command, error.to_string()))?;
    set_setting(session, PROFILES, (!profiles.is_empty()).then_some(encoded.as_str()));
    Ok(())
}

pub(super) fn not_recording(engine: &Engine) -> std::result::Result<(), String> {
    if engine.transport.recording { Err("Stop recording before changing MIDI input profiles".into()) } else { Ok(()) }
}

pub(super) fn studio(engine: &mut Engine, params: &Value) -> Result<Value> {
    // Keep the old list API for projects and callers that only store device names.
    if let Some(devices) = params.get("devices").and_then(Value::as_array) {
        let names: Vec<_> = devices.iter().filter_map(Value::as_str).take(MAX_PROFILES).collect();
        set_text(&mut engine.session_mut().edit, DEVICES, Some(&names.join("|")));
    }
    let session = engine.session();
    let devices: Vec<_> = text(&session.edit, DEVICES).map(|text| text.split('|').map(str::to_owned).collect()).unwrap_or_default();
    Ok(json!({"devices": devices, "profiles": midi_studio_profiles(session)}))
}

pub(super) fn save_profile(engine: &mut Engine, params: &Value) -> Result<Value> {
    let profile = params.get("profile").ok_or_else(|| bad(SAVE, "`profile` is required"))?;
    let profile: MidiStudioProfile = serde_json::from_value(profile.clone()).map_err(|error| bad(SAVE, error.to_string()))?;
    let previous = str_param(params, "previous_alias").unwrap_or(&profile.alias).to_owned();
    let old = midi_studio_profiles(engine.session());
    let mut profiles = old.clone();
    if let Some(entry) = profiles.iter_mut().find(|entry| entry.alias == previous) {
        *entry = profile.clone();
    } else {
        profiles.push(profile.clone());
    }
    set_profiles(engine.session_mut(), SAVE, &old, &profiles, Some((&previous, &profile.alias)))?;
    Ok(json!(profile))
}

pub(super) fn remove_profile(engine: &mut Engine, params: &Value) -> Result<Value> {
    let alias = str_param(params, "alias").ok_or_else(|| bad(REMOVE, "`alias` is required"))?;
    let old = midi_studio_profiles(engine.session());
    let mut profiles = old.clone();
    profiles.retain(|entry| entry.alias != alias);
    if profiles.len() == old.len() {
        return Err(bad(REMOVE, "that MIDI profile is unavailable"));
    }
    set_profiles(engine.session_mut(), REMOVE, &old, &profiles, None)?;
    Ok(json!({"removed": alias}))
}

pub(super) fn set_profiles(
    session: &mut Session,
    command: &str,
    old: &[MidiStudioProfile],
    profiles: &[MidiStudioProfile],
    renamed: Option<(&str, &str)>,
) -> Result<()> {
    let bound: Vec<_> = session
        .tracks
        .iter()
        .filter_map(|track| {
            let alias = text(&session.edit, &key(track.id))?;
            old.iter().any(|record| record.alias == alias && record.route() == track.mixer.input).then_some((track.id, alias))
        })
        .collect();
    store(session, command, profiles)?;
    for (id, alias) in bound {
        let name = renamed.filter(|(old, _)| *old == alias).map_or(alias.as_str(), |(_, new)| new);
        match profiles.iter().find(|profile| profile.alias == name) {
            Some(profile) => remember(session, id, profile),
            None => forget_binding(session, id),
        }
    }
    Ok(())
}

pub(super) fn bind(engine: &mut Engine, params: &Value) -> Result<Value> {
    let id = track_param(engine, BIND, params, "track")?.ok_or_else(|| bad(BIND, "`track` is required"))?;
    if !engine.session().track(id).is_some_and(|track| track.kind.is_midi()) {
        return Err(bad(BIND, "choose a MIDI or instrument track"));
    }
    let alias = str_param(params, "alias").ok_or_else(|| bad(BIND, "`alias` is required"))?;
    let profile = midi_studio_profiles(engine.session())
        .into_iter()
        .find(|profile| profile.alias == alias)
        .ok_or_else(|| bad(BIND, "that MIDI profile is unavailable"))?;
    remember(engine.session_mut(), id, &profile);
    Ok(json!({"track": id, "profile": profile}))
}
