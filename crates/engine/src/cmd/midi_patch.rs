//! Store imported patch names independently of the selected bank and program on each MIDI track.
mod document;

use super::{CommandSpec, always, bad, str_param, track_param};
use crate::{Engine, Result, cmd, io};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use soundcraft_model::{Session, TrackId};
use std::path::Path;

const IMPORT: &str = "setup.import_midi_patch_names";
const TRACK: &str = "track.midi_patch_names";
const DEFINITION: &str = "midi.patch.definition=";
const MAX_DEFINITIONS: usize = 16;
const MAX_SAVED_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Definition {
    pub id: String,
    pub manufacturer: String,
    pub model: String,
    pub banks: Vec<NamedBank>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct NamedBank {
    pub name: String,
    pub address: [u8; 2],
    pub patches: Vec<NamedPatch>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct NamedPatch {
    pub name: String,
    pub program: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub definition: String,
    pub bank: [u8; 2],
    pub program: u8,
}

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "setup.import_midi_patch_names",
            "Import MIDI Patch Names...",
            ["Setup", "MIDI"],
            None,
            "{path} — read a MIDINameDocument",
            always,
            import
        ),
        cmd!(
            "track.midi_program_output",
            "MIDI Program Output...",
            ["Track"],
            None,
            "{track?, output?: {destination, channel:1..16, bank:[msb,lsb], program}|null}",
            always,
            output
        ),
        cmd!(query "setup.midi_patch_definitions", "MIDI Patch Definitions", [], None, "{}", always, |e, _| {
            Ok(json!({ "definitions": midi_patch_definitions(e.session()) }))
        }),
        cmd!(
            "track.midi_patch_names",
            "MIDI Patch Names...",
            ["Track"],
            None,
            "{track?, patch?: {definition, bank:[msb,lsb], program}|null}",
            always,
            track
        ),
    ]
}

pub fn midi_patch_definitions(session: &Session) -> Vec<Definition> {
    session
        .edit
        .flags
        .range::<str, _>((std::ops::Bound::Included(DEFINITION), std::ops::Bound::Unbounded))
        .map_while(|key| key.strip_prefix(DEFINITION))
        .take(MAX_DEFINITIONS)
        .filter(|record| record.len() <= MAX_SAVED_BYTES)
        .filter_map(|record| serde_json::from_str(record).ok())
        .collect()
}

fn selection_key(track: TrackId) -> String {
    format!("midi.patch.track.{}=", track.0)
}

pub fn midi_patch_selection(session: &Session, track: TrackId) -> Option<Selection> {
    let prefix = selection_key(track);
    let record = session.edit.flags.range(prefix.clone()..).next()?.strip_prefix(&prefix)?;
    serde_json::from_str(record).ok()
}

fn import(engine: &mut Engine, params: &Value) -> Result<Value> {
    let path = str_param(params, "path").filter(|path| !path.is_empty()).ok_or_else(|| bad(IMPORT, "`path` is required"))?;
    let bytes =
        if cfg!(target_arch = "wasm32") { io::read_file(path)? } else { io::read_interchange_file(Path::new(path), document::MAX_BYTES as u64)? };
    let definition = document::read(&bytes).map_err(|error| bad(IMPORT, error))?;
    let old = midi_patch_definitions(engine.session());
    let mut updated = Vec::with_capacity(old.len() + 1);
    updated.extend(old.into_iter().filter(|item| item.id != definition.id));
    if updated.len() >= MAX_DEFINITIONS {
        return Err(bad(IMPORT, "a session can hold up to 16 MIDI device definitions"));
    }
    updated.push(definition.clone());
    let records = updated.iter().map(serialize_definition).collect::<Result<Vec<_>>>()?;
    let flags = &mut engine.session_mut().edit.flags;
    flags.retain(|value| !value.starts_with(DEFINITION));
    flags.extend(records);
    Ok(json!({ "definition": definition }))
}

fn serialize_definition(definition: &Definition) -> Result<String> {
    let encoded = serde_json::to_string(definition).map_err(|error| bad(IMPORT, error.to_string()))?;
    if encoded.len() > MAX_SAVED_BYTES {
        return Err(bad(IMPORT, "the MIDI device definition exceeds the session storage limit"));
    }
    Ok(format!("{DEFINITION}{encoded}"))
}

pub fn midi_patch_track(engine: &Engine) -> Option<TrackId> {
    engine
        .header_tracks()
        .iter()
        .chain(&engine.session().edit.selected_tracks)
        .copied()
        .find(|&track| engine.session().track(track).is_some_and(|track| track.kind.is_midi()))
}

fn midi_track(engine: &Engine, command: &str, params: &Value) -> Result<TrackId> {
    let id =
        track_param(engine, command, params, "track")?.or_else(|| midi_patch_track(engine)).ok_or_else(|| bad(command, "choose a MIDI track"))?;
    if !engine.session().track(id).is_some_and(|track| track.kind.is_midi()) {
        return Err(bad(command, "choose a MIDI or instrument track"));
    }
    Ok(id)
}

fn track(engine: &mut Engine, params: &Value) -> Result<Value> {
    let id = midi_track(engine, TRACK, params)?;
    let Some(value) = params.get("patch") else {
        return Ok(json!({ "patch": midi_patch_selection(engine.session(), id) }));
    };
    let selected: Option<Selection> = serde_json::from_value(value.clone()).map_err(|error| bad(TRACK, error.to_string()))?;
    if let Some(selection) = &selected
        && !midi_patch_definitions(engine.session()).iter().any(|definition| has_patch(definition, selection))
    {
        return Err(bad(TRACK, "the selected device, bank or program is unavailable"));
    }
    let record = selected.as_ref().map(serde_json::to_string).transpose().map_err(|error| bad(TRACK, error.to_string()))?;
    let prefix = selection_key(id);
    let flags = &mut engine.session_mut().edit.flags;
    flags.retain(|value| !value.starts_with(&prefix));
    if let Some(record) = record {
        flags.insert(prefix + &record);
    }
    Ok(json!({ "patch": selected }))
}

fn has_patch(definition: &Definition, selection: &Selection) -> bool {
    definition.id == selection.definition
        && definition.banks.iter().any(|bank| bank.address == selection.bank && bank.patches.iter().any(|patch| patch.program == selection.program))
}

const OUTPUT: &str = "track.midi_program_output";

fn output(engine: &mut Engine, params: &Value) -> Result<Value> {
    let id = midi_track(engine, OUTPUT, params)?;
    let Some(value) = params.get("output") else {
        return Ok(json!({ "output": soundcraft_model::midi_program_output(engine.session(), id) }));
    };
    if engine.transport.recording {
        return Err(bad(OUTPUT, "stop recording before changing MIDI program output"));
    }
    let output: Option<soundcraft_model::MidiProgramOutput> =
        serde_json::from_value(value.clone()).map_err(|error| bad(OUTPUT, error.to_string()))?;
    if !soundcraft_model::set_midi_program_output(engine.session_mut(), id, output.as_ref()) {
        return Err(bad(OUTPUT, "choose a MIDI destination, channel 1–16 and bank and program values from 0 to 127"));
    }
    Ok(json!({ "output": output }))
}
