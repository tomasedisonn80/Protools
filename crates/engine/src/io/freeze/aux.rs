use super::{Session, TrackId, TrackKind, changed_input, freeze};
use soundcraft_model::{AutoParam, BusId, INSERT_SLOTS, Route, Track, inactive_output_flag, inactive_send_flag, sidechain};
use soundcraft_time::Samples;
use std::collections::BTreeSet;

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Feed {
    track: TrackId,
    bus: BusId,
    /// None is the track's main output. Some selects a send slot.
    send: Option<usize>,
}

pub(super) struct AuxInput {
    buses: BTreeSet<BusId>,
    feeds: BTreeSet<Feed>,
}

impl AuxInput {
    pub(super) fn of(s: &Session, target: &Track, through: usize) -> Option<Self> {
        let Route::Bus(input) = target.mixer.input else { return None };
        s.bus(input)?;
        let mut pending = vec![input];
        pending.extend(keys(s, target, 0..=through));
        let mut result = Self { buses: BTreeSet::new(), feeds: BTreeSet::new() };
        while let Some(bus) = pending.pop() {
            if !result.buses.insert(bus) {
                continue;
            }
            for track in s.tracks.iter().filter(|t| t.id != target.id && !t.inactive && !matches!(t.kind, TrackKind::Vca | TrackKind::Master)) {
                let first = result.feeds.len();
                if track.mixer.output == Route::Bus(bus) && !s.edit.flag(&inactive_output_flag(track.id)) {
                    result.feeds.insert(Feed { track: track.id, bus, send: None });
                }
                for (slot, send) in track.mixer.sends.iter().enumerate() {
                    if send.as_ref().is_some_and(|send| send.target == Route::Bus(bus)) && !s.edit.flag(&inactive_send_flag(track.id, slot)) {
                        result.feeds.insert(Feed { track: track.id, bus, send: Some(slot) });
                    }
                }
                if first == result.feeds.len() {
                    continue;
                }
                let cached = freeze::cache(s, track).filter(|cache| s.pool.contains(cache.source));
                if cached.is_none()
                    && matches!(track.kind, TrackKind::Aux | TrackKind::Folder)
                    && let Route::Bus(input) = track.mixer.input
                {
                    pending.push(input);
                }
                pending.extend(keys(s, track, cached.map_or(0, |cache| cache.through + 1)..=INSERT_SLOTS - 1));
            }
        }
        Some(result)
    }

    pub(super) fn tracks(&self) -> Vec<TrackId> {
        self.feeds.iter().map(|feed| feed.track).collect::<BTreeSet<_>>().into_iter().collect()
    }

    pub(super) fn end(&self, s: &Session) -> Samples {
        self.tracks()
            .into_iter()
            .filter_map(|id| s.track(id))
            .map(|track| {
                freeze::cache(s, track)
                    .and_then(|cache| s.pool.get(cache.source))
                    .map_or_else(|| track.playlist().map_or(0, |playlist| playlist.end()), |audio| audio.frames() as Samples)
            })
            .max()
            .unwrap_or(0)
    }

    /// An aux cache contains its program and key signals as heard through the upstream routing.
    pub(super) fn changed(&self, next: &Self, before: &Session, after: &Session) -> bool {
        self.buses != next.buses
            || self.feeds != next.feeds
            || self.buses.iter().any(|id| before.bus(*id).map(|bus| bus.format) != after.bus(*id).map(|bus| bus.format))
            || self.feeds.iter().any(|feed| feed_changed(before, after, feed))
    }
}

fn keys<'a>(s: &'a Session, track: &'a Track, slots: std::ops::RangeInclusive<usize>) -> impl Iterator<Item = BusId> + 'a {
    sidechain::insert_keys(&s.edit).filter_map(move |(id, slot, bus)| {
        (id == track.id && slots.contains(&slot) && track.mixer.inserts[slot].as_ref().is_some_and(|insert| insert.active && !insert.bypass))
            .then_some(bus)
    })
}

fn feed_changed(before: &Session, after: &Session, feed: &Feed) -> bool {
    let (Some(old), Some(new)) = (before.track(feed.track), after.track(feed.track)) else { return true };
    let (a, b) = (&old.mixer, &new.mixer);
    if changed_input(before, after, old, new, INSERT_SLOTS - 1).is_some()
        || a.mute != b.mute
        || soundcraft_mix::solo_mutes(before, old) != soundcraft_mix::solo_mutes(after, new)
        || soundcraft_model::manual_delay(&before.edit, old.id) != soundcraft_model::manual_delay(&after.edit, new.id)
    {
        return true;
    }
    let send = feed.send.and_then(|slot| a.sends[slot].as_ref());
    if feed.send.is_some_and(|slot| a.sends[slot] != b.sends[slot]) {
        return true;
    }
    let post = send.is_none_or(|send| !send.pre_fader);
    let follows_pan = send.is_none_or(|send| send.follow_main_pan);
    if (post && (a.volume_db != b.volume_db || a.vca != b.vca)) || (follows_pan && (a.pan != b.pan || a.surround != b.surround)) {
        return true;
    }
    let applies = |param: &AutoParam| match param {
        AutoParam::Volume => post,
        AutoParam::Pan(_) => follows_pan,
        AutoParam::Mute => true,
        AutoParam::SendLevel(slot) | AutoParam::SendPan(slot) | AutoParam::SendMute(slot) => feed.send == Some(usize::from(*slot)),
        AutoParam::Plugin { slot, param } => post && *slot == u8::MAX && param == "trim",
    };
    let read = |s: &Session, track: &Track| track.mixer.automation_mode.reads() && !s.edit.flag(soundcraft_model::AUTOMATION_SUSPENDED);
    !old.automation
        .iter()
        .filter(|lane| read(before, old) && applies(&lane.param))
        .eq(new.automation.iter().filter(|lane| read(after, new) && applies(&lane.param)))
}
