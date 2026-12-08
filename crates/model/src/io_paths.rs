//! Named recording input paths and per-output channel orders saved with a session.
//!
//! Both live in `EditState` flags so the shared session format keeps carrying them without a
//! format change. Names are hex-encoded in the key, so a path may contain dots and spaces.

use crate::EditState;

const INPUT_PREFIX: &str = "io.input_path.";
const ORDER_PREFIX: &str = "io.output_order.";
const INACTIVE_OUTPUT_PREFIX: &str = "io.output_inactive.";
const FANOUT_PREFIX: &str = "io.output_fanout.";
const SUBPATH_PREFIX: &str = "io.output_subpath.";
const AUDITION_PREFIX: &str = "io.audition_output.";
const MONITOR_PREFIX: &str = "io.monitor_output=";

/// Stable channel pair reserved for an explicitly bound auxiliary endpoint.
pub const AUX_FIRST: u16 = 32;
pub const AUX_WIDTH: u16 = AUX_FIRST + 2;

pub fn auxiliary_endpoint(edit: &EditState, output: bool) -> Option<&str> {
    let prefix = if output { "io.aux_output=" } else { "io.aux_input=" };
    edit.flags.iter().find_map(|key| key.strip_prefix(prefix))
}

pub fn bind_auxiliary_endpoint(edit: &mut EditState, output: bool, name: &str) {
    let prefix = if output { "io.aux_output=" } else { "io.aux_input=" };
    edit.flags.retain(|key| !key.starts_with(prefix));
    edit.flags.insert(format!("{prefix}{name}"));
}

/// A named hardware input path. A parent path and its generated mono subpaths share a name prefix;
/// `parent` is set on each subpath.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputPath {
    pub name: String,
    pub first_channel: u16,
    pub channels: u16,
    pub parent: Option<String>,
}

fn hex(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    for byte in text.as_bytes() {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn unhex(text: &str) -> Option<String> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let mut bytes = Vec::with_capacity(text.len() / 2);
    for pair in text.as_bytes().chunks_exact(2) {
        let pair = std::str::from_utf8(pair).ok()?;
        bytes.push(u8::from_str_radix(pair, 16).ok()?);
    }
    String::from_utf8(bytes).ok()
}

fn input_key(name: &str, first: u16, channels: u16, parent: Option<&str>) -> String {
    let parent = parent.map_or_else(|| "-".to_string(), hex);
    format!("{INPUT_PREFIX}{}.{first}.{channels}.{parent}", hex(name))
}

fn parse_input(key: &str) -> Option<InputPath> {
    let rest = key.strip_prefix(INPUT_PREFIX)?;
    let mut fields = rest.splitn(4, '.');
    let name = unhex(fields.next()?)?;
    let first = fields.next()?.parse().ok()?;
    let channels = fields.next()?.parse().ok()?;
    let parent = fields.next()?;
    let parent = (parent != "-").then(|| unhex(parent)).flatten();
    Some(InputPath { name, first_channel: first, channels, parent })
}

/// Every named input path, parents before their generated subpaths.
pub fn input_paths(edit: &EditState) -> Vec<InputPath> {
    let mut paths: Vec<_> = edit.flags.iter().filter_map(|key| parse_input(key)).collect();
    paths.sort_by_key(|path| (path.parent.is_some(), path.first_channel, path.name.clone()));
    paths
}

pub fn find_input<'a>(paths: &'a [InputPath], name: &str) -> Option<&'a InputPath> {
    paths.iter().find(|path| path.name.eq_ignore_ascii_case(name))
}

/// Save (or replace) one named input path.
pub fn set_input_path(edit: &mut EditState, name: &str, first: u16, channels: u16, parent: Option<&str>) {
    let prefix = format!("{INPUT_PREFIX}{}.", hex(name));
    edit.flags.retain(|key| !key.starts_with(&prefix));
    edit.flags.insert(input_key(name, first, channels, parent));
}

