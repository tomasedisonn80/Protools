//! Share portable I/O path definitions without exporting a project's tracks or hardware device.
use super::{CommandSpec, bad, str_param};
use crate::{Engine, Result, cmd, io};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use soundcraft_model::route_color::Path as RoutePath;
use soundcraft_model::{ChannelFormat, OutputPath, Session};
use std::collections::BTreeSet;
use std::path::Path;

mod session_map;
pub use session_map::{OutputAssignment, OutputAssignmentIssue, session_output_map};

const FORMAT: &str = "soundcraft-io-profile";
const VERSION: u8 = 1;
const MAX_BYTES: u64 = 128 * 1024;
const MAX_PATHS: usize = 128;
const EXPORT: &str = "setup.io_profile_export";
const IMPORT: &str = "setup.io_profile_import";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct IoProfile {
    format: String,
    version: u8,
    busses: Vec<BusPath>,
    outputs: Vec<PhysicalPath>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BusPath {
    name: String,
    format: ChannelFormat,
    color: Option<[u8; 3]>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PhysicalPath {
    name: String,
    first_channel: u16,
    format: ChannelFormat,
    color: Option<[u8; 3]>,
}

impl PhysicalPath {
    fn definition(&self) -> OutputPath {
        OutputPath { name: self.name.clone(), first_channel: self.first_channel, format: self.format }
    }
}

pub(super) fn specs() -> Vec<CommandSpec> {
    let mut commands = vec![
        cmd!(noundo "setup.io_profile_export", "Export I/O Profile...", ["Setup"], None, "{path}", desktop, export),
        cmd!("setup.io_profile_import", "Import I/O Profile...", ["Setup"], None, "{path}", desktop, import),
    ];
    commands.extend(session_map::specs());
    commands
}

fn desktop(_: &Engine) -> std::result::Result<(), String> {
    if cfg!(target_arch = "wasm32") { Err("I/O profiles require the desktop filesystem".into()) } else { Ok(()) }
}

impl IoProfile {
    fn capture(session: &Session) -> Self {
        let busses = session
            .busses
            .iter()
            .map(|bus| BusPath { name: bus.name.clone(), format: bus.format, color: RoutePath::Bus(bus.id).color(&session.edit) })
            .collect();
        let outputs = session
            .outputs
            .iter()
            .map(|output| PhysicalPath {
                name: output.name.clone(),
                first_channel: output.first_channel,
                format: output.format,
                color: RoutePath::Output(&output.name).color(&session.edit),
            })
            .collect();
        Self { format: FORMAT.into(), version: VERSION, busses, outputs }
    }

    fn validate(&self, command: &str) -> Result<()> {
        if self.format != FORMAT || self.version != VERSION {
            return Err(bad(command, "unsupported SoundCraft I/O profile format or version"));
        }
        for names in
            [self.busses.iter().map(|path| path.name.as_str()).collect::<Vec<_>>(), self.outputs.iter().map(|path| path.name.as_str()).collect()]
        {
            let mut used = BTreeSet::new();
            if names.len() > MAX_PATHS
                || names.iter().any(|name| {
                    name.is_empty()
                        || name.trim() != *name
                        || name.chars().count() > 128
                        || name.chars().any(char::is_control)
                        || !used.insert(name.to_lowercase())
                })
            {
                return Err(bad(command, "I/O paths need distinct names of up to 128 characters"));
            }
        }
        if self.outputs.iter().any(|path| usize::from(path.first_channel) + path.format.channels() > 1024) {
            return Err(bad(command, "I/O output channel assignments must fit channels 1 through 1024"));
        }
        Ok(())
    }

    pub(super) fn merge(&self, session: &mut Session, command: &str) -> Result<()> {
        for path in &self.busses {
            if session.bus_by_name(&path.name).is_some_and(|bus| bus.format != path.format) {
                return Err(bad(command, format!("bus '{}' already has a different channel format", path.name)));
            }
        }
        for path in &self.outputs {
            if session
                .outputs
                .iter()
                .find(|output| output.name.eq_ignore_ascii_case(&path.name))
                .is_some_and(|output| output.format != path.format || output.first_channel != path.first_channel)
            {
                return Err(bad(command, format!("output '{}' already has different hardware channels or format", path.name)));
            }
        }
        for path in &self.busses {
            let id = session.add_bus(&path.name, path.format);
            if path.color.is_some() {
                RoutePath::Bus(id).set(&mut session.edit, path.color);
            }
        }
        for path in &self.outputs {
            let output = match session.outputs.iter().find(|output| output.name.eq_ignore_ascii_case(&path.name)) {
                Some(output) => output.name.clone(),
                None => {
                    soundcraft_model::io_paths::set_output_active(&mut session.edit, &path.name, true);
                    session.outputs.push(path.definition());
                    path.name.clone()
                }
            };
            if path.color.is_some() {
                RoutePath::Output(&output).set(&mut session.edit, path.color);
            }
        }
        Ok(())
    }

    pub(super) fn create(&self, session: &mut Session, blank: bool, command: &str) -> Result<()> {
        if blank {
            if self.outputs.first().is_some_and(|path| !(2..=16).contains(&path.format.channels())) {
                return Err(bad(command, "the profile's main output must have 2 to 16 channels"));
            }
            for path in &session.outputs {
                soundcraft_model::io_paths::set_output_active(&mut session.edit, &path.name, true);
            }
            session.outputs.clear();
        }
        self.merge(session, command)
    }

    fn report(&self) -> Value {
        json!({"busses":self.busses.len(),"outputs":self.outputs.len()})
    }
}

pub(super) fn read(path: &Path, command: &str) -> Result<IoProfile> {
    let bytes = io::read_interchange_file(path, MAX_BYTES)?;
    let profile: IoProfile = serde_json::from_slice(&bytes).map_err(|error| bad(command, error.to_string()))?;
    profile.validate(command)?;
    Ok(profile)
}

fn export(engine: &mut Engine, params: &Value) -> Result<Value> {
    let path = str_param(params, "path").ok_or_else(|| bad(EXPORT, "choose an I/O profile file"))?;
    let profile = IoProfile::capture(engine.session());
    profile.validate(EXPORT)?;
    let bytes = serde_json::to_vec_pretty(&profile).map_err(|error| bad(EXPORT, error.to_string()))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(bad(EXPORT, "I/O profile exceeds the file size limit"));
    }
    io::write_new_session_file(Path::new(path), &bytes)?;
    Ok(profile.report())
}

fn import(engine: &mut Engine, params: &Value) -> Result<Value> {
    let path = str_param(params, "path").ok_or_else(|| bad(IMPORT, "choose an I/O profile file"))?;
    let profile = read(Path::new(path), IMPORT)?;
    let mut session = engine.session().clone();
    profile.merge(&mut session, IMPORT)?;
    *engine.session_mut() = session;
    Ok(profile.report())
}
