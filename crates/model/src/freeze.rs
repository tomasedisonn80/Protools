//! Managed track freeze audio stored with the project without replacing its editable playlist.

use crate::{EditState, Session, SourceId, Track, TrackId};

const PREFIX: &str = "track.freeze.cache.";

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct FreezeCache {
    pub source: SourceId,
    /// Last insert slot represented in the cached audio, inclusive and zero-based.
    pub through: usize,
}

impl FreezeCache {
    pub fn covers(self, slot: usize) -> bool {
        slot <= self.through
    }
}

pub fn cache(session: &Session, track: &Track) -> Option<FreezeCache> {
    if !track.frozen {
        return None;
    }
    let prefix = format!("{PREFIX}{}=", track.id.0);
    parse(session.edit.flags.range(prefix.clone()..).next()?.strip_prefix(&prefix)?)
}

pub fn caches(edit: &EditState) -> impl Iterator<Item = (TrackId, FreezeCache)> + '_ {
    edit.flags.iter().filter_map(|flag| {
        let (track, value) = flag.strip_prefix(PREFIX)?.split_once('=')?;
        Some((TrackId(track.parse().ok()?), parse(value)?))
    })
}

fn parse(value: &str) -> Option<FreezeCache> {
    let (source, through) = value.split_once(':')?;
    let through = through.parse().ok()?;
    (through < crate::INSERT_SLOTS).then_some(FreezeCache { source: SourceId(source.parse().ok()?), through })
}

pub fn set_cache(session: &mut Session, id: TrackId, cache: Option<FreezeCache>) {
    let prefix = format!("{PREFIX}{}=", id.0);
    session.edit.flags.retain(|flag| !flag.starts_with(&prefix));
    if let Some(cache) = cache {
        session.edit.flags.insert(format!("{prefix}{}:{}", cache.source.0, cache.through));
    }
    if let Some(track) = session.track_mut(id) {
        track.frozen = cache.is_some();
    }
}