/// Rename one input path. Generated subpaths keep their names but follow the new parent name,
/// so a track routed to the parent or a child resolves the same physical channel afterwards.
pub fn rename_input_path(edit: &mut EditState, old: &str, new: &str) -> Vec<InputPath> {
    let name = new.trim();
    let paths = input_paths(edit);
    let Some(target) = find_input(&paths, old) else { return Vec::new() };
    if name.is_empty()
        || name.chars().count() > 128
        || name.chars().any(char::is_control)
        || paths.iter().any(|path| !path.name.eq_ignore_ascii_case(old) && path.name.eq_ignore_ascii_case(name))
    {
        return Vec::new();
    }
    let mut changed = Vec::new();
    let mut updated = target.clone();
    updated.name = name.to_owned();
    remove_input_path(edit, old);
    set_input_path(edit, &updated.name, updated.first_channel, updated.channels, updated.parent.as_deref());
    changed.push(updated.clone());
    for child in paths.iter().filter(|path| path.parent.as_deref().is_some_and(|parent| parent.eq_ignore_ascii_case(old))) {
        let mut updated = child.clone();
        updated.parent = Some(name.to_owned());
        remove_input_path(edit, &child.name);
        set_input_path(edit, &updated.name, updated.first_channel, updated.channels, updated.parent.as_deref());
        changed.push(updated);
    }
    crate::preamp::rename_input(edit, old, name);
    changed
}

/// Remove a path and any generated subpaths that name it as their parent.
pub fn remove_input_path(edit: &mut EditState, name: &str) -> Vec<InputPath> {
    let belongs =
        |path: &InputPath| path.name.eq_ignore_ascii_case(name) || path.parent.as_deref().is_some_and(|parent| parent.eq_ignore_ascii_case(name));
    let removed: Vec<_> = input_paths(edit).into_iter().filter(|path| belongs(path)).collect();
    let keys: Vec<_> = edit
        .flags
        .iter()
        .filter_map(|key| parse_input(key).map(|path| (key.clone(), path)))
        .filter(|(_, path)| belongs(path))
        .map(|(key, _)| key)
        .collect();
    for key in keys {
        edit.flags.remove(&key);
    }
    removed
}

fn order_key(name: &str, order: &[u16]) -> String {
    let order = order.iter().map(u16::to_string).collect::<Vec<_>>().join(",");
    format!("{ORDER_PREFIX}{}.{order}", hex(name))
}

/// The physical position of each logical output channel, or `None` for the natural order.
pub fn output_order(edit: &EditState, name: &str, channels: usize) -> Option<Vec<usize>> {
    let prefix = format!("{ORDER_PREFIX}{}.", hex(name));
    let key = edit.flags.iter().find(|key| key.starts_with(&prefix))?;
    let values: Vec<usize> = key.strip_prefix(&prefix)?.split(',').map(str::parse).collect::<Result<_, _>>().ok()?;
    if values.len() != channels {
        return None;
    }
    let mut sorted = values.clone();
    sorted.sort_unstable();
    (sorted == (0..channels).collect::<Vec<_>>()).then_some(values)
}

/// An output pair that also feeds another physical output pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputFanout {
    pub source: String,
    pub target: String,
}

/// A lower-order channel range under a wider parent output path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputSubpath {
    pub name: String,
    pub parent: String,
    pub offset: u16,
    pub channels: u16,
}

fn fanout_key(source: &str, target: &str) -> String {
    format!("{FANOUT_PREFIX}{}.{}", hex(source), hex(target))
}

fn parse_fanout(key: &str) -> Option<OutputFanout> {
    let rest = key.strip_prefix(FANOUT_PREFIX)?;
    let (source, target) = rest.split_once('.')?;
    Some(OutputFanout { source: unhex(source)?, target: unhex(target)? })
}

/// Every additional physical destination bound to an output path.
pub fn output_fanouts(edit: &EditState) -> Vec<OutputFanout> {
    let mut fanouts: Vec<_> = edit.flags.iter().filter_map(|key| parse_fanout(key)).collect();
    fanouts.sort_by_key(|fanout| (fanout.source.to_lowercase(), fanout.target.to_lowercase()));
    fanouts
}

pub fn set_output_fanout(edit: &mut EditState, source: &str, target: &str, enabled: bool) {
    let key = fanout_key(source, target);
    if enabled {
        edit.flags.insert(key);
    } else {
        edit.flags.remove(&key);
    }
}

fn subpath_key(subpath: &OutputSubpath) -> String {
    format!("{SUBPATH_PREFIX}{}.{}.{}.{}", hex(&subpath.name), hex(&subpath.parent), subpath.offset, subpath.channels)
}

fn parse_subpath(key: &str) -> Option<OutputSubpath> {
    let rest = key.strip_prefix(SUBPATH_PREFIX)?;
    let mut fields = rest.splitn(4, '.');
    let name = unhex(fields.next()?)?;
    let parent = unhex(fields.next()?)?;
    let offset = fields.next()?.parse().ok()?;
    let channels = fields.next()?.parse().ok()?;
    Some(OutputSubpath { name, parent, offset, channels })
}

