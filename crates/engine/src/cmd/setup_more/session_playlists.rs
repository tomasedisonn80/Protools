use super::bad;
use crate::Result;
use soundcraft_model::{Clip, ClipContent, ClipId, Session, SourceId, Track, TrackId};
use soundcraft_time::{MAX_POSITION, Range};
use std::collections::{BTreeMap, HashSet};

const COMMAND: &str = "file.import_session_data";

pub(super) fn donor_source_ids(tracks: &[Track], clips: bool, inserts: bool, include_sampler: bool) -> Vec<SourceId> {
    let mut needed = Vec::new();
    if clips {
        needed.extend(tracks.iter().flat_map(|track| track.playlists.iter().flat_map(|pl| pl.clips.iter().filter_map(|clip| clip.source()))));
    }
    if inserts {
        needed.extend(tracks.iter().flat_map(|track| track.mixer.inserts.iter().flatten().filter_map(|insert| insert.sample)));
    }
    if include_sampler {
        needed.extend(tracks.iter().filter_map(|track| track.instrument.as_ref()).flat_map(soundcraft_model::drum_samples::instrument_sources));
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

pub(super) fn replace(session: &mut Session, target: TrackId, donor: &mut Track) -> Result<()> {
    let track = session.track_mut(target).ok_or_else(|| bad(COMMAND, "The destination track is unavailable"))?;
    let old = std::mem::replace(&mut track.playlists, std::mem::take(&mut donor.playlists));
    track.active_playlist = donor.active_playlist;
    let removed = old.into_iter().flat_map(|playlist| playlist.clips.into_iter().map(|clip| clip.id)).collect();
    forget_removed(session, &removed);
    Ok(())
}

fn forget_removed(session: &mut Session, removed: &HashSet<ClipId>) {
    session.midi_originals.retain(|id, _| !removed.contains(&ClipId(*id)));
    session.edit.selected_clips.retain(|id| !removed.contains(id));
}

/// Only the active donor playlist participates in an overlay, including when loading media.
pub(super) fn keep_active(donor: &mut Track) -> Result<()> {
    let active = donor.playlists.drain(..).nth(donor.active_playlist).ok_or_else(|| bad(COMMAND, "The donor has no active playlist"))?;
    if active.clips.is_empty() {
        return Err(bad(COMMAND, "The donor's active playlist is empty"));
    }
    donor.playlists.push(active);
    donor.active_playlist = 0;
    Ok(())
}

/// Union the incoming clip spans so the incoming clips and their crossfades are kept together.
fn covered_ranges(clips: &[Clip]) -> Vec<Range> {
    let mut spans: Vec<_> = clips.iter().map(Clip::range).collect();
    spans.sort_unstable_by_key(|span| span.start);
    let mut covered: Vec<Range> = Vec::new();
    for span in spans {
        if let Some(last) = covered.last_mut()
            && last.end >= span.start
        {
            last.end = last.end.max(span.end);
        } else {
            covered.push(span);
        }
    }
    covered
}

pub(super) fn overlay(session: &mut Session, target: TrackId, donor: &mut Track) -> Result<()> {
    let incoming = donor.playlist_mut().ok_or_else(|| bad(COMMAND, "The donor has no active playlist"))?;
    let covered = covered_ranges(&incoming.clips);
    if covered.iter().any(|span| span.start < -MAX_POSITION || span.end > MAX_POSITION) {
        return Err(bad(COMMAND, "The donor playlist extends beyond the destination timeline"));
    }
    let overlapping = |clip: &Clip| covered.get(covered.partition_point(|span| span.end <= clip.start)).filter(|span| span.start < clip.end());
    let destination = session.track(target).and_then(Track::playlist).ok_or_else(|| bad(COMMAND, "The destination has no active playlist"))?;
    if destination.clips.iter().any(|clip| crate::edit::locked(clip) && overlapping(clip).is_some()) {
        return Err(bad(COMMAND, crate::edit::LOCKED_IN_RANGE));
    }

    let cuts: Vec<_> = covered.iter().flat_map(|span| [span.start, span.end]).collect();
    crate::edit::separate_at_points(session, target, &cuts);
    let destination =
        session.track_mut(target).and_then(Track::playlist_mut).ok_or_else(|| bad(COMMAND, "The destination has no active playlist"))?;
    let mut removed = HashSet::new();
    destination.clips.retain(|clip| {
        if overlapping(clip).is_some() {
            removed.insert(clip.id);
            false
        } else {
            true
        }
    });
    destination.clips.append(&mut incoming.clips);
    destination.sort();
    forget_removed(session, &removed);
    Ok(())
}
