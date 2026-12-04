//! Imports the links between selected donor folders and tracks.

use super::bad;
use crate::Result;
use serde_json::Value;
use soundcraft_model::{BusId, Route, Session, Track, TrackId, TrackKind};
use std::collections::{BTreeMap, BTreeSet};

const COMMAND: &str = "file.import_session_data";

pub(super) fn requested(params: &Value) -> Result<bool> {
    let Some(value) = params.get("preserve_track_folders") else { return Ok(false) };
    let preserve = value.as_bool().ok_or_else(|| bad(COMMAND, "`preserve_track_folders` must be a boolean"))?;
    if preserve
        && ["destination_track", "track_map", "marker_rulers", "marker_offset", "automation_from", "automation_to"]
            .iter()
            .any(|key| params.get(key).is_some_and(|value| !value.is_null()))
    {
        return Err(bad(COMMAND, "Preserving track folders requires importing new tracks"));
    }
    Ok(preserve)
}

#[derive(Default)]
pub(super) struct FolderImport {
    parents: BTreeMap<TrackId, TrackId>,
    buses: BTreeSet<BusId>,
}

impl FolderImport {
    pub(super) fn capture(picked: &[Track]) -> Result<Self> {
        let selected: BTreeSet<_> = picked.iter().map(|track| track.id).collect();
        if selected.len() != picked.len() {
            return Err(bad(COMMAND, "Choose each donor track once to preserve track folders"));
        }
        let folders: BTreeSet<_> = picked.iter().filter(|track| track.kind == TrackKind::Folder).map(|track| track.id).collect();
        let parents: BTreeMap<_, _> =
            picked.iter().filter_map(|track| track.folder.filter(|folder| folders.contains(folder)).map(|folder| (track.id, folder))).collect();
        // A donor document can contain a cyclic hierarchy. Check before changing the destination.
        let mut unchecked = parents.clone();
        while let Some((&start, _)) = unchecked.first_key_value() {
            let mut track = start;
            let mut chain = BTreeSet::new();
            while let Some(parent) = unchecked.remove(&track) {
                chain.insert(track);
                if chain.contains(&parent) {
                    return Err(bad(COMMAND, "The selected donor folders contain a cycle"));
                }
                track = parent;
            }
        }
        let buses = picked
            .iter()
            .filter(|track| folders.contains(&track.id))
            .filter_map(|track| match track.mixer.input {
                Route::Bus(bus) => Some(bus),
                _ => None,
            })
            .collect();
        Ok(Self { parents, buses })
    }

    pub(super) fn restore(&self, session: &mut Session, tracks: &BTreeMap<TrackId, TrackId>) {
        for (child, parent) in &self.parents {
            if let Some(track) = tracks.get(child).and_then(|id| session.track_mut(*id)) {
                track.folder = tracks.get(parent).copied();
            }
        }
    }

    /// Each selected routing folder gets a destination summing bus distinct from any existing bus.
    pub(super) fn import_buses(&self, session: &mut Session, document: &Session) -> BTreeMap<BusId, BusId> {
        self.buses
            .iter()
            .filter_map(|id| document.bus(*id))
            .map(|bus| {
                let name = crate::cmd::track::unique_folder_bus_name(session, &bus.name, None);
                (bus.id, session.add_bus(&name, bus.format))
            })
            .collect()
    }
}
