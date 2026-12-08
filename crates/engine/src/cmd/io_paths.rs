//! I/O setup: path order, physical assignments, the monitor path, per-engine sets, route-menu order
//! and the routing problems a session can hold before playback starts.
//!
//! Path assignments are names, not indexes: reordering paths never moves a track's route, and a
//! second output path may share one physical pair on purpose. Diagnostics separate that intended
//! sharing (identical channel ranges) from an accidental partial overlap.
use super::more_util::{set_text, text};
use super::{CommandSpec, always, bad, str_param};
use crate::{Engine, Result, cmd};
use serde::Serialize;
use serde_json::{Value, json};
use soundcraft_model::io_paths as paths;
use soundcraft_model::route_color::Path as RoutePath;
use soundcraft_model::{Bus, ChannelFormat, EditState, OutputPath, Route, Session, TrackKind};

/// A saved preference: how track route menus group their destinations.
const ROUTE_ORDER: &str = "io.route_menu_order";
/// The format a new path gets when the command does not name one.
const DEFAULT_FORMAT: &str = "io.default_format";
/// The format a new named input path gets when the command does not name one.
const DEFAULT_INPUT_FORMAT: &str = "io.default_input_format";
/// The mixer bus new audio paths route to when they are created.
const NEW_TRACK_BUS: &str = "io.new_track_bus";
/// The session's designated monitor output path.
/// The monitor path a remap replaced, so it can be put back.
const MONITOR_REPLACED: &str = "io.monitor_remapped_from";
/// Prefix for a playback engine's saved hardware assignments.
const ENGINE: &str = "io.engine.";
const MAX_CHANNELS: u16 = 1024;
const ORDERS: [&str; 4] = ["type", "width", "type_width", "width_type"];

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "setup.io_auxiliary_routes",
            "Create Auxiliary Audio Routes",
            [],
            None,
            "{input?: named stereo endpoint, output?: named stereo endpoint} — assign a fixed auxiliary channel pair",
            always,
            auxiliary_routes
        ),
        cmd!(
            "setup.io_output_channels",
            "Assign Output Channels",
            ["Setup"],
            None,
            "{name, first_channel: 0..1023, allow_overlap?: false} — exact sharing is allowed, partial overlaps need `allow_overlap`",
            always,
            output_channels
        ),
        cmd!(
            "setup.io_output_active",
            "Deactivate Output Path",
            ["Setup"],
            None,
            "{name, active?: bool} — silence a shared output path without changing any track assignment",
            always,
            output_active
        ),
        cmd!(
            "setup.io_output_fanout",
            "Fan Out Output Path",
            ["Setup"],
            None,
            "{source, target, enabled?: true} — feed one logical output pair from a second physical pair",
            always,
            output_fanout
        ),
        cmd!(
            "setup.io_output_subpath",
            "Create Output Subpath",
            ["Setup"],
            None,
            "{parent, name, offset?: 0, channels?: 4, first_channel?, remove?: false} — route a lower-order channel range under a wider parent",
            always,
            output_subpath
        ),
        cmd!(
            "setup.io_output_share",
            "Share Output Channels",
            ["Setup"],
            None,
            "{name, new_name} — add a second output path on the same physical channels",
            always,
            output_share
        ),
        cmd!(
            "setup.io_output_order",
            "Output Channel Order",
            ["Setup"],
            None,
            "{name, order: [physical position of each logical channel]} — reassign an existing path's channel order",
            always,
            output_order
        ),
        cmd!(
            "setup.io_inputs",
            "Input Paths",
            ["Setup"],
            None,
            "{action?: list|create|rename|delete, name?, new_name?, format?, first_channel?, subpaths?: true} — named recording inputs and their generated mono subpaths",
            always,
            input_paths
        ),
        cmd!(
            "setup.io_audition_output",
            "Audition Output Path",
            ["Setup"],
            None,
            "{output?: path name or null} — send offline auditions to a dedicated mono or stereo output",
            always,
            audition_output
        ),
        cmd!(
            "setup.io_output_automatic",
            "Create Output with Automatic Channels",
            ["Setup"],
            None,
            "{name, format?, first_channel?, available_channels?: 0..1024} — omitted channels start after the last assigned path, stopping at the interface's capacity",
            always,
            output_automatic
        ),
        cmd!(
            "setup.io_output_with_bus",
            "Create Output with Matching Bus",
            ["Setup"],
            None,
            "{name, format?, first_channel?, available_channels?: 0..1024} — also create the mixer bus with the same name and width",
            always,
            output_with_bus
        ),
        cmd!(
            "setup.io_path_reorder",
            "Reorder I/O Paths",
            ["Setup"],
            None,
            "{name, to: 0.., category?: outputs|busses} — routes follow their path names, not positions",
            always,
            path_reorder
        ),
        cmd!(
            "setup.io_paths_reset",
            "Restore Output Paths to Defaults",
            ["Setup"],
            None,
            "{category?: outputs} — return the category to the hardware defaults and keep every track routed",
            always,
            paths_reset
        ),
        cmd!(
            "setup.io_monitor_remap",
            "Remap Monitor Path",
            ["Setup"],
            None,
            "{output, restore?: false} — remap the session's monitor path to a local one, or restore the previous path",
            always,
            monitor_remap
        ),
        cmd!(
            "setup.io_defaults",
            "I/O Path Defaults",
            ["Setup"],
            None,
            "{default_format?: mono|stereo|5.1…|null, default_input_format?: mono|stereo|5.1…|null, new_track_bus?: name|null} (omitted: read current defaults)",
            always,
            io_defaults
        ),
        cmd!(
            "setup.io_engine_paths",
            "Playback Engine I/O",
            ["Setup"],
            None,
            "{engine, outputs?: false} — save this engine's hardware assignments and recall the chosen engine's",
            always,
            engine_paths
        ),
        cmd!("setup.io_route_menu_order", "Route Menu Order", ["Setup"], None, "{order: type|width|type_width|width_type}", always, route_menu_order),
        cmd!(query "setup.io_route_menu", "Route Menu", [], None, "{} — destinations in the saved menu order", always, route_menu),
        cmd!(
            query "setup.io_output_diagnostics",
            "I/O Diagnostics",
            [],
            None,
            "{output_channels?: 0..1024} — partial overlaps, out-of-range paths, missing outputs, dropped buses and width conversions",
            always,
            diagnostics
        ),
    ]
}

fn auxiliary_routes(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "setup.io_auxiliary_routes";
    let chosen = |key| -> Result<Option<&str>> {
        match p.get(key) {
            None => Ok(None),
            Some(value) => value
                .as_str()
                .map(str::trim)
                .filter(|name| !name.is_empty() && name.chars().count() <= 126 && !name.chars().any(char::is_control))
                .map(Some)
                .ok_or_else(|| bad(ID, format!("`{key}` must name a stereo endpoint"))),
        }
    };
    let input = chosen("input")?;
    let output = chosen("output")?;
    if e.transport.recording && (input.is_some() || output.is_some()) {
        return Err(bad(ID, "stop recording before changing the audio device"));
    }
    let first = paths::AUX_FIRST;
    let end = paths::AUX_WIDTH;
    if let Some(name) = input {
        let paths = paths::input_paths(&e.session().edit);
        let existing = paths::find_input(&paths, name);
        if existing.is_some_and(|path| path.first_channel != first || path.channels != 2 || path.parent.is_some())
            || paths.iter().any(|path| {
                path.first_channel < end
                    && path.first_channel.saturating_add(path.channels) > first
                    && path.name != name
                    && path.parent.as_deref() != Some(name)
            })
        {
            return Err(bad(ID, "the auxiliary input pair or name is already assigned to another path"));
        }
        if existing.is_none() {
            input_paths(e, &json!({"action":"create","name":name,"format":"stereo","first_channel":first}))?;
        }
        paths::bind_auxiliary_endpoint(&mut e.session_mut().edit, false, name);
    }
    if let Some(name) = output {
        let existing = find_output(e.session(), name);
        if existing.is_some_and(|path| path.first_channel != first || path.format != ChannelFormat::Stereo)
            || e.session().outputs.iter().any(|path| path.first_channel < end && channel_end(path) > usize::from(first) && path.name != name)
        {
            return Err(bad(ID, "the auxiliary output pair or name is already assigned to another path"));
        }
        if existing.is_none() {
            output_with_bus(e, &json!({"name":name,"format":"stereo","first_channel":first,"available_channels":end}))?;
        }
        paths::bind_auxiliary_endpoint(&mut e.session_mut().edit, true, name);
    }
    Ok(json!({
        "input":paths::auxiliary_endpoint(&e.session().edit,false),
        "output":paths::auxiliary_endpoint(&e.session().edit,true),
        "first_channel":first,
    }))
}

fn path_name(p: &Value, command: &str) -> Result<String> {
    let name = str_param(p, "name").map(str::trim).filter(|name| !name.is_empty()).ok_or_else(|| bad(command, "`name` required"))?;
    if name.chars().count() > 128 || name.chars().any(char::is_control) {
        return Err(bad(command, "I/O path names are 1–128 visible characters"));
    }
    Ok(name.to_string())
}

fn new_name(p: &Value, command: &str) -> Result<String> {
    let name = str_param(p, "new_name").map(str::trim).filter(|name| !name.is_empty()).ok_or_else(|| bad(command, "`new_name` required"))?;
    if name.chars().count() > 128 || name.chars().any(char::is_control) {
        return Err(bad(command, "I/O path names are 1–128 visible characters"));
    }
    Ok(name.to_string())
}

fn format_param(p: &Value, command: &str) -> Result<Option<ChannelFormat>> {
    match str_param(p, "format") {
        Some(id) => ChannelFormat::from_id(id).map(Some).ok_or_else(|| bad(command, format!("unknown channel format `{id}`"))),
        None => Ok(None),
    }
}

fn channel_end(path: &OutputPath) -> usize {
    usize::from(path.first_channel) + path.format.channels()
}

fn find_output<'a>(session: &'a Session, name: &str) -> Option<&'a OutputPath> {
    session.outputs.iter().find(|path| path.name.eq_ignore_ascii_case(name))
}

/// The width a path gets when its command does not name one.
pub(super) fn default_path_format(session: &Session) -> ChannelFormat {
    text(&session.edit, DEFAULT_FORMAT).and_then(|id| ChannelFormat::from_id(&id)).unwrap_or(ChannelFormat::Stereo)
}

fn default_input_format(session: &Session) -> ChannelFormat {
    text(&session.edit, DEFAULT_INPUT_FORMAT).and_then(|id| ChannelFormat::from_id(&id)).unwrap_or(ChannelFormat::Stereo)
}

fn input_path_report(path: &paths::InputPath) -> Value {
    json!({
        "name": path.name,
        "first_channel": path.first_channel,
        "channels": path.channels,
        "end_channel": usize::from(path.first_channel) + usize::from(path.channels),
        "parent": path.parent,
        "format_id": ChannelFormat::ALL.iter().find(|format| format.channels() == usize::from(path.channels)).map(|format| format.label()),
    })
}

