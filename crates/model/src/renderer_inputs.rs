use crate::{Bus, BusId, ChannelFormat, Session};
use std::ops::Bound::{Included, Unbounded};

const PREFIX: &str = "renderer.local.input.";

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
    pub sample: soundcraft_time::Samples,
    pub position: [f32; 3],
}
