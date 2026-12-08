//! Portable destination information for the sends of a single-track preset.

use serde::{Deserialize, Serialize};
use soundcraft_model::{Bus, BusId, Mixer, Route, SEND_SLOTS, Session, Track, TrackId, inactive_send_flag};

#[derive(Serialize, Deserialize)]
pub(super) struct SavedSendRouting {
    busses: Vec<Bus>,
    inactive: [bool; SEND_SLOTS],
}

impl SavedSendRouting {
    pub(super) fn capture(session: &Session, track: &Track) -> Self {
        let busses =
            session.busses.iter().filter(|bus| track.mixer.sends.iter().flatten().any(|send| send.target == Route::Bus(bus.id))).cloned().collect();
        let inactive = std::array::from_fn(|slot| {
            track.mixer.sends.get(slot).is_some_and(Option::is_some) && session.edit.flag(&inactive_send_flag(track.id, slot))
        });
        Self { busses, inactive }
    }

    pub(super) fn apply_activity(&self, session: &mut Session, track: TrackId) {
        for (slot, inactive) in self.inactive.into_iter().enumerate() {
            let present = session.track(track).and_then(|track| track.mixer.sends.get(slot)).is_some_and(Option::is_some);
            session.edit.set_flag(&inactive_send_flag(track, slot), inactive && present);
        }
    }
}

/// Validate every referenced path before the command can write any setting to a track.
pub(super) fn map_destinations(session: &Session, mixer: &mut Mixer, saved: Option<&SavedSendRouting>) -> Result<(), String> {
    for (slot, send) in mixer.sends.iter_mut().enumerate().filter_map(|(slot, send)| send.as_mut().map(|send| (slot, send))) {
        let letter = char::from(b'A' + slot as u8);
        send.target = match &send.target {
            Route::Bus(id) => Route::Bus(resolve_bus(session, saved, *id).map_err(|error| format!("Send {letter}: {error}"))?),
            Route::Hardware(name) => {
                let mut paths = session.outputs.iter().filter(|path| path.name.eq_ignore_ascii_case(name));
                let path = paths.next().filter(|_| paths.next().is_none()).ok_or_else(|| {
                    format!("Send {letter}: output path `{name}` is missing or ambiguous. Set up one output with that name and retry.")
                })?;
                Route::Hardware(path.name.clone())
            }
            Route::None | Route::Main | Route::Instrument { .. } => continue,
        };
    }
    Ok(())
}

fn resolve_bus(session: &Session, saved: Option<&SavedSendRouting>, id: BusId) -> Result<BusId, String> {
    let Some(saved) = saved else {
        return session.bus(id).map(|bus| bus.id).ok_or_else(|| {
            format!("Bus ID {} from this older preset is missing. Save the preset again in the source session to include its bus name.", id.0)
        });
    };
    let mut recorded = saved.busses.iter().filter(|bus| bus.id == id);
    let original = recorded.next().filter(|_| recorded.next().is_none()).ok_or_else(|| {
        format!("The preset has no unique mapping for bus ID {}. Check the source track's send assignment and save it again.", id.0)
    })?;
    let mut matching = session.busses.iter().filter(|bus| bus.name.eq_ignore_ascii_case(&original.name) && bus.format == original.format);
    matching
        .next()
        .filter(|_| matching.next().is_none())
        .map(|bus| bus.id)
        .ok_or_else(|| format!("Bus `{}` ({}) is missing or ambiguous. Set up one matching bus and retry.", original.name, original.format.label()))
}