/// Named input paths and generated mono subpaths. A parent stereo path is the capture default;
/// its subpaths let mono tracks choose either physical side.
fn audition_output(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "setup.io_audition_output";
    let report = |e: &Engine| {
        let session = e.session();
        let path = paths::audition_output_name(&session.edit)
            .and_then(|name| session.outputs.iter().find(|output| output.name.eq_ignore_ascii_case(name)).map(|output| (name.to_owned(), output)));
        json!({
            "output": path.as_ref().map(|(name, _)| name.clone()),
            "first_channel": path.as_ref().map(|(_, output)| output.first_channel),
            "channels": path.as_ref().map(|(_, output)| output.format.channels()),
        })
    };
    match p.get("output") {
        None => Ok(report(e)),
        Some(Value::Null) => {
            paths::set_audition_output(&mut e.session_mut().edit, None);
            Ok(report(e))
        }
        Some(Value::String(name)) => {
            let name = name.trim();
            let path = e
                .session()
                .outputs
                .iter()
                .find(|output| output.name.eq_ignore_ascii_case(name))
                .filter(|output| (1..=2).contains(&output.format.channels()))
                .ok_or_else(|| bad(ID, "choose an existing mono or stereo output path"))?;
            let name = path.name.clone();
            paths::set_audition_output(&mut e.session_mut().edit, Some(&name));
            Ok(report(e))
        }
        Some(_) => Err(bad(ID, "`output` must be an output path name or null")),
    }
}

fn input_paths(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "setup.io_inputs";
    let action = str_param(p, "action").unwrap_or("list");
    match action {
        "list" => Ok(json!({"paths": paths::input_paths(&e.session().edit).iter().map(input_path_report).collect::<Vec<_>>()})),
        "rename" => {
            let name = path_name(p, ID)?;
            let new_name = new_name(p, ID)?;
            let changed = paths::rename_input_path(&mut e.session_mut().edit, &name, &new_name);
            if changed.is_empty() {
                return Err(bad(ID, format!("no input path `{name}`, or `{new_name}` is already used")));
            }
            for track in &mut e.session_mut().tracks {
                if matches!(&track.mixer.input, Route::Hardware(current) if current.eq_ignore_ascii_case(&name)) {
                    track.mixer.input = Route::Hardware(new_name.to_owned());
                }
            }
            Ok(json!({"path": input_path_report(&changed[0]), "renamed": changed.iter().map(input_path_report).collect::<Vec<_>>()}))
        }
        "delete" => {
            let name = path_name(p, ID)?;
            let removed = paths::remove_input_path(&mut e.session_mut().edit, &name);
            if removed.is_empty() {
                return Err(bad(ID, format!("no input path `{name}`")));
            }
            for path in &removed {
                soundcraft_model::preamp::remove_input(&mut e.session_mut().edit, &path.name);
            }
            let gone: Vec<String> = removed.iter().map(|path| path.name.to_lowercase()).collect();
            for track in &mut e.session_mut().tracks {
                if matches!(&track.mixer.input, Route::Hardware(name) if gone.iter().any(|removed| removed == &name.to_lowercase())) {
                    track.mixer.input = Route::None;
                }
            }
            Ok(json!({"removed": removed.iter().map(input_path_report).collect::<Vec<_>>()}))
        }
        "create" => {
            let name = path_name(p, ID)?;
            let format = format_param(p, ID)?.unwrap_or_else(|| default_input_format(e.session()));
            let channels = u16::try_from(format.channels()).map_err(|_| bad(ID, "the input width is too large"))?;
            let existing = paths::input_paths(&e.session().edit);
            if paths::find_input(&existing, &name).is_some() {
                return Err(bad(ID, format!("an input path named `{name}` exists")));
            }
            let first = match p.get("first_channel") {
                Some(value) => value
                    .as_u64()
                    .and_then(|first| u16::try_from(first).ok())
                    .ok_or_else(|| bad(ID, "`first_channel` must be a whole number from 0 to 1023"))?,
                None => existing.iter().map(|path| path.first_channel.saturating_add(path.channels)).max().unwrap_or(0),
            };
            let end = usize::from(first) + usize::from(channels);
            if end > usize::from(MAX_CHANNELS) {
                return Err(bad(ID, format!("the path would end at channel {end}; inputs stop at {MAX_CHANNELS}")));
            }
            let subpaths = channels > 1 && p.get("subpaths").and_then(Value::as_bool).unwrap_or(true);
            let mut generated = Vec::new();
            if subpaths {
                for offset in 0..channels {
                    let suffix = match (channels, offset) {
                        (2, 0) => " L".to_string(),
                        (2, 1) => " R".to_string(),
                        _ => format!(" {}", offset + 1),
                    };
                    let child = format!("{name}{suffix}");
                    if child.chars().count() > 128 || paths::find_input(&existing, &child).is_some() {
                        return Err(bad(ID, format!("the generated subpath `{child}` is too long or already exists")));
                    }
                    generated.push((child, first + offset));
                }
            }
            let edit = &mut e.session_mut().edit;
            paths::set_input_path(edit, &name, first, channels, None);
            for (child, channel) in &generated {
                paths::set_input_path(edit, child, *channel, 1, Some(&name));
            }
            let all = paths::input_paths(edit);
            Ok(json!({
                "path": all.iter().find(|path| path.name == name).map(input_path_report),
                "subpaths": generated.iter().filter_map(|(child, _)| all.iter().find(|path| &path.name == child)).map(input_path_report).collect::<Vec<_>>(),
            }))
        }
        other => Err(bad(ID, format!("unknown action `{other}`; choose list, create, rename or delete"))),
    }
}

/// Reassign physical channels inside one existing output path without changing its width or the
/// route names tracks store.
fn output_order(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "setup.io_output_order";
    let name = path_name(p, ID)?;
    let order: Vec<u16> = p
        .get("order")
        .and_then(Value::as_array)
        .ok_or_else(|| bad(ID, "`order` must list one physical position per channel"))?
        .iter()
        .map(|value| {
            value.as_u64().and_then(|value| u16::try_from(value).ok()).ok_or_else(|| bad(ID, "every order entry must be a whole channel position"))
        })
        .collect::<Result<_>>()?;
    let s = e.session_mut();
    let path = s.outputs.iter().find(|path| path.name.eq_ignore_ascii_case(&name)).ok_or_else(|| bad(ID, format!("no output path `{name}`")))?;
    let width = path.format.channels();
    let mut sorted = order.clone();
    sorted.sort_unstable();
    if order.len() != width || sorted != (0..width as u16).collect::<Vec<_>>() {
        return Err(bad(ID, format!("`{name}` has {width} channels; `order` must be a permutation of 0..{width}")));
    }
    paths::set_output_order(&mut s.edit, &path.name, &order);
    Ok(json!({"name": path.name, "channels": width, "order": order}))
}

/// Bind an existing output path's signal to a second physical pair without changing any track
/// send. The two paths must have the same width so every channel maps one-to-one.
fn output_fanout(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "setup.io_output_fanout";
    let source = str_param(p, "source")
        .or_else(|| str_param(p, "name"))
        .map(str::trim)
        .filter(|source| !source.is_empty())
        .ok_or_else(|| bad(ID, "`source` required"))?;
    let target = str_param(p, "target").map(str::trim).filter(|target| !target.is_empty()).ok_or_else(|| bad(ID, "`target` required"))?;
    let enabled = p.get("enabled").and_then(Value::as_bool).unwrap_or(true);
    let s = e.session_mut();
    let (source_name, source_format) =
        find_output(s, &source).map(|path| (path.name.clone(), path.format)).ok_or_else(|| bad(ID, format!("no output path `{source}`")))?;
    let (target_name, target_format) =
        find_output(s, target).map(|path| (path.name.clone(), path.format)).ok_or_else(|| bad(ID, format!("no output path `{target}`")))?;
    if source_name.eq_ignore_ascii_case(&target_name) {
        return Err(bad(ID, "fan out to a different output path"));
    }
    if source_format != target_format {
        return Err(bad(ID, "fanout paths must have the same width"));
    }
    paths::set_output_fanout(&mut s.edit, &source_name, &target_name, enabled);
    Ok(json!({"source":source_name,"target":target_name,"enabled":enabled}))
}

/// Create a child output path carrying a lower-order coefficient range from a wider parent path.
/// The child stays a normal output path, so it follows the same active, order and lifecycle rules.
fn output_subpath(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "setup.io_output_subpath";
    let parent_name = str_param(p, "parent").map(str::trim).filter(|name| !name.is_empty()).ok_or_else(|| bad(ID, "`parent` required"))?;
    let name = path_name(p, ID)?;
    let s = e.session_mut();
    if p.get("remove").and_then(Value::as_bool).unwrap_or(false) {
        let removed = s.outputs.iter().position(|path| path.name.eq_ignore_ascii_case(&name));
        if let Some(index) = removed {
            let path = s.outputs.remove(index);
            paths::remove_output_links(&mut s.edit, &path.name);
            paths::remove_output_order(&mut s.edit, &path.name);
            paths::set_output_active(&mut s.edit, &path.name, true);
        }
        return Ok(json!({"name":name,"removed":removed.is_some()}));
    }
    let (parent_name, parent_width, parent_ambisonic) = find_output(s, parent_name)
        .map(|parent| (parent.name.clone(), parent.format.channels(), parent.format.is_ambisonic()))
        .ok_or_else(|| bad(ID, format!("no output path `{parent_name}`")))?;
    if !parent_ambisonic {
        return Err(bad(ID, "the parent output path must be an Ambisonics path"));
    }
    let channels = p.get("channels").map_or(4_u16, |value| value.as_u64().and_then(|v| u16::try_from(v).ok()).unwrap_or(0));
    let offset = p.get("offset").map_or(0_u16, |value| value.as_u64().and_then(|v| u16::try_from(v).ok()).unwrap_or(u16::MAX));
    if channels == 0 || offset == u16::MAX || usize::from(offset) + usize::from(channels) > parent_width {
        return Err(bad(ID, format!("the child range must fit inside `{parent_name}`'s {parent_width} channels")));
    }
    if find_output(s, &name).is_some() {
        return Err(bad(ID, format!("an output path named `{name}` exists")));
    }
    let first = match p.get("first_channel") {
        Some(value) => value
            .as_u64()
            .and_then(|first| u16::try_from(first).ok())
            .ok_or_else(|| bad(ID, "`first_channel` must be a whole number from 0 to 1023"))?,
        None => next_free_channels(s, usize::from(channels), usize::from(MAX_CHANNELS))
            .and_then(|first| u16::try_from(first).ok())
            .ok_or_else(|| bad(ID, format!("no free range of {channels} hardware channels")))?,
    };
    if usize::from(first) + usize::from(channels) > usize::from(MAX_CHANNELS) {
        return Err(bad(ID, "the child path exceeds the available hardware channels"));
    }
    let format = match channels {
        4 => ChannelFormat::Ambisonics(1),
        9 => ChannelFormat::Ambisonics(2),
        16 => ChannelFormat::Ambisonics(3),
        width => ChannelFormat::for_channels(usize::from(width)),
    };
    s.outputs.push(OutputPath { name: name.clone(), first_channel: first, format });
    paths::set_output_subpath(&mut s.edit, &name, &parent_name, offset, channels);
    Ok(json!({"name":name,"parent":parent_name,"offset":offset,"channels":channels,"first_channel":first}))
}