pub fn output_subpaths(edit: &EditState) -> Vec<OutputSubpath> {
    let mut subpaths: Vec<_> = edit.flags.iter().filter_map(|key| parse_subpath(key)).collect();
    subpaths.sort_by_key(|subpath| (subpath.parent.to_lowercase(), subpath.offset, subpath.name.clone()));
    subpaths
}

/// Replace the channel range recorded for one child path.
pub fn set_output_subpath(edit: &mut EditState, name: &str, parent: &str, offset: u16, channels: u16) {
    let prefix = format!("{SUBPATH_PREFIX}{}.", hex(name));
    edit.flags.retain(|key| !key.starts_with(&prefix));
    let subpath = OutputSubpath { name: name.to_owned(), parent: parent.to_owned(), offset, channels };
    edit.flags.insert(subpath_key(&subpath));
}

/// A dedicated preview path for auditions. The name is resolved against the session's paths when the
/// preview starts, so a missing path falls back to the main output instead of silencing audition.
pub fn audition_output_name(edit: &EditState) -> Option<&str> {
    edit.flags.iter().find_map(|key| key.strip_prefix(AUDITION_PREFIX)).filter(|name| !name.is_empty())
}

pub fn set_audition_output(edit: &mut EditState, name: Option<&str>) {
    edit.flags.retain(|key| !key.starts_with(AUDITION_PREFIX));
    if let Some(name) = name.filter(|name| !name.is_empty()) {
        edit.flags.insert(format!("{AUDITION_PREFIX}{name}"));
    }
}

/// The local destination of the main monitor feed, independent of delivery paths.
pub fn monitor_output_name(edit: &EditState) -> Option<&str> {
    edit.flags.iter().find_map(|key| key.strip_prefix(MONITOR_PREFIX)).filter(|name| !name.is_empty())
}

pub fn set_monitor_output(edit: &mut EditState, name: Option<&str>) {
    edit.flags.retain(|key| !key.starts_with(MONITOR_PREFIX));
    if let Some(name) = name.filter(|name| !name.is_empty()) {
        edit.flags.insert(format!("{MONITOR_PREFIX}{name}"));
    }
}

/// Keep fanout and subpath names attached to their paths when a path is renamed.
pub fn rename_output_links(edit: &mut EditState, old: &str, new: &str) {
    if audition_output_name(edit).is_some_and(|name| name.eq_ignore_ascii_case(old)) {
        set_audition_output(edit, Some(new));
    }
    if monitor_output_name(edit).is_some_and(|name| name.eq_ignore_ascii_case(old)) {
        set_monitor_output(edit, Some(new));
    }
    let fanouts = output_fanouts(edit);
    let subpaths = output_subpaths(edit);
    let keys: Vec<_> = edit.flags.iter().filter(|key| key.starts_with(FANOUT_PREFIX) || key.starts_with(SUBPATH_PREFIX)).cloned().collect();
    for key in keys {
        edit.flags.remove(&key);
    }
    for mut fanout in fanouts {
        if fanout.source.eq_ignore_ascii_case(old) {
            fanout.source = new.to_owned();
        }
        if fanout.target.eq_ignore_ascii_case(old) {
            fanout.target = new.to_owned();
        }
        edit.flags.insert(fanout_key(&fanout.source, &fanout.target));
    }
    for mut subpath in subpaths {
        if subpath.name.eq_ignore_ascii_case(old) {
            subpath.name = new.to_owned();
        }
        if subpath.parent.eq_ignore_ascii_case(old) {
            subpath.parent = new.to_owned();
        }
        edit.flags.insert(subpath_key(&subpath));
    }
}

/// Drop every destination link that names a removed output path.
pub fn remove_output_links(edit: &mut EditState, name: &str) {
    if audition_output_name(edit).is_some_and(|audition| audition.eq_ignore_ascii_case(name)) {
        set_audition_output(edit, None);
    }
    if monitor_output_name(edit).is_some_and(|monitor| monitor.eq_ignore_ascii_case(name)) {
        set_monitor_output(edit, None);
    }
    let keys: Vec<_> = edit
        .flags
        .iter()
        .filter(|key| {
            parse_fanout(key).is_some_and(|fanout| fanout.source.eq_ignore_ascii_case(name) || fanout.target.eq_ignore_ascii_case(name))
                || parse_subpath(key).is_some_and(|subpath| subpath.name.eq_ignore_ascii_case(name) || subpath.parent.eq_ignore_ascii_case(name))
        })
        .cloned()
        .collect();
    for key in keys {
        edit.flags.remove(&key);
    }
}

