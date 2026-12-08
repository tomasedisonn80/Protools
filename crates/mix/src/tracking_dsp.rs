//! Off-thread preparation for an explicitly installed tracking DSP backend. A backend may be a
//! device adapter or an instrumented test implementation, never a hidden fallback to a host plug-in.
use super::{
    InstanceSpec, MAX_CHANNELS, Plugin, Session, TrackId,
    strip::{PluginSlot, StripWidths},
};
use soundcraft_model::{INSERT_SLOTS, tracking_dsp as policy};

/// A device adapter owns negotiation and prepares a realtime-safe processor for each compatible
/// insert. The returned processor performs audio work on the selected backend and reports its
/// actual processing latency. No device discovery or preparation runs in an audio callback.
pub trait Backend: Send {
    fn available(&self) -> bool;
    fn supports(&self, spec: &InstanceSpec) -> bool;
    fn prepare(&mut self, spec: &InstanceSpec, sample_rate: f32, max_block: usize) -> Option<Box<dyn Plugin>>;
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Host,
    HostPinned,
    Unavailable,
    NoCompatibleInsert,
    Active,
}

/// An allocated backend snapshot. Built by the control thread and transferred to the mixer.
#[derive(Default)]
pub struct Prepared {
    pub(crate) online: bool,
    pub(crate) slots: Vec<(TrackId, usize, PluginSlot)>,
}

pub fn candidates(session: &Session) -> Vec<InstanceSpec> {
    session
        .tracks
        .iter()
        .filter(|track| policy::requested(session, track))
        .flat_map(|track| {
            let widths = StripWidths::new(track, super::master_path_width(session, track));
            track.mixer.inserts.iter().enumerate().take(INSERT_SLOTS).filter_map(move |(slot, insert)| {
                let insert = insert.as_ref().filter(|insert| insert.active && !insert.bypass)?;
                // The first adapter contract covers the main path. Do not move a processor whose
                // optional IO needs a width adapter, external key, side output, or decoded media.
                if widths.widen_at.is_some()
                    || insert.sample.is_some()
                    || soundcraft_model::sidechain::insert_keys(&session.edit).any(|(id, index, _)| id == track.id && index == slot)
                    || soundcraft_model::plugin_aux::routes(&session.edit).any(|route| route.track == track.id && route.slot == Some(slot))
                {
                    return None;
                }
                Some(InstanceSpec { track: track.id, slot, id: insert.plugin.clone(), ch: widths.through(slot), state: insert.state_bytes() })
            })
        })
        .collect()
}

pub fn prepare(backend: &mut dyn Backend, specs: &[InstanceSpec], sample_rate: f32, max_block: usize) -> Prepared {
    if !backend.available() {
        return Prepared::default();
    }
    let slots = specs
        .iter()
        .filter_map(|spec| {
            if spec.ch == 0 || spec.ch > MAX_CHANNELS || !backend.supports(spec) {
                return None;
            }
            let plugin = backend.prepare(spec, sample_rate, max_block)?;
            if !plugin.prepared_for_channel_width(spec.ch) {
                return None;
            }
            Some((spec.track, spec.slot, PluginSlot::prepared(spec.id.clone(), spec.ch, plugin)))
        })
        .collect();
    Prepared { online: true, slots }
}