/// The first `count` hardware channels no output path uses, or none when the range would pass the
/// last channel.
fn next_free_channels(session: &Session, count: usize, limit: usize) -> Option<usize> {
    let mut start = 0;
    loop {
        let end = start + count;
        if end > limit {
            return None;
        }
        let clash = session.outputs.iter().any(|path| {
            let (first, last) = (usize::from(path.first_channel), channel_end(path));
            first < end && start < last
        });
        if !clash {
            return Some(start);
        }
        start = session
            .outputs
            .iter()
            .filter(|path| usize::from(path.first_channel) < end)
            .map(channel_end)
            .max()
            .filter(|next| *next > start)
            .unwrap_or(end);
    }
}

/// Two ranges cross when they share channels but neither contains the other. A wholly contained
/// subpath and an identical range are deliberate arrangements; a crossing pair is not.
fn straddles(a: (usize, usize), b: (usize, usize)) -> bool {
    a.0 < b.1 && b.0 < a.1 && !(a.0 <= b.0 && b.1 <= a.1) && !(b.0 <= a.0 && a.1 <= b.1)
}

pub(super) fn crossing_path(session: &Session, first: u16, format: ChannelFormat, exclude: Option<&str>) -> Option<String> {
    let range = (usize::from(first), usize::from(first) + format.channels());
    session.outputs.iter().find_map(|path| {
        let other = (usize::from(path.first_channel), channel_end(path));
        let excluded = exclude.is_some_and(|name| path.name.eq_ignore_ascii_case(name));
        (!excluded && straddles(range, other)).then(|| path.name.clone())
    })
}

fn allocate_channels(session: &Session, command: &str, p: &Value, format: ChannelFormat, limit: usize) -> Result<u16> {
    match request_channels(p, command, format)? {
        Some(first) => Ok(first),
        None => next_free_channels(session, format.channels(), limit)
            .and_then(|first| u16::try_from(first).ok())
            .ok_or_else(|| bad(command, format!("no free range of {} hardware channels below {limit}", format.channels()))),
    }
}

/// The output capacity of the test or real interface, when the caller states one.
fn available_channels(p: &Value, command: &str) -> Result<usize> {
    match p.get("available_channels") {
        None | Some(Value::Null) => Ok(usize::from(MAX_CHANNELS)),
        Some(value) => value
            .as_u64()
            .map(|channels| usize::try_from(channels).unwrap_or(0))
            .filter(|channels| *channels <= usize::from(MAX_CHANNELS))
            .ok_or_else(|| bad(command, "`available_channels` must be a whole number from 0 to 1024")),
    }
}

pub(super) fn allow_overlap(p: &Value) -> bool {
    p.get("allow_overlap").and_then(Value::as_bool).unwrap_or(false)
}

fn request_channels(p: &Value, command: &str, format: ChannelFormat) -> Result<Option<u16>> {
    match p.get("first_channel") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => {
            let first = value
                .as_u64()
                .and_then(|first| u16::try_from(first).ok())
                .ok_or_else(|| bad(command, "`first_channel` must be a whole number from 0 to 1023"))?;
            let end = usize::from(first) + format.channels();
            if end > usize::from(MAX_CHANNELS) {
                return Err(bad(command, format!("the path would end at channel {end}; outputs stop at {MAX_CHANNELS}")));
            }
            Ok(Some(first))
        }
    }
}

fn push_output(session: &mut Session, name: String, format: ChannelFormat, first: u16) -> OutputPath {
    let path = OutputPath { name, first_channel: first, format };
    session.outputs.push(path.clone());
    path
}

fn path_report(path: &OutputPath) -> Value {
    json!({"name":path.name,"first_channel":path.first_channel,"format":path.format,"format_id":path.format.label(),"channels":path.format.channels(),"end_channel":channel_end(path)})
}

/// Reassign an output path's physical channels, refusing an accidental partial overlap.
fn output_channels(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "setup.io_output_channels";
    let name = path_name(p, ID)?;
    let first = p
        .get("first_channel")
        .and_then(Value::as_u64)
        .and_then(|first| u16::try_from(first).ok())
        .ok_or_else(|| bad(ID, "`first_channel` must be a whole number from 0 to 1023"))?;
    let allow_overlap = allow_overlap(p);
    let s = e.session_mut();
    let index = s.outputs.iter().position(|path| path.name.eq_ignore_ascii_case(&name)).ok_or_else(|| bad(ID, format!("no output path `{name}`")))?;
    let (path_name, format) = (s.outputs[index].name.clone(), s.outputs[index].format);
    let end = usize::from(first) + format.channels();
    if end > usize::from(MAX_CHANNELS) {
        return Err(bad(ID, format!("the path would end at channel {end}; outputs stop at {MAX_CHANNELS}")));
    }
    if let Some(other) = crossing_path(s, first, format, Some(&path_name))
        && !allow_overlap
    {
        return Err(bad(
            ID,
            format!("channels {}-{} cross `{other}`; choose channels inside or outside it, or pass `allow_overlap`", first + 1, end),
        ));
    }
    s.outputs[index].first_channel = first;
    Ok(path_report(&s.outputs[index]))
}

/// Silence one output path while every track keeps its assignment. Reactivation restores audio
/// from the same sends and monitor route without touching either.
fn output_active(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "setup.io_output_active";
    let name = path_name(p, ID)?;
    let s = e.session_mut();
    let Some(path) = s.outputs.iter().find(|path| path.name.eq_ignore_ascii_case(&name)) else {
        return Err(bad(ID, format!("no output path `{name}`")));
    };
    let name = path.name.clone();
    let current = paths::output_active(&s.edit, &name);
    let active = match p.get("active") {
        Some(value) => value.as_bool().ok_or_else(|| bad(ID, "`active` must be true or false"))?,
        None => !current,
    };
    paths::set_output_active(&mut s.edit, &name, active);
    Ok(json!({"name":name,"active":active}))
}

/// Add a second output path on the same physical pair as an existing one.
fn output_share(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "setup.io_output_share";
    let name = path_name(p, ID)?;
    let new = new_name(p, ID)?;
    let s = e.session_mut();
    let Some(source) = find_output(s, &name) else {
        return Err(bad(ID, format!("no output path `{name}`")));
    };
    if find_output(s, &new).is_some() {
        return Err(bad(ID, format!("an output path named `{new}` exists")));
    }
    let (format, first, shared_with) = (source.format, source.first_channel, source.name.clone());
    let path = push_output(s, new, format, first);
    Ok(json!({"path":path_report(&path),"shared_with":shared_with}))
}

/// Create an output path starting at the first hardware channels no path uses.
fn output_automatic(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "setup.io_output_automatic";
    let name = path_name(p, ID)?;
    let s = e.session_mut();
    if find_output(s, &name).is_some() {
        return Err(bad(ID, format!("an output path named `{name}` exists")));
    }
    let format = format_param(p, ID)?.unwrap_or_else(|| default_path_format(s));
    let first = allocate_channels(s, ID, p, format, available_channels(p, ID)?)?;
    if let Some(other) = crossing_path(s, first, format, None)
        && !allow_overlap(p)
    {
        return Err(bad(
            ID,
            format!("channels {}-{} cross `{other}`; choose other channels or pass `allow_overlap`", first + 1, first + format.channels() as u16),
        ));
    }
    let path = push_output(s, name, format, first);
    Ok(path_report(&path))
}

/// Create an output path and the mixer bus that carries its name and width.
fn output_with_bus(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "setup.io_output_with_bus";
    let name = path_name(p, ID)?;
    let s = e.session_mut();
    if find_output(s, &name).is_some() {
        return Err(bad(ID, format!("an output path named `{name}` exists")));
    }
    let format = format_param(p, ID)?.unwrap_or_else(|| default_path_format(s));
    if let Some(bus) = s.bus_by_name(&name)
        && bus.format != format
    {
        return Err(bad(ID, format!("a bus named `{name}` has another width; choose a matching format")));
    }
    let first = allocate_channels(s, ID, p, format, available_channels(p, ID)?)?;
    if let Some(other) = crossing_path(s, first, format, None)
        && !allow_overlap(p)
    {
        return Err(bad(
            ID,
            format!("channels {}-{} cross `{other}`; choose other channels or pass `allow_overlap`", first + 1, first + format.channels() as u16),
        ));
    }
    let bus = match s.bus_by_name(&name) {
        Some(bus) => bus.id,
        None => s.add_bus(&name, format),
    };
    let path = push_output(s, name, format, first);
    let bus_name = s.bus(bus).map_or_else(String::new, |bus| bus.name.clone());
    Ok(json!({"path":path_report(&path),"bus":{"id":bus,"name":bus_name,"format":format}}))
}

/// Move one path within its category. Names carry the routing, so assignments do not move.
fn path_reorder(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "setup.io_path_reorder";
    let name = path_name(p, ID)?;
    let to =
        p.get("to").and_then(Value::as_u64).and_then(|to| usize::try_from(to).ok()).ok_or_else(|| bad(ID, "`to` must be a whole path position"))?;
    let category = str_param(p, "category").unwrap_or("outputs");
    let s = e.session_mut();
    let names: Vec<String> = match category {
        "outputs" => {
            let index =
                s.outputs.iter().position(|path| path.name.eq_ignore_ascii_case(&name)).ok_or_else(|| bad(ID, format!("no output path `{name}`")))?;
            if to >= s.outputs.len() {
                return Err(bad(ID, format!("`to` must be smaller than the {} output paths", s.outputs.len())));
            }
            let path = s.outputs.remove(index);
            s.outputs.insert(to, path);
            s.outputs.iter().map(|path| path.name.clone()).collect()
        }
        "busses" => {
            let index = s.busses.iter().position(|bus| bus.name.eq_ignore_ascii_case(&name)).ok_or_else(|| bad(ID, format!("no bus `{name}`")))?;
            if to >= s.busses.len() {
                return Err(bad(ID, format!("`to` must be smaller than the {} busses", s.busses.len())));
            }
            let bus = s.busses.remove(index);
            s.busses.insert(to, bus);
            s.busses.iter().map(|bus| bus.name.clone()).collect()
        }
        other => return Err(bad(ID, format!("unknown path category `{other}`"))),
    };
    Ok(json!({"category":category,"order":names}))
}

