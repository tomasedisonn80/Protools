use super::bad;
use crate::Result;
use soundcraft_model::{ClipContent, Session, SourceId, Track, TrackId, TrackKind};
use std::collections::{BTreeMap, HashSet};

const COMMAND: &str = "file.import_session_data";

pub(super) fn validate_target(session: &Session, picked: &[Track], target: TrackId) -> Result<()> {
    let [donor] = picked else { return Err(bad(COMMAND, "Choose one donor track when replacing playlists")) };
    let target = session.track(target).ok_or_else(|| bad(COMMAND, "The destination track is unavailable"))?;
    if !matches!(donor.kind, TrackKind::Audio | TrackKind::Midi | TrackKind::Instrument)
        || donor.kind != target.kind
        || donor.format != target.format
        || donor.playlists.is_empty()
    {
        return Err(bad(COMMAND, "Choose a donor with playlists and a destination of the same audio, MIDI or instrument track type and width"));
    }
    Ok(())
}

pub(super) fn donor_source_ids(tracks: &[Track], include_sampler: bool) -> Vec<SourceId> {
    let mut needed: Vec<_> =
        tracks.iter().flat_map(|track| track.playlists.iter().flat_map(|pl| pl.clips.iter().filter_map(|clip| clip.source()))).collect();
    if include_sampler {
        needed.extend(tracks.iter().filter_map(|track| track.instrument.as_ref()?.sample));
    }
    needed.sort_unstable_by_key(|source| source.0);
    needed.dedup();
    needed
}

pub(super) fn require_audio(needed: usize, imported: usize, missing: &[String]) -> Result<()> {
    if let Some(file) = missing.first() {
        return Err(bad(COMMAND, format!("Donor audio is unavailable: {file}")));
    }
    if imported != needed {
        return Err(bad(COMMAND, "The donor playlists refer to an unavailable audio source"));
    }
    Ok(())
}

/// Give donor clips new IDs, carrying their logical audio references and clip-edit metadata.
pub(super) fn remap_clips(
    session: &mut Session,
    donor: &Session,
    track: &mut Track,
    sources: &BTreeMap<u64, SourceId>,
    names: &mut BTreeMap<u64, u64>,
) {
    for clip in track.playlists.iter_mut().flat_map(|playlist| &mut playlist.clips) {
        let original = clip.id;
        clip.id = session.new_clip_id();
        if let Some(performance) = donor.midi_originals.get(&original.0) {
            session.midi_originals.insert(clip.id.0, performance.clone());
        }
        if let ClipContent::Audio { source, .. } = &mut clip.content
            && let Some(new) = sources.get(&source.0)
        {
            *source = *new;
        }
        clip.auto_name = clip.auto_name.and_then(|key| {
            let scheme = donor.auto_names.get(&key)?;
            Some(*names.entry(key).or_insert_with(|| {
                let (new, id) = (session.alloc(), crate::new_scheme_id(session));
                session.auto_names.insert(new, soundcraft_model::AutoName { id, ..scheme.clone() });
                new
            }))
        });
    }
}

pub(super) fn replace(session: &mut Session, target: TrackId, donor: Track) -> Result<()> {
    let track = session.track_mut(target).ok_or_else(|| bad(COMMAND, "The destination track is unavailable"))?;
    let old = std::mem::replace(&mut track.playlists, donor.playlists);
    track.active_playlist = donor.active_playlist;
    let removed: HashSet<_> = old.into_iter().flat_map(|playlist| playlist.clips.into_iter().map(|clip| clip.id)).collect();
    session.midi_originals.retain(|id, _| !removed.contains(&soundcraft_model::ClipId(*id)));
    session.edit.selected_clips.retain(|id| !removed.contains(id));
    session.edit.selected_tracks = vec![target];
    Ok(())
}
