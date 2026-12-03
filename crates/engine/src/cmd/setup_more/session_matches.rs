use super::{bad, import_session_sources, load_import_document, session_attributes::Selection, session_placement, session_playlists};
use crate::{Engine, Result};
use serde_json::{Value, json};
use soundcraft_model::{Session, Track, TrackId, TrackKind};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

const PREVIEW: &str = "file.session_import_matches";
const IMPORT: &str = "file.import_session_data";

fn supports_playlists(track: &Track) -> bool {
    matches!(track.kind, TrackKind::Audio | TrackKind::Midi | TrackKind::Instrument) && !track.playlists.is_empty()
}

pub(super) fn preview(engine: &mut Engine, params: &Value) -> Result<Value> {
    let (_, document) = load_import_document(params, PREVIEW)?;
    let mut by_name: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for track in engine.session().tracks.iter().filter(|track| supports_playlists(track)) {
        by_name.entry(track.name.to_lowercase()).or_default().push(track);
    }
    let rows: Vec<_> = document
        .tracks
        .iter()
        .filter(|track| supports_playlists(track))
        .map(|source| {
            let key = source.name.to_lowercase();
            let compatible: Vec<_> = by_name
                .get(&key)
                .into_iter()
                .flatten()
                .copied()
                .filter(|target| source.kind == target.kind && source.format == target.format)
                .collect();
            let exact: Vec<_> = compatible.iter().copied().filter(|target| target.name == source.name).collect();
            let has_exact = !exact.is_empty();
            let targets = if has_exact { exact } else { compatible };
            let status = match targets.len() {
                0 => "unmatched",
                1 if has_exact => "exact",
                1 => "approximate",
                _ => "ambiguous",
            };
            let candidates: Vec<_> = targets.into_iter().map(|track| json!({"id": track.id, "name": track.name})).collect();
            json!({"source": source.id, "name": source.name, "status": status, "candidates": candidates})
        })
        .collect();
    Ok(json!({"matches": rows}))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct TrackMatch {
    source: TrackId,
    destination: TrackId,
}

fn approved(params: &Value) -> Result<Vec<TrackMatch>> {
    if params.get("tracks").is_some() || params.get("destination_track").is_some() {
        return Err(bad(IMPORT, "Use the approved track map or an individual track selection"));
    }
    let mappings: Vec<TrackMatch> =
        serde_json::from_value(params["track_map"].clone()).map_err(|_| bad(IMPORT, "Track maps need source and destination track IDs"))?;
    if mappings.is_empty() {
        return Err(bad(IMPORT, "Approve at least one track match"));
    }
    let mut sources = HashSet::new();
    let mut destinations = HashSet::new();
    for row in &mappings {
        if !sources.insert(row.source) || !destinations.insert(row.destination) {
            return Err(bad(IMPORT, "A source and destination can each appear in only one approved match"));
        }
    }
    Ok(mappings)
}

pub(super) fn import(engine: &mut Engine, params: &Value, document: &Session, path: &Path, link: bool) -> Result<Value> {
    let mappings = approved(params)?;
    let attributes = Selection::from_request(params, mappings.first().map(|row| row.destination))?
        .ok_or_else(|| bad(IMPORT, "Choose the track attributes to import"))?;
    let mut donors = Vec::with_capacity(mappings.len());
    let mut targets = Vec::with_capacity(mappings.len());
    for row in mappings {
        let mut donor = document.track(row.source).cloned().ok_or_else(|| bad(IMPORT, "An approved donor track is unavailable"))?;
        attributes.prepare(engine.session(), std::slice::from_mut(&mut donor), Some(row.destination))?;
        donors.push(donor);
        targets.push(row.destination);
    }
    if attributes.clips {
        session_placement::map_tracks(&mut donors, document, engine.session(), params, false)?;
    } else if params.get("timecode_mapping").is_some() || params.get("destination_timecode").is_some() {
        return Err(bad(IMPORT, "Select clips to apply timecode mapping"));
    }
    let needed = session_playlists::donor_source_ids(&donors, attributes.clips, attributes.inserts, false);
    let session = engine.session_mut();
    let (media, missing) = import_session_sources(session, document, path, &needed, link)?;
    session_playlists::require_audio(needed.len(), media.len(), &missing)?;
    let tracks = attributes.apply(session, document, donors, &targets, &media)?;
    Ok(json!({"tracks": tracks, "sources": media.len(), "missing": missing}))
}