/// Return the output paths to the hardware defaults, keeping every track on a live destination.
fn paths_reset(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "setup.io_paths_reset";
    let category = str_param(p, "category").unwrap_or("outputs");
    if category != "outputs" {
        return Err(bad(ID, format!("unknown path category `{category}`")));
    }
    let s = e.session_mut();
    paths::clear_output_orders(&mut s.edit);
    for path in &s.outputs {
        paths::set_output_active(&mut s.edit, &path.name, true);
    }
    for path in &s.outputs {
        if !path.name.eq_ignore_ascii_case("Out 1-2") {
            RoutePath::Output(&path.name).set(&mut s.edit, None);
        }
    }
    let kept_names: Vec<String> = s.outputs.iter().filter(|path| path.name.eq_ignore_ascii_case("Out 1-2")).map(|path| path.name.clone()).collect();
    s.outputs =
        vec![OutputPath { name: kept_names.first().cloned().unwrap_or_else(|| "Out 1-2".into()), first_channel: 0, format: ChannelFormat::Stereo }];
    let live: std::collections::BTreeSet<String> = s.outputs.iter().map(|path| path.name.to_lowercase()).collect();
    let mut rerouted = Vec::new();
    for track in &mut s.tracks {
        let removed = matches!(&track.mixer.output, Route::Hardware(name) if !live.contains(&name.to_lowercase()));
        if removed {
            track.mixer.output = Route::Main;
            rerouted.push(track.id.0);
        }
        for (slot, send) in track.mixer.sends.iter_mut().enumerate() {
            let removed = send.as_ref().is_some_and(|send| matches!(&send.target, Route::Hardware(name) if !live.contains(&name.to_lowercase())));
            if removed {
                *send = None;
                s.edit.set_flag(&soundcraft_model::stereo_send_pan_link_flag(track.id, slot), false);
                s.edit.set_flag(&soundcraft_model::inactive_send_flag(track.id, slot), false);
            }
        }
    }
    let outputs: Vec<Value> = s.outputs.iter().map(path_report).collect();
    Ok(json!({"category":category,"outputs":outputs,"rerouted_tracks":rerouted.len(),"rerouted":rerouted}))
}

fn route_text(route: &Route) -> String {
    match route {
        Route::Main => "main".into(),
        Route::None => "none".into(),
        Route::Bus(bus) => format!("bus:{}", bus.0),
        Route::Hardware(name) => format!("hardware:{name}"),
        Route::Instrument { track, bus } => format!("instrument:{}:{bus}", track.0),
    }
}

fn route_from_text(session: &Session, value: &str) -> Option<Route> {
    match value {
        "main" => Some(Route::Main),
        "none" => Some(Route::None),
        other => {
            if let Some(bus) = other.strip_prefix("bus:") {
                let id = bus.parse::<u64>().ok()?;
                session.bus(soundcraft_model::BusId(id)).map(|_| Route::Bus(soundcraft_model::BusId(id)))
            } else {
                other.strip_prefix("hardware:").filter(|name| find_output(session, name).is_some()).map(|name| Route::Hardware(name.into()))
            }
        }
    }
}

/// Point the session's monitor path (the master fader's output) at a local output path, or
/// restore the one it replaced.
fn monitor_remap(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "setup.io_monitor_remap";
    let s = e.session_mut();
    let Some(master) = s.tracks.iter().find(|track| track.kind == TrackKind::Master).map(|track| track.id) else {
        return Err(bad(ID, "the session has no master fader to monitor through"));
    };
    if p.get("restore").and_then(Value::as_bool).unwrap_or(false) {
        let previous = text(&s.edit, MONITOR_REPLACED).ok_or_else(|| bad(ID, "no remapped monitor path to restore"))?;
        let route = route_from_text(s, &previous).ok_or_else(|| bad(ID, format!("the previous monitor path `{previous}` is no longer available")))?;
        if let Some(track) = s.track_mut(master) {
            track.mixer.output = route.clone();
        }
        s.edit.set_flag(&soundcraft_model::inactive_output_flag(master), false);
        soundcraft_model::io_paths::set_monitor_output(&mut s.edit, previous.strip_prefix("hardware:"));
        set_text(&mut s.edit, MONITOR_REPLACED, None);
        return Ok(json!({"monitor":route_text(&route),"restored":true}));
    }
    let name = str_param(p, "output").map(str::trim).filter(|name| !name.is_empty()).ok_or_else(|| bad(ID, "`output` required"))?;
    let path = find_output(s, name).ok_or_else(|| bad(ID, format!("no output path `{name}`")))?;
    let local = path.name.clone();
    let target_format = path.format;
    let master_format = s.track(master).map(|track| track.format).unwrap_or(ChannelFormat::Stereo);
    let conversion = (master_format != target_format).then(|| json!({"from":master_format.label(),"to":target_format.label()}));
    let previous = s.track(master).map(|track| route_text(&track.mixer.output)).unwrap_or_else(|| "main".into());
    if s.track(master).is_some_and(|track| track.mixer.output == Route::Hardware(local.clone())) {
        soundcraft_model::io_paths::set_monitor_output(&mut s.edit, Some(&local));
        return Ok(json!({"monitor":local,"previous":previous,"restored":false,"conversion":conversion}));
    }
    set_text(&mut s.edit, MONITOR_REPLACED, Some(&previous));
    if let Some(track) = s.track_mut(master) {
        track.mixer.output = Route::Hardware(local.clone());
    }
    s.edit.set_flag(&soundcraft_model::inactive_output_flag(master), false);
    soundcraft_model::io_paths::set_monitor_output(&mut s.edit, Some(&local));
    Ok(json!({"monitor":local,"previous":previous,"restored":false,"conversion":conversion}))
}

/// Read, or store, the default width for new paths and the bus new audio paths route to.
fn io_defaults(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "setup.io_defaults";
    let s = e.session_mut();
    if p.get("default_format").is_some_and(|value| !value.is_null()) {
        let id = str_param(p, "default_format").ok_or_else(|| bad(ID, "`default_format` must name a channel format"))?;
        let format = ChannelFormat::from_id(id).ok_or_else(|| bad(ID, format!("unknown channel format `{id}`")))?;
        set_text(&mut s.edit, DEFAULT_FORMAT, Some(format.label()));
    } else if p.get("default_format").is_some_and(Value::is_null) {
        set_text(&mut s.edit, DEFAULT_FORMAT, None);
    }
    if p.get("default_input_format").is_some_and(|value| !value.is_null()) {
        let id = str_param(p, "default_input_format").ok_or_else(|| bad(ID, "`default_input_format` must name a channel format"))?;
        let format = ChannelFormat::from_id(id).ok_or_else(|| bad(ID, format!("unknown channel format `{id}`")))?;
        set_text(&mut s.edit, DEFAULT_INPUT_FORMAT, Some(format.label()));
    } else if p.get("default_input_format").is_some_and(Value::is_null) {
        set_text(&mut s.edit, DEFAULT_INPUT_FORMAT, None);
    }
    match p.get("new_track_bus") {
        None => {}
        Some(Value::Null) => set_text(&mut s.edit, NEW_TRACK_BUS, None),
        Some(Value::String(_)) => {
            let name = str_param(p, "new_track_bus").map(str::trim).unwrap_or_default();
            let bus = s.bus_by_name(name).ok_or_else(|| bad(ID, format!("no bus `{name}`")))?;
            let bus = bus.name.clone();
            set_text(&mut s.edit, NEW_TRACK_BUS, Some(bus.as_str()));
        }
        Some(_) => return Err(bad(ID, "`new_track_bus` must name a bus or be null")),
    }
    let format = default_path_format(s);
    let input = default_input_format(s);
    Ok(json!({
        "default_format":format,
        "default_format_id":format.label(),
        "default_input_format":input,
        "default_input_format_id":input.label(),
        "new_track_bus":text(&s.edit, NEW_TRACK_BUS),
    }))
}

/// Apply the session's new-track output bus to one freshly created audio path.
pub(super) fn apply_new_track_routing(session: &mut Session, track: soundcraft_model::TrackId) {
    if !matches!(session.track(track).map(|track| track.kind), Some(TrackKind::Audio | TrackKind::Aux | TrackKind::Instrument)) {
        return;
    }
    let Some(name) = text(&session.edit, NEW_TRACK_BUS) else { return };
    let Some(bus) = session.bus_by_name(&name).map(|bus| bus.id) else { return };
    if let Some(track) = session.track_mut(track) {
        track.mixer.output = Route::Bus(bus);
    }
}

