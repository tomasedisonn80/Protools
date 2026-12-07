//! Named recording input paths and per-output channel orders saved with a session.
//!
//! Both live in `EditState` flags so the shared session format keeps carrying them without a
//! format change. Names are hex-encoded in the key, so a path may contain dots and spaces.

use crate::EditState;

const INPUT_PREFIX: &str = "io.input_path.";
const ORDER_PREFIX: &str = "io.output_order.";
const INACTIVE_OUTPUT_PREFIX: &str = "io.output_inactive.";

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
