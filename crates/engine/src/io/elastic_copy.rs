//! Reconstructible media in portable copies, keyed by the existing derived source ID.
use craft_audio::AudioBuffer;
use soundcraft_model::{ClipId, Session, SourceAudio, SourceId};
use std::collections::BTreeMap;
use std::sync::Arc;

const PREFIX: &str = "elastic.portable_render.";

pub(super) fn sources(session: &Session) -> BTreeMap<SourceId, ClipId> {
    session
        .edit
        .flags
        .range(PREFIX.to_owned()..)
        .take_while(|flag| flag.starts_with(PREFIX))
        .filter_map(|flag| {
            let (source, clip) = flag.strip_prefix(PREFIX)?.split_once('=')?;
            Some((SourceId(source.parse().ok()?), ClipId(clip.parse().ok()?)))
        })
        .collect()
}

pub(super) fn omit_equivalent_renders(session: &mut Session) -> usize {
    let mut matched = BTreeMap::new();
    for track in &session.tracks {
        for clip in track.playlists.iter().flat_map(|playlist| &playlist.clips) {
            if !crate::cmd::clip_warp::has_rendered_warp(session, clip.id) {
                continue;
            }
            let Some(source) = clip.source().filter(|source| !matched.contains_key(source)) else { continue };
            let Some(existing) = session.pool.get(source) else { continue };
            if crate::cmd::clip_warp::regenerate_media(session, clip, source, track.elastic.as_deref())
                .is_ok_and(|rebuilt| same_audio(&existing.buffer, &rebuilt))
            {
                matched.insert(source, clip.id);
            }
        }
    }
    for (&source, &clip) in &matched {
        session.edit.flags.insert(format!("{PREFIX}{}={}", source.0, clip.0));
    }
    for entry in session.sources.iter_mut().filter(|entry| matched.contains_key(&entry.id)) {
        entry.path = format!("Audio Files/Warp-{}.wav", entry.id.0);
        entry.unsaved = false;
    }
    matched.len()
}

fn same_audio(original: &AudioBuffer, rebuilt: &AudioBuffer) -> bool {
    original.sample_rate == rebuilt.sample_rate
        && original.channels.len() == rebuilt.channels.len()
        && original
            .channels
            .iter()
            .zip(&rebuilt.channels)
            .all(|(a, b)| a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits()))
}

pub(super) fn regenerate(session: &mut Session, deferred: BTreeMap<SourceId, ClipId>, missing: &mut Vec<String>) {
    for (source, clip_id) in deferred {
        let restored = session.tracks.iter().find_map(|track| {
            let clip = track.playlists.iter().flat_map(|playlist| &playlist.clips).find(|clip| clip.id == clip_id)?;
            Some(crate::cmd::clip_warp::regenerate_media(session, clip, source, track.elastic.as_deref()))
        });
        let Some(entry) = session.sources.iter_mut().find(|entry| entry.id == source) else { continue };
        match restored {
            Some(Ok(audio)) if audio.frames() as u64 == entry.frames && audio.num_channels() == entry.channels => {
                entry.unsaved = true;
                session.pool.insert(source, Arc::new(SourceAudio::new(audio)));
                session.edit.flags.remove(&format!("{PREFIX}{}={}", source.0, clip_id.0));
            }
            _ => missing.push(format!("{}: could not regenerate Elastic audio from its saved Warp map", entry.name)),
        }
    }
}
