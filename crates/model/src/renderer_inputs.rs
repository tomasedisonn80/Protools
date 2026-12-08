use crate::{Bus, BusId, ChannelFormat, Route, Session, TrackId, object_presentation};
use std::ops::Bound::{Included, Unbounded};

const PREFIX: &str = "renderer.local.input.";
const OWNER: &str = "renderer.local.controller.";

pub const DEFAULT_INPUTS: [(u16, &str, ChannelFormat); 5] = [
    (0, "Renderer Bed", ChannelFormat::Atmos712),
    (1, "Renderer Object 1", ChannelFormat::Mono),
    (2, "Renderer Object 2", ChannelFormat::Mono),
    (3, "Renderer Stereo Object 1", ChannelFormat::Stereo),
    (4, "Renderer Stereo Object 2", ChannelFormat::Stereo),
];

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct InputDeclaration {
    pub address: u16,
    pub name: String,
    pub format: String,
}

pub fn inputs(session: &Session) -> impl Iterator<Item = (u16, &Bus)> + '_ {
    session.edit.flags.range::<str, _>((Included(PREFIX), Unbounded)).map_while(|key| key.strip_prefix(PREFIX)).filter_map(|address_and_bus| {
        let (address, bus) = address_and_bus.split_once('.')?;
        Some((address.parse().ok()?, session.bus(BusId(bus.parse().ok()?))?))
    })
}

pub fn set_input(session: &mut Session, address: u16, bus: BusId) {
    let entry = format!("{PREFIX}{address}.");
    session.edit.flags.retain(|flag| !flag.starts_with(&entry));
    session.edit.set_flag(&format!("{entry}{}", bus.0), true);
}

/// Sample-domain object coordinates sent by an enrolled renderer.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PositionUpdate {
    pub address: u16,
    pub sample: crate::soundcraft_time::Samples,
    pub position: [f32; 3],
}

impl PositionUpdate {
    pub fn is_valid(&self) -> bool {
        (0..=crate::soundcraft_time::MAX_POSITION).contains(&self.sample)
            && (-1.0..=1.0).contains(&self.position[0])
            && (-1.0..=1.0).contains(&self.position[1])
            && (0.0..=1.0).contains(&self.position[2])
    }
}

pub fn object_address(session: &Session, bus: BusId) -> Option<u16> {
    inputs(session).find_map(|(address, input)| (address > 0 && input.id == bus).then_some(address))
}

pub fn object_controller(session: &Session, address: u16) -> Option<TrackId> {
    let (_, bus) = inputs(session).find(|(input, _)| *input == address && address > 0)?;
    let key = format!("{OWNER}{address}.");
    let configured = session
        .edit
        .flags
        .range::<str, _>((Included(key.as_str()), Unbounded))
        .map_while(|flag| flag.strip_prefix(&key))
        .find_map(|track| track.parse().ok().map(TrackId));
    let mut tracks = session
        .tracks
        .iter()
        .filter(|track| track.mixer.output == Route::Bus(bus.id) && object_presentation::is_object(&session.edit, track.id))
        .map(|track| track.id);
    let first = tracks.next()?;
    if configured == Some(first) || !tracks.any(|track| Some(track) == configured) { Some(first) } else { configured }
}

pub fn set_object_controller(session: &mut Session, address: u16, track: Option<TrackId>) {
    let key = format!("{OWNER}{address}.");
    session.edit.flags.retain(|flag| !flag.starts_with(&key));
    if let Some(track) = track {
        session.edit.set_flag(&format!("{key}{}", track.0), true);
    }
}

/// Session automation for a track whose primary output is an individual renderer object.
pub const SWITCH_PREFIX: &str = "renderer.local.bed_object.";
pub const MAX_SWITCH_POINTS: usize = 4096;
pub const MAX_SWITCH_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Destination {
    Bed,
    Object,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SwitchPoint {
    pub at: crate::soundcraft_time::Samples,
    pub destination: Destination,
}

pub fn switch_tracks(session: &Session) -> impl Iterator<Item = TrackId> + '_ {
    session
        .edit
        .flags
        .range::<str, _>((Included(SWITCH_PREFIX), Unbounded))
        .map_while(|flag| flag.strip_prefix(SWITCH_PREFIX))
        .filter_map(|entry| Some(TrackId(entry.split_once('=')?.0.parse().ok()?)))
}

pub fn switch_lane(session: &Session, track: TrackId) -> Vec<SwitchPoint> {
    let prefix = format!("{SWITCH_PREFIX}{}=", track.0);
    let Some(data) =
        session.edit.flags.range(prefix.clone()..).next().and_then(|flag| flag.strip_prefix(&prefix)).filter(|data| data.len() <= MAX_SWITCH_BYTES)
    else {
        return Vec::new();
    };
    let mut points = Vec::new();
    for pair in data.split(',') {
        let Some((at, mode)) = pair.split_once(':') else { return Vec::new() };
        let Ok(at) = at.parse::<crate::soundcraft_time::Samples>() else { return Vec::new() };
        let destination = match mode {
            "b" => Destination::Bed,
            "o" => Destination::Object,
            _ => return Vec::new(),
        };
        if points.len() == MAX_SWITCH_POINTS
            || !(0..=crate::soundcraft_time::MAX_POSITION).contains(&at)
            || points.last().is_some_and(|point: &SwitchPoint| point.at >= at)
        {
            return Vec::new();
        }
        points.push(SwitchPoint { at, destination });
    }
    points
}

pub fn replace_switch_lane(session: &mut Session, track: TrackId, points: &[SwitchPoint]) {
    use std::fmt::Write as _;
    let prefix = format!("{SWITCH_PREFIX}{}=", track.0);
    session.edit.flags.retain(|flag| !flag.starts_with(&prefix));
    if !points.is_empty() {
        let mut entry = prefix;
        for (index, point) in points.iter().enumerate() {
            if index > 0 {
                entry.push(',');
            }
            let mode = match point.destination {
                Destination::Bed => 'b',
                Destination::Object => 'o',
            };
            let _ = write!(&mut entry, "{}:{mode}", point.at);
        }
        session.edit.flags.insert(entry);
    }
}

/// Resolve the pair from the current input declarations, not a cached display name.
pub fn switch_bed(session: &Session, track: TrackId) -> Option<BusId> {
    let track = session.track(track)?;
    if !track.kind.is_audio_path() || track.kind == crate::TrackKind::Master || !(1..=2).contains(&track.channels()) {
        return None;
    }
    let Route::Bus(object) = track.mixer.output else { return None };
    inputs(session).find(|(a, bus)| *a > 0 && bus.id == object && bus.format.channels() == track.channels())?;
    inputs(session)
        .find_map(|(address, bus)| (address == 0 && bus.id != object && bus.format.channels() > 2 && !bus.format.is_ambisonic()).then_some(bus.id))
}

/// A discrete switch holds its new state at the exact point. Before the first point, use the bed.
pub fn switch_at(points: &[SwitchPoint], at: crate::soundcraft_time::Samples) -> (Destination, Option<crate::soundcraft_time::Samples>) {
    let next = points.partition_point(|point| point.at <= at);
    let current = next.checked_sub(1).and_then(|i| points.get(i)).map_or(Destination::Bed, |point| point.destination);
    (current, points.get(next).map(|point| point.at))
}
