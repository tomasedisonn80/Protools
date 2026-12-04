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
