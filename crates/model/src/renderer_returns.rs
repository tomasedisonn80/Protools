//! Individually named renderer outputs wired into the session's capture device.
//! Stable return IDs are stored in track routes, independently of names and online state.
use crate::{ChannelFormat, EditState, Route, Session, Track, TrackKind};
use std::ops::Bound::{Included, Unbounded};

pub const PREFIX: &str = "renderer.return.profile.";
const ROUTE: &str = "renderer.return/";
pub const MAX_FEEDS: u16 = 32;
pub const MAX_CAPTURE_CHANNELS: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Feed<'a> {
    pub id: u16,
    pub name: &'a str,
    pub format: ChannelFormat,
    /// First zero-based device input channel, in renderer speaker order.
    pub first: u16,
    pub online: bool,
}

impl Feed<'_> {
    pub fn valid(self) -> bool {
        (1..=MAX_FEEDS).contains(&self.id)
            && !self.name.is_empty()
            && self.name == self.name.trim()
            && self.name.len() <= 128
            && !self.name.chars().any(char::is_control)
            && (2..=16).contains(&self.format.channels())
            && usize::from(self.first) + self.format.channels() <= MAX_CAPTURE_CHANNELS
    }

    pub fn span(self) -> std::ops::Range<usize> {
        let first = usize::from(self.first);
        first..first + self.format.channels()
    }
}

pub fn feeds(edit: &EditState) -> impl Iterator<Item = Feed<'_>> + '_ {
    edit.flags.range::<str, _>((Included(PREFIX), Unbounded)).map_while(|flag| flag.strip_prefix(PREFIX)).filter_map(|key| {
        let (route, description) = key.split_once('=')?;
        let mut parts = route.split('.');
        let id = parts.next()?.parse().ok()?;
        let first = parts.next()?.parse().ok()?;
        let online = match parts.next()? {
            "1" => true,
            "0" => false,
            _ => return None,
        };
        if parts.next().is_some() {
            return None;
        }
        let (format, name) = description.split_once('|')?;
        let format = ChannelFormat::from_id(format)?;
        let feed = Feed { id, name, format, first, online };
        feed.valid().then_some(feed)
    })
}

pub fn store(edit: &mut EditState, feed: Feed<'_>) {
    let prefix = format!("{PREFIX}{}.", feed.id);
    edit.flags.retain(|flag| !flag.starts_with(&prefix));
    if feed.valid() {
        edit.flags.insert(format!("{prefix}{}.{}={}|{}", feed.first, u8::from(feed.online), feed.format.label(), feed.name));
    }
}

pub fn route(id: u16) -> Route {
    Route::Hardware(format!("{ROUTE}{id}"))
}

/// Reserved even when the profile is missing or invalid. Never fall back to hardware input 1.
pub fn is_return(route: &Route) -> bool {
    matches!(route, Route::Hardware(name) if name.starts_with(ROUTE))
}

pub fn id(route: &Route) -> Option<u16> {
    let Route::Hardware(name) = route else { return None };
    name.strip_prefix(ROUTE)?.parse::<u16>().ok().filter(|id| (1..=MAX_FEEDS).contains(id))
}

pub fn selected<'a>(session: &'a Session, route: &Route) -> Option<Feed<'a>> {
    let id = id(route)?;
    feeds(&session.edit).find(|feed| feed.id == id)
}

pub fn live<'a>(session: &'a Session, track: &Track) -> Option<Feed<'a>> {
    selected(session, &track.mixer.input).filter(|feed| feed.online && track.kind == TrackKind::Audio && feed.format == track.format)
}
