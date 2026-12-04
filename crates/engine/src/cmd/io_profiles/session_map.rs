//! A session's saved hardware assignments, independent of the current device configuration.
use crate::cmd::{CommandSpec, always, bad};
use crate::{Engine, Result, cmd};
use serde::Serialize;
use serde_json::{Value, json};
use soundcraft_model::{ChannelFormat, OutputPath, Session};
use std::collections::BTreeSet;

const FLAG: &str = "io.saved_output_map=";
const CAPTURE: &str = "setup.capture_session_output_map";
const COMPARE: &str = "setup.compare_session_output_map";
const RESTORE: &str = "setup.restore_session_output_map";
const MAX_PATHS: usize = 128;
const MAX_BYTES: usize = 128 * 1024;
const MAX_CHANNELS: u16 = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputAssignmentIssue {
    MissingPath,
    DifferentFormat,
    UnavailableChannels,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OutputAssignment {
    pub name: String,
    pub saved_first_channel: u16,
    pub current_first_channel: Option<u16>,
    pub format: ChannelFormat,
    pub issue: Option<OutputAssignmentIssue>,
}

impl OutputAssignment {
    fn can_restore(&self) -> bool {
        self.issue.is_none() && self.current_first_channel != Some(self.saved_first_channel)
    }
}

pub(in crate::cmd) fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!("setup.capture_session_output_map", "Capture Session Output Map", [], None, "{}", always, capture),
        cmd!(query "setup.compare_session_output_map", "Compare Session Output Map", [], None, "{output_channels}", always, compare),
        cmd!("setup.restore_session_output_map", "Restore Session Output Map", [], None, "{output_channels}", always, restore),
    ]
}

fn valid(paths: &[OutputPath]) -> bool {
    let mut names = BTreeSet::new();
    !paths.is_empty()
        && paths.len() <= MAX_PATHS
        && paths.iter().all(|path| {
            !path.name.is_empty()
                && path.name.trim() == path.name
                && path.name.chars().count() <= 128
                && !path.name.chars().any(char::is_control)
                && names.insert(path.name.to_lowercase())
                && end_channel(path) <= usize::from(MAX_CHANNELS)
        })
}

fn end_channel(path: &OutputPath) -> usize {
    usize::from(path.first_channel) + path.format.channels()
}

fn saved_paths(session: &Session) -> Option<Vec<OutputPath>> {
    let json = session.edit.flags.range(FLAG.to_owned()..).next()?.strip_prefix(FLAG)?;
    if json.len() > MAX_BYTES {
        return None;
    }
    let saved = serde_json::from_str::<Vec<_>>(json).ok()?;
    valid(&saved).then_some(saved)
}

/// Compare the session's saved assignments with the current paths and available hardware channels.
pub fn session_output_map(session: &Session, available: u16) -> Option<Vec<OutputAssignment>> {
    let saved = saved_paths(session)?;
    let comparisons = saved
        .into_iter()
        .map(|path| {
            let current = session.outputs.iter().find(|current| current.name.eq_ignore_ascii_case(&path.name));
            let issue = match current {
                None => Some(OutputAssignmentIssue::MissingPath),
                Some(current) if current.format != path.format => Some(OutputAssignmentIssue::DifferentFormat),
                Some(_) if end_channel(&path) > usize::from(available) => Some(OutputAssignmentIssue::UnavailableChannels),
                Some(_) => None,
            };
            OutputAssignment {
                name: path.name,
                saved_first_channel: path.first_channel,
                current_first_channel: current.map(|current| current.first_channel),
                format: path.format,
                issue,
            }
        })
        .collect();
    Some(comparisons)
}

fn capture(engine: &mut Engine, _: &Value) -> Result<Value> {
    let outputs = &engine.session().outputs;
    if !valid(outputs) {
        return Err(bad(CAPTURE, "the session must have valid, distinctly named hardware outputs"));
    }
    let data = serde_json::to_string(outputs).map_err(|error| bad(CAPTURE, error.to_string()))?;
    if data.len() > MAX_BYTES {
        return Err(bad(CAPTURE, "the output map exceeds the storage limit"));
    }
    let count = outputs.len();
    let value = format!("{FLAG}{data}");
    let flags = &engine.session().edit.flags;
    if !flags.contains(&value) {
        let flags = &mut engine.session_mut().edit.flags;
        flags.retain(|flag| !flag.starts_with(FLAG));
        flags.insert(value);
    }
    Ok(json!({"paths":count}))
}

fn available_channels(params: &Value, command: &str) -> Result<u16> {
    params["output_channels"]
        .as_u64()
        .and_then(|count| u16::try_from(count).ok())
        .filter(|&count| count <= MAX_CHANNELS)
        .ok_or_else(|| bad(command, "`output_channels` must be a whole number from 0 to 1024"))
}

fn compare(engine: &mut Engine, params: &Value) -> Result<Value> {
    let available = available_channels(params, COMPARE)?;
    let assignments = session_output_map(engine.session(), available);
    Ok(json!({"assignments":assignments,"output_channels":available}))
}

fn restore(engine: &mut Engine, params: &Value) -> Result<Value> {
    let available = available_channels(params, RESTORE)?;
    let assignments = session_output_map(engine.session(), available).ok_or_else(|| bad(RESTORE, "capture the session's output map first"))?;
    let changes: Vec<_> = assignments.iter().filter(|path| path.can_restore()).collect();
    let restored = changes.len();
    if !changes.is_empty() {
        let session = engine.session_mut();
        for assignment in changes {
            if let Some(path) = session.outputs.iter_mut().find(|path| path.name.eq_ignore_ascii_case(&assignment.name)) {
                path.first_channel = assignment.saved_first_channel;
            }
        }
    }
    let skipped = assignments.iter().filter(|path| path.issue.is_some()).count();
    Ok(json!({"restored":restored,"skipped":skipped,"assignments":assignments}))
}