fn valid_engine(id: &str) -> bool {
    !id.is_empty() && id.len() <= 40 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Engine snapshots hold a whole path list, so they live in `edit.flags` directly rather than in
/// the 200-character text settings.
fn snapshot_prefix(engine: &str) -> String {
    format!("{ENGINE}{engine}.outputs=")
}

fn saved_outputs(session: &Session, engine: &str) -> Option<Vec<OutputPath>> {
    let prefix = snapshot_prefix(engine);
    let json = session.edit.flags.range(prefix.clone()..).next()?.strip_prefix(&prefix)?;
    if json.len() > 128 * 1024 {
        return None;
    }
    let paths: Vec<OutputPath> = serde_json::from_str(json).ok()?;
    (paths.len() <= 128 && paths.iter().all(|path| channel_end(path) <= usize::from(MAX_CHANNELS))).then_some(paths)
}

fn store_snapshot(edit: &mut EditState, engine: &str, json: &str) {
    let prefix = snapshot_prefix(engine);
    edit.flags.retain(|flag| !flag.starts_with(&prefix));
    edit.flags.insert(format!("{prefix}{json}"));
}

/// Save the current hardware assignments for one playback engine and recall the chosen engine's.
fn engine_paths(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "setup.io_engine_paths";
    let engine = str_param(p, "engine").map(str::trim).unwrap_or_default();
    if !valid_engine(engine) {
        return Err(bad(ID, "`engine` must be 1–40 letters, digits, `_` or `-`"));
    }
    let save = p.get("outputs").is_none_or(|value| value.as_bool() != Some(false));
    let s = e.session_mut();
    let current = text(&s.edit, "io.engine.current");
    let live = serde_json::to_string(&s.outputs).map_err(|error| bad(ID, error.to_string()))?;
    if live.len() > 128 * 1024 {
        return Err(bad(ID, "the output assignment list is too large to keep"));
    }
    // Always keep the outgoing engine's latest edits, so switching back recalls them.
    if save && let Some(previous) = current.as_deref() {
        store_snapshot(&mut s.edit, previous, &live);
    }
    let saved = saved_outputs(s, engine);
    let mut restored = false;
    if current.as_deref() != Some(engine) {
        match saved {
            Some(paths) => {
                restored = paths != s.outputs;
                for path in s.outputs.iter().chain(paths.iter()) {
                    paths::set_output_active(&mut s.edit, &path.name, true);
                }
                s.outputs = paths;
            }
            None if save => store_snapshot(&mut s.edit, engine, &live),
            None => {}
        }
    }
    set_text(&mut s.edit, "io.engine.current", Some(engine));
    let names: Vec<&str> = s.outputs.iter().map(|path| path.name.as_str()).collect();
    Ok(json!({"engine":engine,"restored":restored,"outputs":names}))
}

fn route_menu_order(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "setup.io_route_menu_order";
    let order = str_param(p, "order").unwrap_or_default();
    if !ORDERS.contains(&order) {
        return Err(bad(ID, "`order` must be type, width, type_width or width_type"));
    }
    set_text(&mut e.session_mut().edit, ROUTE_ORDER, Some(order));
    Ok(json!({"order":order}))
}

fn current_order(session: &Session) -> String {
    text(&session.edit, ROUTE_ORDER).filter(|order| ORDERS.contains(&order.as_str())).unwrap_or_else(|| "type".into())
}

#[derive(Serialize)]
struct Destination {
    kind: &'static str,
    name: String,
    id: Option<u64>,
    format: String,
    channels: usize,
}

fn destinations(session: &Session) -> Vec<Destination> {
    let mut list = vec![Destination {
        kind: "main",
        name: "Main".into(),
        id: None,
        format: session.main_format().label().to_string(),
        channels: session.main_format().channels(),
    }];
    list.extend(session.busses.iter().map(|bus: &Bus| Destination {
        kind: "bus",
        name: bus.name.clone(),
        id: Some(bus.id.0),
        format: bus.format.label().to_string(),
        channels: bus.format.channels(),
    }));
    list.extend(session.outputs.iter().map(|path| Destination {
        kind: "output",
        name: path.name.clone(),
        id: None,
        format: path.format.label().to_string(),
        channels: path.format.channels(),
    }));
    list
}

fn route_menu(e: &mut Engine, _: &Value) -> Result<Value> {
    let order = current_order(e.session());
    let mut list = destinations(e.session());
    let rank = |kind: &str| match kind {
        "main" => 0,
        "bus" => 1,
        _ => 2,
    };
    match order.as_str() {
        "width" => list.sort_by_key(|d| (d.channels, d.name.clone())),
        "type_width" => list.sort_by_key(|d| (rank(d.kind), d.channels, d.name.clone())),
        "width_type" => list.sort_by_key(|d| (d.channels, rank(d.kind), d.name.clone())),
        _ => list.sort_by_key(|d| (rank(d.kind), d.name.clone(), d.channels)),
    }
    Ok(json!({"order":order,"destinations":list}))
}

#[derive(Serialize)]
struct Overlap {
    first: String,
    second: String,
    channels: Vec<u16>,
}

#[derive(Serialize)]
struct OutOfRange {
    name: String,
    end_channel: usize,
    available_channels: u16,
}

#[derive(Serialize)]
struct MissingOutput {
    track: u64,
    track_name: String,
    name: String,
}

#[derive(Serialize)]
struct UnmappedBus {
    bus: u64,
    name: String,
    fed_by: usize,
}

#[derive(Serialize)]
struct WidthConversion {
    track: u64,
    output: String,
    from: String,
    to: String,
}

/// Everything that would make a path's signal absent or unexpectedly converted.
fn diagnostics(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "setup.io_output_diagnostics";
    let available = match p.get("output_channels") {
        None | Some(Value::Null) => MAX_CHANNELS,
        Some(value) => value
            .as_u64()
            .and_then(|channels| u16::try_from(channels).ok())
            .filter(|channels| *channels <= MAX_CHANNELS)
            .ok_or_else(|| bad(ID, "`output_channels` must be a whole number from 0 to 1024"))?,
    };
    Ok(diagnose(e.session(), available))
}

/// The routing report a session open also returns, so a broken map shows before playback.
pub(super) fn diagnose(session: &Session, available: u16) -> Value {
    let s = session;
    // A contained subpath and an exact share are deliberate; only crossing ranges are reported.
    let mut partial_overlaps = Vec::new();
    for (i, a) in s.outputs.iter().enumerate() {
        for b in s.outputs.iter().skip(i + 1) {
            let (a0, a1) = (usize::from(a.first_channel), channel_end(a));
            let (b0, b1) = (usize::from(b.first_channel), channel_end(b));
            if !straddles((a0, a1), (b0, b1)) {
                continue;
            }
            let shared: Vec<u16> = (a0.max(b0)..a1.min(b1)).map(|channel| channel as u16).collect();
            partial_overlaps.push(Overlap { first: a.name.clone(), second: b.name.clone(), channels: shared });
        }
    }
    let out_of_range: Vec<OutOfRange> = s
        .outputs
        .iter()
        .filter(|path| channel_end(path) > usize::from(available))
        .map(|path| OutOfRange { name: path.name.clone(), end_channel: channel_end(path), available_channels: available })
        .collect();
    let mut missing_outputs = Vec::new();
    let mut width_conversions = Vec::new();
    let mut routed_names = std::collections::BTreeSet::new();
    for track in &s.tracks {
        let routes = std::iter::once(&track.mixer.output).chain(track.mixer.sends.iter().flatten().map(|send| &send.target));
        for route in routes {
            if let Route::Hardware(name) = route {
                routed_names.insert(name.to_lowercase());
                if find_output(s, name).is_none() {
                    missing_outputs.push(MissingOutput { track: track.id.0, track_name: track.name.clone(), name: name.clone() });
                }
            }
        }
        if let Route::Hardware(name) = &track.mixer.output
            && let Some(path) = find_output(s, name)
        {
            let from = match &track.mixer.input {
                Route::Bus(bus) => s.bus(*bus).map(|bus| bus.format),
                _ => Some(track.format),
            };
            if let Some(from) = from
                && from != path.format
            {
                width_conversions.push(WidthConversion {
                    track: track.id.0,
                    output: path.name.clone(),
                    from: from.label().to_string(),
                    to: path.format.label().to_string(),
                });
            }
        }
    }
    let consumers: std::collections::BTreeSet<u64> =
        s.tracks.iter().filter_map(|track| if let Route::Bus(bus) = track.mixer.input { Some(bus.0) } else { None }).collect();
    let unmapped_busses: Vec<UnmappedBus> = s
        .busses
        .iter()
        .filter(|bus| !consumers.contains(&bus.id.0))
        .filter_map(|bus| {
            let fed_by = s
                .tracks
                .iter()
                .filter(|track| {
                    track.mixer.output == Route::Bus(bus.id) || track.mixer.sends.iter().flatten().any(|send| send.target == Route::Bus(bus.id))
                })
                .count();
            (fed_by > 0).then(|| UnmappedBus { bus: bus.id.0, name: bus.name.clone(), fed_by })
        })
        .collect();
    let count = partial_overlaps.len() + out_of_range.len() + missing_outputs.len() + unmapped_busses.len();
    json!({
        "available_channels": available,
        "complete": count == 0,
        "partial_overlaps":partial_overlaps,
        "out_of_range":out_of_range,
        "missing_outputs":missing_outputs,
        "unmapped_busses":unmapped_busses,
        "width_conversions":width_conversions,
        "routed_paths":routed_names.into_iter().collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use soundcraft_model::TrackId;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    fn engine_with_outputs(paths: &[(&str, u16, ChannelFormat)]) -> Engine {
        let mut e = Engine::default();
        let s = e.session_mut();
        s.outputs = paths.iter().map(|(name, first, format)| OutputPath { name: (*name).into(), first_channel: *first, format: *format }).collect();
        e
    }

    fn track_output(e: &Engine, name: &str) -> Route {
        e.session().track_by_name(name).map(|track| track.mixer.output.clone()).unwrap()
    }

    /// Save the session to a per-test directory, so reopening proves what the document keeps.
    fn save(e: &mut Engine, tag: &str) -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("sc-io-{}-{tag}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("session.scraft");
        e.execute("session.save_as", &json!({"path":path})).unwrap();
        path
    }

    fn reopen(path: &Path) -> Engine {
        let mut e = Engine::default();
        e.execute("session.open", &json!({"path":path})).unwrap();
        e
    }

    #[test]
    fn auxiliary_paths_bind_named_hardware_and_reject_conflicting_pairs_atomically() {
        let mut e = Engine::default();
        let output = e.execute("setup.io_auxiliary_routes", &json!({"input":"Test Capture","output":"Test Cue"})).unwrap();
        assert_eq!(output, json!({"input":"Test Capture","output":"Test Cue","first_channel":paths::AUX_FIRST}));
        let inputs = paths::input_paths(&e.session().edit);
        for (name, offset, width) in [("Test Capture", 0, 2), ("Test Capture L", 0, 1), ("Test Capture R", 1, 1)] {
            let path = paths::find_input(&inputs, name).unwrap();
            assert_eq!((path.first_channel, path.channels), (paths::AUX_FIRST + offset, width));
        }
        let cue = e.session().bus_by_name("Test Cue").unwrap();
        assert_eq!(cue.format, ChannelFormat::Stereo);
        assert!(e.session().outputs.iter().any(|path| path.name == cue.name && path.first_channel == paths::AUX_FIRST));
        assert_eq!(e.execute("setup.io_auxiliary_routes", &json!({"input":"Test Capture","output":"Test Cue"})).unwrap(), output);
        assert!(e.execute("setup.io_auxiliary_routes", &json!({"input":"Other capture","output":"Other Cue"})).is_err());
        assert_eq!(e.execute("setup.io_auxiliary_routes", &json!({})).unwrap(), output);
    }

    #[test]
    fn a_duplex_auxiliary_device_can_be_selected_as_hardware_input_and_as_output_bus() {
        let mut e = Engine::default();
        e.execute("setup.io_auxiliary_routes", &json!({"input":"Loop Duplex","output":"Loop Duplex"})).unwrap();
        let track = e.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Stereo take"));
        let bus = e.session().bus_by_name("Loop Duplex").unwrap().id;
        e.execute("track.input", &json!({"tracks":[track],"input":"Loop Duplex","hardware":true})).unwrap();
        e.execute("track.output", &json!({"tracks":[track],"output":"Loop Duplex"})).unwrap();
        let mixer = &e.session().track(track).unwrap().mixer;
        assert_eq!(mixer.input, Route::Hardware("Loop Duplex".into()));
        assert_eq!(mixer.output, Route::Bus(bus));
    }

    #[test]
    fn reordering_paths_keeps_routes_and_survives_reopen() {
        let mut e =
            engine_with_outputs(&[("A 1-2", 0, ChannelFormat::Stereo), ("B 3-4", 2, ChannelFormat::Stereo), ("C 5-6", 4, ChannelFormat::Stereo)]);
        e.execute("track.new", &json!({"rows":[{"name":"Kick"},{"name":"Snare"}]})).unwrap();
        e.execute("track.output", &json!({"tracks":["Kick"],"output":"A 1-2","create_bus":false})).unwrap();
        e.execute("track.output", &json!({"tracks":["Snare"],"output":"C 5-6","create_bus":false})).unwrap();
        let undo = e.undo_history().len();
        let report = e.execute("setup.io_path_reorder", &json!({"name":"C 5-6","to":0})).unwrap();
        assert_eq!(report["order"], json!(["C 5-6", "A 1-2", "B 3-4"]));
        assert_eq!(track_output(&e, "Kick"), Route::Hardware("A 1-2".into()));
        assert_eq!(track_output(&e, "Snare"), Route::Hardware("C 5-6".into()));
        assert_eq!(e.undo_history().len(), undo + 1);
        e.undo();
        assert_eq!(e.session().outputs[0].name, "A 1-2");

        e.execute("setup.io_path_reorder", &json!({"name":"C 5-6","to":0})).unwrap();
        let path = save(&mut e, "reorder");
        let reopened = reopen(&path);
        assert_eq!(reopened.session().outputs[0].name, "C 5-6", "the stored order survives a reopen");
        assert_eq!(track_output(&reopened, "Kick"), Route::Hardware("A 1-2".into()));
        assert_eq!(track_output(&reopened, "Snare"), Route::Hardware("C 5-6".into()));
    }

    #[test]
    fn an_output_reuses_an_existing_matching_bus() {
        let mut e = engine_with_outputs(&[("A 1-2", 0, ChannelFormat::Stereo)]);
        e.execute("setup.io", &json!({"action":"create_bus","name":"Print","format":"stereo"})).unwrap();
        let bus = e.session().bus_by_name("Print").unwrap().id;
        let report = e.execute("setup.io_output_with_bus", &json!({"name":"Print"})).unwrap();
        assert_eq!(report["bus"]["id"].as_u64(), Some(bus.0));
        assert_eq!(e.session().busses.iter().filter(|bus| bus.name == "Print").count(), 1, "the bus is reused, not duplicated");
        let path = e.session().outputs.iter().find(|path| path.name == "Print").unwrap();
        assert_eq!((path.first_channel, path.format), (2, ChannelFormat::Stereo));
        assert!(e.execute("setup.io_output_with_bus", &json!({"name":"Print","format":"5.1"})).is_err());

        let film = e.execute("setup.io_output_with_bus", &json!({"name":"Film","format":"5.1"})).unwrap();
        assert_eq!(film["bus"]["id"].as_u64(), Some(e.session().bus_by_name("Film").unwrap().id.0));
        assert_eq!(e.session().bus_by_name("Film").unwrap().format, ChannelFormat::Surround51);
    }

    #[test]
    fn crossing_ranges_are_refused_while_contained_subpaths_are_allowed() {
        let mut e = engine_with_outputs(&[("A 1-2", 0, ChannelFormat::Stereo)]);
        let wide = e.execute("setup.io_output_automatic", &json!({"name":"Wide","format":"5.1","first_channel":0})).unwrap();
        assert_eq!(wide["first_channel"], 0, "a wider path may contain an existing pair");

        let err = e.execute("setup.io_output_automatic", &json!({"name":"Straddle","first_channel":1})).unwrap_err();
        assert!(err.to_string().contains("cross"), "a stereo pair straddling the pair's edge is refused: {err}");
        assert!(e.execute("setup.io_output_automatic", &json!({"name":"Straddle","first_channel":1,"allow_overlap":true})).is_ok());
        assert!(
            e.execute("setup.io_output_automatic", &json!({"name":"Sub","format":"mono","first_channel":4})).is_ok(),
            "a subpath inside Wide is intended"
        );
        assert!(e.execute("setup.io_output_automatic", &json!({"name":"B","first_channel":6})).is_ok());

        let report = e.execute("setup.io_output_diagnostics", &json!({})).unwrap();
        let overlaps = report["partial_overlaps"].as_array().unwrap();
        assert_eq!(overlaps.len(), 1, "only the crossing pair is reported");
        assert_eq!(overlaps[0]["second"], "Straddle");
        assert_eq!(overlaps[0]["channels"], json!([1]));
    }

    #[test]
    fn automatic_channels_follow_assignments_and_stop_at_capacity() {
        // An eight-channel test interface with its first pair already assigned.
        let mut e = engine_with_outputs(&[("A 1-2", 0, ChannelFormat::Stereo)]);
        let first = e.execute("setup.io_output_automatic", &json!({"name":"B 3-4","available_channels":8})).unwrap();
        assert_eq!(first["first_channel"], 2, "the new pair starts after the assigned pair");
        let next = e.execute("setup.io_output_automatic", &json!({"name":"C 5-6","available_channels":8})).unwrap();
        assert_eq!((next["first_channel"].as_u64(), next["end_channel"].as_u64()), (Some(4), Some(6)));
        let last = e.execute("setup.io_output_automatic", &json!({"name":"D 7-8","available_channels":8})).unwrap();
        assert_eq!((last["first_channel"].as_u64(), last["end_channel"].as_u64()), (Some(6), Some(8)));
        let err = e.execute("setup.io_output_automatic", &json!({"name":"E 9-10","available_channels":8})).unwrap_err();
        assert!(
            err.to_string().contains("no free range of 2 hardware channels below 8"),
            "an eight-channel interface states its capacity instead of wrapping onto channels 9-10: {err}"
        );
        let assigned: Vec<_> = e.session().outputs.iter().map(|path| (path.name.as_str(), path.first_channel)).collect();
        assert_eq!(assigned, [("A 1-2", 0), ("B 3-4", 2), ("C 5-6", 4), ("D 7-8", 6)], "earlier assignments are untouched");

        let mut full = Engine::default();
        full.session_mut().outputs = (0..64_u16)
            .map(|bank| OutputPath { name: format!("Bank {}", bank + 1), first_channel: bank * 16, format: ChannelFormat::Atmos916 })
            .collect();
        let err = full.execute("setup.io_output_automatic", &json!({"name":"Overflow"})).unwrap_err();
        assert!(err.to_string().contains("no free range"), "capacity exhaustion is stated instead of reusing occupied channels: {err}");
    }

    #[test]
    fn defaults_drive_new_paths_and_new_track_routing() {
        let mut e = engine_with_outputs(&[("A 1-2", 0, ChannelFormat::Stereo)]);
        e.execute("track.new", &json!({"name":"Old"})).unwrap();
        let report = e.execute("setup.io_defaults", &json!({"default_format":"5.1"})).unwrap();
        assert_eq!(report["default_format_id"], "5.1");
        e.execute("setup.io", &json!({"action":"create_bus","name":"Wide"})).unwrap();
        assert_eq!(
            e.session().bus_by_name("Wide").unwrap().format,
            ChannelFormat::Surround51,
            "the default width is used for paths that do not name one"
        );
        let created = e.execute("setup.io_output_automatic", &json!({"name":"Film"})).unwrap();
        assert_eq!(created["format_id"], "5.1");

        e.execute("setup.io", &json!({"action":"create_bus","name":"Print","format":"stereo"})).unwrap();
        e.execute("setup.io_defaults", &json!({"new_track_bus":"Print"})).unwrap();
        let print = e.session().bus_by_name("Print").unwrap().id;
        let created = e.execute("track.new", &json!({"rows":[{"name":"Voice 1"},{"name":"Voice 2"}]})).unwrap();
        for id in created["tracks"].as_array().unwrap() {
            let id = TrackId(id.as_u64().unwrap());
            assert_eq!(e.session().track(id).unwrap().mixer.output, Route::Bus(print));
        }
        assert_eq!(track_output(&e, "Old"), Route::Main, "existing tracks are never rerouted");
        let midi = e.execute("track.new", &json!({"kind":"midi","name":"Keys"})).unwrap();
        let midi = TrackId(midi["tracks"][0].as_u64().unwrap());
        assert_ne!(e.session().track(midi).unwrap().mixer.output, Route::Bus(print));
        assert!(e.execute("setup.io_defaults", &json!({"new_track_bus":"Missing"})).is_err());
        e.execute("setup.io_defaults", &json!({"new_track_bus":null,"default_format":null})).unwrap();
        assert_eq!(e.execute("setup.io_defaults", &json!({})).unwrap()["default_format_id"], "Stereo");
    }

    /// A 5.1 session whose named surround monitor is not on the local stereo system: the local pair
    /// is the only path the stereo playback device can carry.
    fn surround_session_missing_its_monitor() -> (Engine, TrackId) {
        let mut e = Engine::default();
        let master = TrackId(e.execute("track.new", &json!({"kind":"master"})).unwrap()["tracks"][0].as_u64().unwrap());
        e.execute("setup.main_format", &json!({"format":"5.1"})).unwrap();
        // The stereo playback device only exposes its local pair; the named 5.1 monitor is absent.
        e.session_mut().outputs = vec![
            OutputPath { name: "Studio 5.1".into(), first_channel: 0, format: ChannelFormat::Surround51 },
            OutputPath { name: "Local 1-2".into(), first_channel: 0, format: ChannelFormat::Stereo },
        ];
        e.execute("track.output", &json!({"tracks":[master],"output":"Studio 5.1","create_bus":false})).unwrap();
        let delivery = TrackId(e.execute("track.new", &json!({"name":"Delivery"})).unwrap()["tracks"][0].as_u64().unwrap());
        e.session_mut().track_mut(delivery).unwrap().format = ChannelFormat::Surround51;
        e.execute("track.output", &json!({"tracks":[delivery],"output":"Studio 5.1","create_bus":false})).unwrap();
        let session = e.session_mut();
        let source = crate::io::add_source(
            session,
            "Centre tone",
            craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.5; 512]] },
            None,
            soundcraft_model::FileFormat::Wav,
        );
        let clip = soundcraft_model::Clip::audio(session.new_clip_id(), "Centre tone", source, 0, 0, 512);
        let tone = TrackId(e.execute("track.new", &json!({"name":"Centre tone"})).unwrap()["tracks"][0].as_u64().unwrap());
        e.session_mut().track_mut(tone).unwrap().playlist_mut().unwrap().clips.push(clip);
        (e, master)
    }

    #[test]
    fn a_dedicated_audition_path_survives_rename_and_reopen() {
        let mut e = engine_with_outputs(&[("Studio 1-2", 0, ChannelFormat::Stereo), ("Cue", 2, ChannelFormat::Mono)]);
        let selected = e.execute("setup.io_audition_output", &json!({"output":"Cue"})).unwrap();
        assert_eq!(selected, json!({"output":"Cue","first_channel":2,"channels":1}));
        e.execute("setup.io", &json!({"action":"rename_output","name":"Cue","new_name":"Cue A"})).unwrap();
        assert_eq!(e.execute("setup.io_audition_output", &json!({})).unwrap()["output"], "Cue A", "the destination follows its renamed path");
        let (bundle, _) = crate::io::session_bundle(e.session()).unwrap();
        let mut reopened = Engine::default();
        crate::io::open_session_bytes(&mut reopened, "Audition path", &bundle).unwrap();
        assert_eq!(reopened.execute("setup.io_audition_output", &json!({})).unwrap(), json!({"output":"Cue A","first_channel":2,"channels":1}));
        assert_eq!(
            reopened.execute("setup.io_audition_output", &json!({"output":null})).unwrap(),
            json!({"output":null,"first_channel":null,"channels":null})
        );
        assert!(reopened.execute("setup.io_audition_output", &json!({"output":"Studio 1-2"})).is_ok());
        assert!(reopened.execute("setup.io_audition_output", &json!({"output":"Missing"})).is_err());
        reopened.execute("setup.io_audition_output", &json!({"output":"Cue A"})).unwrap();
        reopened.execute("setup.io", &json!({"action":"delete_output","name":"Cue A"})).unwrap();
        assert_eq!(
            reopened.execute("setup.io_audition_output", &json!({})).unwrap()["output"],
            Value::Null,
            "deleting the path withdraws the audition instead of leaving a stale destination"
        );
    }

    #[test]
    fn remapping_an_unavailable_surround_monitor_keeps_delivery_and_folds_down_the_monitor() {
        let (mut e, master) = surround_session_missing_its_monitor();
        assert_eq!(e.session().track(master).unwrap().format, ChannelFormat::Surround51);

        let report = e.execute("setup.io_monitor_remap", &json!({"output":"Local 1-2"})).unwrap();
        assert_eq!(report["monitor"], "Local 1-2");
        assert_eq!(report["previous"], "hardware:Studio 5.1");
        assert_eq!(report["conversion"], json!({"from":"5.1","to":"Stereo"}));
        assert_eq!(e.session().track(master).unwrap().mixer.output, Route::Hardware("Local 1-2".into()));
        assert_eq!(track_output(&e, "Delivery"), Route::Hardware("Studio 5.1".into()), "delivery routes are preserved");
        assert_eq!(e.session().main_format(), ChannelFormat::Surround51, "the project output is unchanged");
        assert_eq!(e.session().outputs.len(), 2, "remapping never changes the path list");

        // The monitored pair carries the 5.1 mix folded down: the centre tone is present on both sides.
        let rendered = soundcraft_mix::render_range(e.session(), soundcraft_time::Range::new(0, 512), 128);
        assert_eq!(rendered.len(), 6, "the session still renders its 5.1 output");
        let folded = soundcraft_mix::fold_down_stereo(ChannelFormat::Surround51, &rendered);
        assert_eq!(folded.len(), 2, "the monitored pair carries two channels");
        let peak = |channel: &[f32]| channel.iter().fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
        assert!(peak(&folded[0]) > 0.1 && peak(&folded[1]) > 0.1, "the 5.1 delivery folds down onto both sides of the local pair");

        let restored = e.execute("setup.io_monitor_remap", &json!({"restore":true})).unwrap();
        assert_eq!(restored["monitor"], "hardware:Studio 5.1");
        assert_eq!(e.session().track(master).unwrap().mixer.output, Route::Hardware("Studio 5.1".into()));
        assert!(e.execute("setup.io_monitor_remap", &json!({"restore":true})).is_err());
    }

    #[test]
    fn remapping_the_monitor_path_moves_the_master_and_reports_conversion() {
        let mut e = engine_with_outputs(&[("Studio 1-2", 0, ChannelFormat::Stereo), ("Laptop", 2, ChannelFormat::Mono)]);
        let master = TrackId(e.execute("track.new", &json!({"kind":"master"})).unwrap()["tracks"][0].as_u64().unwrap());
        e.execute("track.new", &json!({"name":"Delivery"})).unwrap();
        e.execute("track.output", &json!({"tracks":["Delivery"],"output":"Studio 1-2","create_bus":false})).unwrap();

        let first = e.execute("setup.io_monitor_remap", &json!({"output":"Studio 1-2"})).unwrap();
        assert!(first["conversion"].is_null(), "a matching local pair needs no conversion");
        let report = e.execute("setup.io_monitor_remap", &json!({"output":"Laptop"})).unwrap();
        assert_eq!(report["monitor"], "Laptop");
        assert_eq!(report["previous"], "hardware:Studio 1-2");
        assert_eq!(report["conversion"], json!({"from":"Stereo","to":"Mono"}));
        assert_eq!(e.session().track(master).unwrap().mixer.output, Route::Hardware("Laptop".into()));
        assert_eq!(track_output(&e, "Delivery"), Route::Hardware("Studio 1-2".into()), "delivery routes are preserved");
        assert_eq!(e.session().outputs.len(), 2, "remapping never changes the path list");

        let restored = e.execute("setup.io_monitor_remap", &json!({"restore":true})).unwrap();
        assert_eq!(restored["monitor"], "hardware:Studio 1-2");
        assert_eq!(e.session().track(master).unwrap().mixer.output, Route::Hardware("Studio 1-2".into()));
        assert!(e.execute("setup.io_monitor_remap", &json!({"restore":true})).is_err());
    }

    #[test]
    fn restoring_output_defaults_identifies_rerouted_tracks() {
        let mut e = engine_with_outputs(&[("Out 1-2", 0, ChannelFormat::Stereo), ("B 3-4", 2, ChannelFormat::Stereo)]);
        e.execute("setup.io", &json!({"action":"create_bus","name":"Verb","format":"stereo"})).unwrap();
        let kick = TrackId(e.execute("track.new", &json!({"rows":[{"name":"Kick"},{"name":"Snare"}]})).unwrap()["tracks"][0].as_u64().unwrap());
        e.execute("track.output", &json!({"tracks":["Kick"],"output":"B 3-4","create_bus":false})).unwrap();
        e.execute("track.output", &json!({"tracks":["Snare"],"output":"Out 1-2","create_bus":false})).unwrap();
        let report = e.execute("setup.io_paths_reset", &json!({})).unwrap();
        assert_eq!(report["rerouted_tracks"], 1);
        assert_eq!(report["rerouted"], json!([kick.0]));
        let s = e.session();
        assert_eq!(s.outputs.len(), 1);
        assert_eq!(s.outputs[0].name, "Out 1-2");
        assert!(s.bus_by_name("Verb").is_some(), "unrelated internal busses remain");
        assert_eq!(track_output(&e, "Kick"), Route::Main);
        assert_eq!(track_output(&e, "Snare"), Route::Main, "the surviving main pair is the default destination");
    }

    #[test]
    fn playback_engines_keep_their_own_hardware_assignments_across_switches() {
        let names = ["Long A", "Long B", "Long C", "Long D", "Long E", "Long F"];
        let mut e: Engine = engine_with_outputs(&names.map(|name| (name, 0, ChannelFormat::Stereo)));
        for (index, path) in e.session_mut().outputs.iter_mut().enumerate() {
            path.first_channel = index as u16 * 2;
        }
        e.execute("setup.io", &json!({"action":"create_bus","name":"Verb","format":"stereo"})).unwrap();
        soundcraft_model::io_paths::set_output_active(&mut e.session_mut().edit, "Long A", false);
        e.execute("setup.io_engine_paths", &json!({"engine":"core_audio"})).unwrap();
        let asio = e.execute("setup.io_engine_paths", &json!({"engine":"asio"})).unwrap();
        assert_eq!(asio["restored"], false);
        e.session_mut().outputs = vec![OutputPath { name: "Interface 1-2".into(), first_channel: 0, format: ChannelFormat::Stereo }];
        e.execute("track.new", &json!({"name":"Kick"})).unwrap();
        e.execute("track.output", &json!({"tracks":["Kick"],"output":"Interface 1-2","create_bus":false})).unwrap();

        let back = e.execute("setup.io_engine_paths", &json!({"engine":"core_audio"})).unwrap();
        assert_eq!(back["restored"], true);
        assert_eq!(e.session().outputs.len(), 6, "a long assignment map is not truncated");
        assert_eq!(e.session().outputs[0].name, "Long A");
        assert!(soundcraft_model::io_paths::output_active(&e.session().edit, "Long A"), "a recalled path starts from a clean active state");
        assert!(e.session().bus_by_name("Verb").is_some(), "logical buses survive an engine switch");
        assert_eq!(track_output(&e, "Kick"), Route::Hardware("Interface 1-2".into()));

        e.execute("setup.io_engine_paths", &json!({"engine":"asio"})).unwrap();
        assert_eq!(e.session().outputs[0].name, "Interface 1-2");
        // Edits made while an engine is current belong to that engine when switching away.
        e.session_mut().outputs.push(OutputPath { name: "Asio 3-4".into(), first_channel: 2, format: ChannelFormat::Stereo });
        e.execute("setup.io_engine_paths", &json!({"engine":"core_audio"})).unwrap();
        e.execute("setup.io_engine_paths", &json!({"engine":"asio"})).unwrap();
        assert_eq!(e.session().outputs.len(), 2, "the asio edit is recalled");
        assert_eq!(e.session().outputs[1].name, "Asio 3-4");
        e.execute("setup.io_engine_paths", &json!({"engine":"core_audio"})).unwrap();
        assert_eq!(e.session().outputs.len(), 6, "the intended map returns on every switch");

        e.execute("setup.io_engine_paths", &json!({"engine":"dante"})).unwrap();
        e.session_mut().outputs.clear();
        e.execute("setup.io_engine_paths", &json!({"engine":"asio"})).unwrap();
        let empty = e.execute("setup.io_engine_paths", &json!({"engine":"dante"})).unwrap();
        assert_eq!(empty["restored"], true);
        assert!(e.session().outputs.is_empty(), "an engine configured with no outputs recalls that state");
    }

    #[test]
    fn the_setup_panel_actions_enforce_the_crossing_rule() {
        let mut e = engine_with_outputs(&[("A 1-2", 0, ChannelFormat::Stereo)]);
        assert!(
            e.execute("setup.io", &json!({"action":"create_output","name":"Cross","first_channel":1})).is_err(),
            "the panel's create action refuses a crossing pair"
        );
        assert!(
            e.execute("setup.io", &json!({"action":"create_output","name":"Sub","format":"mono","first_channel":1})).is_ok(),
            "a contained monopath is allowed"
        );
        assert!(e.execute("setup.io", &json!({"action":"create_output","name":"B 3-4","first_channel":2})).is_ok());
        assert!(
            e.execute("setup.io", &json!({"action":"assign_output","name":"B 3-4","first_channel":1})).is_err(),
            "the panel's move action refuses a crossing move"
        );
        assert!(e.execute("setup.io", &json!({"action":"assign_output","name":"B 3-4","first_channel":1,"allow_overlap":true})).is_ok());
        assert!(
            e.execute("setup.io", &json!({"action":"create_output","name":"Too wide","format":"stereo","first_channel":1023})).is_err(),
            "a path past channel 1024 is refused"
        );
    }

    #[test]
    fn route_menus_order_by_kind_width_or_both() {
        fn names(report: &Value) -> Vec<String> {
            report["destinations"].as_array().unwrap().iter().map(|destination| destination["name"].as_str().unwrap().to_string()).collect()
        }
        let mut e = engine_with_outputs(&[("A 1-2", 0, ChannelFormat::Stereo), ("Wide", 2, ChannelFormat::Surround51)]);
        e.execute("setup.io", &json!({"action":"create_bus","name":"Verb","format":"5.1"})).unwrap();
        e.execute("setup.io", &json!({"action":"create_bus","name":"Cue","format":"mono"})).unwrap();
        let by_type = names(&e.execute("setup.io_route_menu", &json!({})).unwrap());
        e.execute("setup.io_route_menu_order", &json!({"order":"width"})).unwrap();
        let by_width = names(&e.execute("setup.io_route_menu", &json!({})).unwrap());
        e.execute("setup.io_route_menu_order", &json!({"order":"type_width"})).unwrap();
        let by_type_width = names(&e.execute("setup.io_route_menu", &json!({})).unwrap());
        e.execute("setup.io_route_menu_order", &json!({"order":"width_type"})).unwrap();
        let by_width_type = names(&e.execute("setup.io_route_menu", &json!({})).unwrap());

        assert_eq!(by_type, ["Main", "Cue", "Verb", "A 1-2", "Wide"]);
        assert_eq!(by_width, ["Cue", "A 1-2", "Main", "Verb", "Wide"]);
        assert_eq!(by_type_width, ["Main", "Cue", "Verb", "A 1-2", "Wide"]);
        assert_eq!(by_width_type, ["Cue", "Main", "A 1-2", "Verb", "Wide"]);
        for modes in [&by_width, &by_type_width, &by_width_type] {
            let mut sorted = modes.clone();
            sorted.sort();
            assert_eq!(sorted, ["A 1-2", "Cue", "Main", "Verb", "Wide"], "every mode lists the same destinations");
        }
        e.execute("track.new", &json!({"name":"Track"})).unwrap();
        let verb = e.session().bus_by_name("Verb").unwrap().id;
        for mode in ["type", "width", "type_width", "width_type"] {
            e.execute("setup.io_route_menu_order", &json!({"order": mode})).unwrap();
            for (name, route) in [("Wide", Route::Hardware("Wide".into())), ("Verb", Route::Bus(verb)), ("Main", Route::Main)] {
                e.execute("track.output", &json!({"tracks":["Track"],"output":name,"create_bus":false})).unwrap();
                assert_eq!(track_output(&e, "Track"), route, "`{name}` resolves the same in {mode} order");
            }
        }
    }

    #[test]
    fn diagnostics_follow_the_audio_path_and_clear_when_widths_match() {
        let mut e = engine_with_outputs(&[("A 1-2", 0, ChannelFormat::Stereo)]);
        e.execute("track.new", &json!({"rows":[{"name":"Voice"},{"name":"Print","kind":"aux","format":"stereo"}]})).unwrap();
        e.execute("setup.io", &json!({"action":"create_bus","name":"Verb","format":"5.1"})).unwrap();
        e.execute("track.output", &json!({"tracks":["Voice"],"output":"Verb"})).unwrap();
        e.execute("track.output", &json!({"tracks":["Print"],"output":"A 1-2","create_bus":false})).unwrap();
        e.execute("track.input", &json!({"tracks":["Print"],"input":"Verb"})).unwrap();
        let report = e.execute("setup.io_output_diagnostics", &json!({"output_channels": 2})).unwrap();
        assert_eq!(report["width_conversions"][0]["from"], "5.1");
        assert_eq!(report["width_conversions"][0]["to"], "Stereo");
        assert_eq!(report["width_conversions"][0]["output"], "A 1-2");
        assert_eq!(report["unmapped_busses"], json!([]), "the aux input consumes Verb");
        assert_eq!(report["complete"], true);

        e.execute("setup.io_output_automatic", &json!({"name":"Wide","format":"5.1","first_channel":2})).unwrap();
        e.execute("track.output", &json!({"tracks":["Print"],"output":"Wide","create_bus":false})).unwrap();
        let report = e.execute("setup.io_output_diagnostics", &json!({})).unwrap();
        assert_eq!(report["width_conversions"], json!([]), "a matching width clears the conversion");

        e.execute("track.input", &json!({"tracks":["Print"],"input":"none"})).unwrap();
        let report = e.execute("setup.io_output_diagnostics", &json!({})).unwrap();
        assert_eq!(report["unmapped_busses"][0]["name"], "Verb");
        assert_eq!(report["complete"], false);
    }

    #[test]
    fn independent_input_and_output_defaults_drive_named_paths() {
        let mut e = Engine::default();
        e.execute("setup.io_defaults", &json!({"default_input_format":"mono","default_format":"5.1"})).unwrap();
        let report = e.execute("setup.io_defaults", &json!({})).unwrap();
        assert_eq!((report["default_input_format_id"].as_str(), report["default_format_id"].as_str()), (Some("Mono"), Some("5.1")));

        let talk = e.execute("setup.io_inputs", &json!({"action":"create","name":"Talk"})).unwrap();
        assert_eq!(talk["path"]["channels"], 1, "the input default creates a mono input path");
        let music = e.execute("setup.io_inputs", &json!({"action":"create","name":"Music","format":"stereo"})).unwrap();
        assert_eq!(music["path"]["channels"], 2, "an explicit width overrides the input default");
        assert_eq!(music["subpaths"].as_array().unwrap().len(), 2);

        let film = e.execute("setup.io_output_automatic", &json!({"name":"Film"})).unwrap();
        assert_eq!(film["format_id"], "5.1", "the output default creates a wide output path");
        let explicit = e.execute("setup.io_output_automatic", &json!({"name":"Stereo Stem","format":"stereo"})).unwrap();
        assert_eq!(explicit["format_id"], "Stereo", "an explicit output width still wins");
    }

    #[test]
    fn named_input_paths_generate_mono_subpaths_and_delete_as_a_family() {
        let mut e = Engine::default();
        let created = e.execute("setup.io_inputs", &json!({"action":"create","name":"Cam 1-2","format":"stereo"})).unwrap();
        assert_eq!(created["path"]["first_channel"], 0);
        assert_eq!(created["subpaths"].as_array().unwrap().len(), 2);
        let names: Vec<_> = created["subpaths"].as_array().unwrap().iter().map(|path| path["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["Cam 1-2 L", "Cam 1-2 R"]);
        assert_eq!(created["subpaths"][1]["first_channel"], 1);
        assert!(e.execute("setup.io_inputs", &json!({"action":"create","name":"Cam 1-2"})).is_err(), "a duplicate name is refused");
        let track = TrackId(e.execute("track.new", &json!({"name":"Camera"})).unwrap()["tracks"][0].as_u64().unwrap());
        e.execute("track.input", &json!({"tracks":[track.0],"input":"Cam 1-2 L","create_bus":false})).unwrap();

        let removed = e.execute("setup.io_inputs", &json!({"action":"delete","name":"Cam 1-2"})).unwrap();
        assert_eq!(e.session().track(track).unwrap().mixer.input, Route::None, "deleting the path clears tracks that used it");
        assert_eq!(removed["removed"].as_array().unwrap().len(), 3, "the parent and both subpaths go together");
        assert_eq!(e.execute("setup.io_inputs", &json!({"action":"list"})).unwrap()["paths"], json!([]));
    }

    #[test]
    fn output_channel_order_is_a_checked_permutation_of_the_existing_path() {
        let mut e = engine_with_outputs(&[("Six", 0, ChannelFormat::Surround51)]);
        let ordered = e.execute("setup.io_output_order", &json!({"name":"Six","order":[5,4,3,2,1,0]})).unwrap();
        assert_eq!(ordered["channels"], 6);
        assert_eq!(soundcraft_model::io_paths::output_order(&e.session().edit, "Six", 6).unwrap()[0], 5);
        assert!(e.execute("setup.io_output_order", &json!({"name":"Six","order":[0,1]})).is_err(), "a short order is refused");
        assert!(e.execute("setup.io_output_order", &json!({"name":"Six","order":[0,0,2,3,4,5]})).is_err(), "a repeated channel is refused");
    }

    #[test]
    fn output_fanout_and_lower_order_subpath_are_checked_and_saved() {
        let mut e = engine_with_outputs(&[
            ("Program", 0, ChannelFormat::Stereo),
            ("Cue", 2, ChannelFormat::Stereo),
            ("Atmos", 4, ChannelFormat::Ambisonics(3)),
        ]);
        e.execute("track.new", &json!({"name":"Stems"})).unwrap();
        e.execute("mix.send", &json!({"track":"Stems","slot":0,"output":"Program"})).unwrap();
        let fanout = e.execute("setup.io_output_fanout", &json!({"source":"Program","target":"Cue"})).unwrap();
        assert_eq!(fanout["enabled"], true);
        assert!(e.execute("setup.io_output_fanout", &json!({"source":"Program","target":"Atmos"})).is_err(), "a different width is refused");

        let child =
            e.execute("setup.io_output_subpath", &json!({"parent":"Atmos","name":"Atmos First","channels":4,"offset":0,"first_channel":32})).unwrap();
        assert_eq!((child["channels"].as_u64(), child["first_channel"].as_u64()), (Some(4), Some(32)));
        assert_eq!(e.session().outputs.len(), 4, "the subpath is a normal output path");
        assert!(
            e.execute("setup.io_output_subpath", &json!({"parent":"Atmos","name":"Bad","channels":4,"offset":14})).is_err(),
            "the child range must fit"
        );

        let path = save(&mut e, "fanout-subpath");
        let reopened = reopen(&path);
        assert_eq!(soundcraft_model::io_paths::output_fanouts(&reopened.session().edit)[0].target, "Cue");
        let subpaths = soundcraft_model::io_paths::output_subpaths(&reopened.session().edit);
        assert_eq!((subpaths[0].name.as_str(), subpaths[0].channels), ("Atmos First", 4));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn an_output_path_deactivates_and_reactivates_with_its_track_assignments_intact() {
        let mut e = engine_with_outputs(&[("Cue", 0, ChannelFormat::Stereo)]);
        e.execute("track.new", &json!({"rows":[{"name":"Click"},{"name":"Guide"}]})).unwrap();
        for track in ["Click", "Guide"] {
            e.execute("mix.send", &json!({"track":track,"slot":0,"output":"Cue"})).unwrap();
        }
        let before: Vec<_> = e.session().tracks.iter().map(|track| track.mixer.sends[0].as_ref().map(|send| send.target.clone())).collect();
        let off = e.execute("setup.io_output_active", &json!({"name":"cue","active":false})).unwrap();
        assert_eq!((off["name"].as_str(), off["active"].as_bool()), (Some("Cue"), Some(false)));
        assert!(!soundcraft_model::io_paths::output_active(&e.session().edit, "Cue"));
        let after: Vec<_> = e.session().tracks.iter().map(|track| track.mixer.sends[0].as_ref().map(|send| send.target.clone())).collect();
        assert_eq!(before, after, "deactivation never edits the sends");
        e.execute("setup.io", &json!({"action":"rename_output","name":"Cue","new_name":"Cue A"})).unwrap();
        assert!(!soundcraft_model::io_paths::output_active(&e.session().edit, "Cue A"), "the inactive state follows the path name");
        assert!(soundcraft_model::io_paths::output_active(&e.session().edit, "Cue"));
        e.execute("setup.io", &json!({"action":"rename_output","name":"Cue A","new_name":"Cue"})).unwrap();

        let path = save(&mut e, "inactive-path");
        let mut reopened = reopen(&path);
        assert!(!soundcraft_model::io_paths::output_active(&reopened.session().edit, "Cue"));
        assert_eq!(reopened.session().tracks.len(), 2, "both assignments survive reopen");
        reopened.execute("setup.io_output_active", &json!({"name":"Cue"})).unwrap();
        assert!(soundcraft_model::io_paths::output_active(&reopened.session().edit, "Cue"));
        reopened.execute("setup.io", &json!({"action":"delete_output","name":"Cue"})).unwrap();
        assert!(soundcraft_model::io_paths::output_active(&reopened.session().edit, "Cue"), "a deleted path leaves no stale inactive flag");
    }

    #[test]
    fn opening_a_session_reports_its_routing_problems_before_playback() {
        let mut e = engine_with_outputs(&[("A 1-2", 0, ChannelFormat::Stereo)]);
        e.execute("track.new", &json!({"rows":[{"name":"Voice"},{"name":"Print","kind":"aux"}]})).unwrap();
        e.execute("setup.io", &json!({"action":"create_bus","name":"Verb","format":"5.1"})).unwrap();
        e.execute("track.output", &json!({"tracks":["Voice"],"output":"Verb"})).unwrap();
        let path = save(&mut e, "open");
        let mut reopened = Engine::default();
        let report = reopened.execute("session.open", &json!({"path":path})).unwrap();
        assert_eq!(report["io_problems"]["unmapped_busses"][0]["name"], "Verb");
        assert_eq!(report["io_problems"]["complete"], false);
        assert!(reopened.messages.iter().any(|message| message.contains("I/O setup")), "a routing problem is stated before playback");
    }
}