/// A path is active unless its deactivation flag is present. The assignment names stay on every
/// track, so reactivating the path restores its audio without any routing edits.
pub fn output_active(edit: &EditState, name: &str) -> bool {
    !edit.flags.contains(&format!("{INACTIVE_OUTPUT_PREFIX}{}", hex(name)))
}

pub fn set_output_active(edit: &mut EditState, name: &str, active: bool) {
    let key = format!("{INACTIVE_OUTPUT_PREFIX}{}", hex(name));
    if active {
        edit.flags.remove(&key);
    } else {
        edit.flags.insert(key);
    }
}

/// Save a full permutation of an output path's channels. The natural order clears the entry.
pub fn set_output_order(edit: &mut EditState, name: &str, order: &[u16]) {
    let prefix = format!("{ORDER_PREFIX}{}.", hex(name));
    edit.flags.retain(|key| !key.starts_with(&prefix));
    if order.iter().enumerate().all(|(index, channel)| usize::from(*channel) == index) {
        return;
    }
    edit.flags.insert(order_key(name, order));
}

/// Drop orders for a path that no longer exists.
pub fn remove_output_order(edit: &mut EditState, name: &str) {
    let prefix = format!("{ORDER_PREFIX}{}.", hex(name));
    edit.flags.retain(|key| !key.starts_with(&prefix));
}

pub fn clear_output_orders(edit: &mut EditState) {
    edit.flags.retain(|key| !key.starts_with(ORDER_PREFIX));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_paths_round_trip_names_with_dots_and_subpaths() {
        let mut edit = EditState::default();
        set_input_path(&mut edit, "Studio 1-2", 0, 2, None);
        set_input_path(&mut edit, "Studio 1-2 L", 0, 1, Some("Studio 1-2"));
        let paths = input_paths(&edit);
        assert_eq!(paths.len(), 2);
        assert_eq!(paths[0], InputPath { name: "Studio 1-2".into(), first_channel: 0, channels: 2, parent: None });
        assert_eq!(find_input(&paths, "studio 1-2 l").unwrap().first_channel, 0);
        let removed = remove_input_path(&mut edit, "studio 1-2");
        assert_eq!(removed.len(), 2, "the parent and its subpath go together regardless of name case");
        assert!(input_paths(&edit).is_empty());
    }

    #[test]
    fn output_fanouts_and_subpaths_survive_rename_and_are_removed_with_their_paths() {
        let mut edit = EditState::default();
        set_output_fanout(&mut edit, "Main", "Cue", true);
        set_output_subpath(&mut edit, "Atmos First", "Atmos", 0, 4);
        assert_eq!(output_fanouts(&edit), [OutputFanout { source: "Main".into(), target: "Cue".into() }]);
        assert_eq!(output_subpaths(&edit), [OutputSubpath { name: "Atmos First".into(), parent: "Atmos".into(), offset: 0, channels: 4 }]);
        rename_output_links(&mut edit, "Main", "Program");
        rename_output_links(&mut edit, "Atmos", "Bed");
        assert_eq!(output_fanouts(&edit)[0].source, "Program");
        assert_eq!(output_subpaths(&edit)[0].parent, "Bed");
        remove_output_links(&mut edit, "Program");
        assert!(output_fanouts(&edit).is_empty());
        remove_output_links(&mut edit, "Bed");
        assert!(output_subpaths(&edit).is_empty());
    }

    #[test]
    fn output_order_requires_a_permutation_of_the_path_width() {
        let mut edit = EditState::default();
        assert_eq!(output_order(&edit, "Film", 6), None);
        set_output_order(&mut edit, "Film", &[2, 0, 1, 3, 5, 4]);
        assert_eq!(output_order(&edit, "Film", 6), Some(vec![2, 0, 1, 3, 5, 4]));
        assert_eq!(output_order(&edit, "Film", 4), None, "a stale width is ignored");
        set_output_order(&mut edit, "Film", &[0, 1, 2, 3, 4, 5]);
        assert_eq!(output_order(&edit, "Film", 6), None, "the natural order has no entry");
    }
}
