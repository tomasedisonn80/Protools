//! Additional direct outputs kept alongside the session's primary track output.

use crate::{BusId, EditState, Route, Session, Track, TrackId, TrackKind};
use std::ops::Bound::{Included, Unbounded};

const PREFIX: &str = "mix.direct_output.";

fn track_prefix(track: TrackId) -> String {
    format!("{PREFIX}{}.", track.0)
}

fn parse(value: &str) -> Option<Route> {
    if value == "main" { Some(Route::Main) } else { value.strip_prefix("bus.")?.parse().ok().map(|id| Route::Bus(BusId(id))) }
}

pub fn supports(track: &Track) -> bool {
    track.kind.is_audio_path() && track.kind != TrackKind::Master
}

pub fn additional(edit: &EditState, track: TrackId) -> impl Iterator<Item = Route> + '_ {
    let key = track_prefix(track);
    edit.flags.range((Included(key.clone()), Unbounded)).map_while(move |flag| flag.strip_prefix(&key)).filter_map(parse)
}

pub fn entries(edit: &EditState) -> impl Iterator<Item = (TrackId, Route)> + '_ {
    edit.flags.range::<str, _>((Included(PREFIX), Unbounded)).map_while(|flag| flag.strip_prefix(PREFIX)).filter_map(|flag| {
        let (owner, route) = flag.split_once('.')?;
        Some((TrackId(owner.parse().ok()?), parse(route)?))
    })
}

/// Known audio destinations; the primary assignment is yielded first.
pub fn routes<'a>(session: &'a Session, track: &'a Track) -> impl Iterator<Item = Route> + 'a {
    std::iter::once(track.mixer.output.clone()).chain(additional(&session.edit, track.id).filter(move |route| *route != track.mixer.output)).filter(
        move |route| match route {
            Route::Main => true,
            Route::Bus(bus) => session.bus(*bus).is_some(),
            _ => false,
        },
    )
}

pub fn clear(edit: &mut EditState, track: TrackId) {
    let prefix = track_prefix(track);
    let keys: Vec<_> =
        edit.flags.range::<str, _>((Included(prefix.as_str()), Unbounded)).take_while(|flag| flag.starts_with(&prefix)).cloned().collect();
    for key in keys {
        edit.flags.remove(&key);
    }
}

pub fn set(session: &mut Session, track: TrackId, routes: &[Route]) {
    let Some(owner) = session.track_mut(track) else { return };
    owner.mixer.output = routes.first().cloned().unwrap_or(Route::None);
    clear(&mut session.edit, track);
    let prefix = track_prefix(track);
    for route in routes.iter().skip(1) {
        match route {
            Route::Main => session.edit.set_flag(&format!("{prefix}main"), true),
            Route::Bus(bus) => session.edit.set_flag(&format!("{prefix}bus.{}", bus.0), true),
            _ => {}
        }
    }
}

pub fn remove_bus(edit: &mut EditState, bus: BusId) {
    let suffix = format!(".bus.{}", bus.0);
    edit.flags.retain(|flag| !(flag.starts_with(PREFIX) && flag.ends_with(&suffix)));
}

const PRINTED_MONO: &str = "mix.baked_mono_output.";

pub fn set_printed_mono(edit: &mut EditState, track: TrackId) {
    edit.set_flag(&format!("{PRINTED_MONO}{}", track.0), true);
}

pub fn printed_mono_tracks(edit: &EditState) -> impl Iterator<Item = TrackId> + '_ {
    edit.flags
        .range::<str, _>((Included(PRINTED_MONO), Unbounded))
        .map_while(|flag| flag.strip_prefix(PRINTED_MONO))
        .filter_map(|value| value.parse().ok().map(TrackId))
}
