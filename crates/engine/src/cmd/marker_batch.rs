//! One label-only edit for numbering a selection of time-based markers.
use super::bad;
use crate::{Engine, Result};
use serde_json::{Value, json};
use soundcraft_model::{MAX_NAME_CHARS, MarkerId, MarkerKind, MemoryLocation, Session};
use soundcraft_time::Range;
use std::collections::{HashMap, HashSet};

const COMMAND: &str = "markers.rename_batch";

pub fn ruler_markers_in_range(s: &Session, ruler: u8, range: Range) -> impl Iterator<Item = &MemoryLocation> {
    s.markers.iter().filter(move |m| m.ruler.max(1) == ruler && m.track.is_none() && m.kind != MarkerKind::None && range.contains(m.start))
}

pub struct MarkerRename {
    pub id: MarkerId,
    pub original: String,
    pub name: String,
}

/// Resolve and label the whole selection before performing an edit. Projection and commit use
/// the same rule, including the tie break for markers at the same sample.
pub fn plan_marker_numbering(s: &Session, ids: &[MarkerId], prefix: &str, start: u32, digits: usize) -> Result<Vec<MarkerRename>> {
    if !(1..=10).contains(&digits) || prefix.chars().any(char::is_control) || prefix.chars().count() > MAX_NAME_CHARS {
        return Err(bad(COMMAND, "use a printable prefix and 1 to 10 digits"));
    }
    let ids: HashSet<_> = ids.iter().copied().collect();
    let mut markers: Vec<_> = s.markers.iter().filter(|m| ids.contains(&m.id) && m.kind != MarkerKind::None).collect();
    if markers.is_empty() || markers.len() != ids.len() {
        return Err(bad(COMMAND, "select existing timed memory locations"));
    }
    markers.sort_unstable_by_key(|m| (m.start, m.number));
    let mut labels = Vec::with_capacity(markers.len());
    for (index, marker) in markers.into_iter().enumerate() {
        let number =
            u32::try_from(index).ok().and_then(|index| start.checked_add(index)).ok_or_else(|| bad(COMMAND, "marker numbering overflows"))?;
        let name = format!("{prefix}{number:0digits$}");
        if name.chars().count() > MAX_NAME_CHARS {
            return Err(bad(COMMAND, "the prefix and number are too long for a marker name"));
        }
        labels.push(MarkerRename { id: marker.id, original: marker.name.clone(), name });
    }
    Ok(labels)
}

pub(super) fn rename(e: &mut Engine, p: &Value) -> Result<Value> {
    let raw = p.get("ids").ok_or_else(|| bad(COMMAND, "`ids` is required"))?;
    let ids: Vec<MarkerId> = serde::Deserialize::deserialize(raw).map_err(|_| bad(COMMAND, "`ids` must be an array of marker IDs"))?;
    let prefix = match p.get("prefix") {
        None => "Marker ",
        Some(value) => value.as_str().ok_or_else(|| bad(COMMAND, "`prefix` must be a string"))?,
    };
    let number = |key, default| match p.get(key) {
        None => Ok(default),
        Some(value) => {
            value.as_u64().and_then(|value| u32::try_from(value).ok()).ok_or_else(|| bad(COMMAND, format!("`{key}` must be a nonnegative integer")))
        }
    };
    let start = number("start_number", 1)?;
    let digits = number("digits", 2)? as usize;
    let labels = plan_marker_numbering(e.session(), &ids, prefix, start, digits)?;
    let mut changed: HashMap<_, _> = labels.into_iter().filter(|label| label.original != label.name).map(|label| (label.id, label.name)).collect();
    let count = changed.len();
    if count > 0 {
        for marker in &mut e.session_mut().markers {
            if let Some(name) = changed.remove(&marker.id) {
                marker.name = name;
            }
        }
    }
    Ok(json!({"renamed": count}))
}
