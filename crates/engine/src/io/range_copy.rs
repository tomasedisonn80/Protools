use crate::edit::{TimeCtx, clip_intersection, rebase_midi_sequence};
use soundcraft_model::Session;
use soundcraft_time::Range;
use std::collections::HashSet;

use super::{native_source, split_source};

/// A standalone editable range at its original session coordinates. Track structure, playlist
/// selection, tempo and timecode stay intact, including clips on inactive playlists.
pub(super) fn copy_range(session: &Session, range: Range) -> Session {
    let mut copy = session.clone();
    let time = TimeCtx::of(session);
    let tick_at = |sample| session.tempo.samples_to_ticks(sample, session.sample_rate);
    let mut clips = HashSet::new();
    for playlist in copy.tracks.iter_mut().flat_map(|track| &mut track.playlists) {
        playlist.clips = playlist
            .clips
            .iter()
            .filter_map(|clip| {
                let kept = clip_intersection(clip, range, time)?;
                if let Some(original) = copy.midi_originals.get_mut(&kept.id.0)
                    && (kept.start != clip.start || kept.end() != clip.end())
                {
                    let begin = tick_at(kept.start);
                    let length = tick_at(kept.end()).saturating_sub(begin);
                    rebase_midi_sequence(original, begin.saturating_sub(tick_at(clip.start)));
                    original.notes.retain(|note| note.start < length);
                    original.ctrls.retain(|control| control.tick < length);
                }
                clips.insert(kept.id);
                Some(kept)
            })
            .collect();
        playlist.sort();
    }
    copy.midi_originals.retain(|id, _| clips.contains(&soundcraft_model::ClipId(*id)));
    copy.edit.selected_clips.retain(|id| clips.contains(id));
    copy.edit.selection = range;
    keep_media(&mut copy);
    copy
}

fn keep_media(copy: &mut Session) {
    let audio: HashSet<_> = copy
        .all_clips()
        .filter_map(|clip| clip.source())
        .chain(copy.tracks.iter().filter_map(|track| track.instrument.as_ref()?.sample))
        .chain(copy.room_tone.iter().map(|tone| tone.source))
        .collect();
    let pictures: HashSet<_> = copy.all_clips().filter_map(|clip| clip.video_source()).collect();
    let removed: Vec<_> = copy.sources.iter().filter(|source| !audio.contains(&source.id)).map(|source| source.id).collect();
    for id in removed {
        copy.pool.remove(id);
        split_source::remove(copy, id);
        native_source::remove(copy, id);
    }
    copy.sources.retain(|source| audio.contains(&source.id));
    copy.videos.retain(|source| pictures.contains(&source.id));
    copy.edit.selected_sources.retain(|id| audio.contains(id));
}
