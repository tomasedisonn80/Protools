//! Shared ordering and name validation for the batch rename preview and command.

use soundcraft_model::{Session, TrackId};
use std::collections::HashSet;

/// Maximum length of a stored track name, in characters.
pub const TRACK_NAME_LIMIT: usize = 64;

/// One proposed rename in session track order.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub struct TrackRename {
    pub track: TrackId,
    pub original: String,
    pub name: String,
}

/// Computes the names without changing the session. An empty base keeps each track's own name.
pub fn numbered(s: &Session, tracks: &[TrackId], base: &str, start: u64, digits: usize) -> Result<Vec<TrackRename>, String> {
    if !(1..=20).contains(&digits) {
        return Err("Number of places must be between 1 and 20".into());
    }
    let selected: HashSet<_> = tracks.iter().copied().collect();
    if selected.is_empty() {
        return Err("Select tracks to rename".into());
    }
    let mut used: HashSet<_> = s.tracks.iter().filter(|track| !selected.contains(&track.id)).map(|track| track.name.clone()).collect();
    let mut renames = Vec::with_capacity(selected.len());
    let base = base.trim();
    for (index, track) in s.tracks.iter().filter(|track| selected.contains(&track.id)).enumerate() {
        let number = start.checked_add(index as u64).ok_or("The track number exceeds the supported range")?;
        let suffix = format!(" {number:0digits$}");
        let stem = if base.is_empty() { track.name.as_str() } else { base };
        let stem: String = stem.chars().take(TRACK_NAME_LIMIT - suffix.len()).collect();
        let name = format!("{}{suffix}", stem.trim_end()).trim_start().to_owned();
        if !used.insert(name.clone()) {
            return Err(format!("A track named `{name}` already exists"));
        }
        renames.push(TrackRename { track: track.id, original: track.name.clone(), name });
    }
    if renames.len() != selected.len() {
        return Err("A selected track is no longer in the session".into());
    }
    Ok(renames)
}
