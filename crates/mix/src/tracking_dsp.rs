//! Off-thread graph planning and preparation for an explicitly installed tracking DSP backend.
//! The backend may be a device adapter or a fixture, never a hidden fallback to a host plug-in.
use super::{
    BusId, InstanceSpec, MAX_CHANNELS, Plugin, Route, Session, Track, TrackId, TrackKind,
    routing::RouteSettings,
    strip::{PluginSlot, StripWidths},
};
use soundcraft_model::{INSERT_SLOTS, SEND_SLOTS, tracking_dsp as policy};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

/// The device adapter negotiates and prepares realtime-safe processors on the control thread.
/// A prepared processor performs audio work on the selected backend and reports real latency.
pub trait Backend: Send {
    fn available(&self) -> bool;
    /// Cheap metadata check. This must not instantiate a processor or reserve a slot.
    fn supports(&self, spec: &InstanceSpec) -> bool;
    /// Total simultaneously available insert slots (not the number currently free).
    /// Adapters without a negotiated slot budget may leave this unknown.
    fn insert_capacity(&self) -> Option<usize> {
        None
    }
    /// Independently negotiated simultaneous send and output assignments.
    /// Unknown limits leave the corresponding route class unrestricted.
    fn route_capacity(&self) -> RouteCapacity {
        RouteCapacity::default()
    }
    fn prepare(&mut self, spec: &InstanceSpec, sample_rate: f32, max_block: usize) -> Option<Box<dyn Plugin>>;
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Host,
    HostPinned,
    Unavailable,
    NoCompatibleInsert,
    CapacityUnavailable,
    Active,
    Inherited,
}

impl Status {
    pub fn active(self) -> bool {
        matches!(self, Self::Active | Self::Inherited)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InsertStatus {
    #[default]
    Host,
    Direct,
    Inherited,
    Capacity,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RouteCapacity {
    pub sends: Option<usize>,
    pub outputs: Option<usize>,
}

/// Runtime-only allocation failures. Authored destinations and active flags remain intact.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RouteFailures {
    pub sends: [bool; SEND_SLOTS],
    pub outputs: Option<Arc<[Route]>>,
}

impl RouteFailures {
    pub(crate) fn any(&self) -> bool {
        self.sends.contains(&true) || self.outputs.is_some()
    }
}

#[derive(Default)]
pub(crate) struct PathAllocation {
    pub(crate) inherited: bool,
    pub(crate) inserts: [InsertStatus; INSERT_SLOTS],
    pub(crate) routes: RouteFailures,
}

/// An allocated backend snapshot. Built by the control thread and transferred to the mixer.
#[derive(Default)]
pub struct Prepared {
    pub(crate) online: bool,
    pub(crate) slots: Vec<(TrackId, usize, PluginSlot)>,
    pub(crate) paths: HashMap<TrackId, PathAllocation>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    roots: Vec<TrackId>,
    paths: HashMap<TrackId, Path>,
}

#[derive(Debug, PartialEq)]
struct Path {
    inserts: Vec<InstanceSpec>,
    outputs: Vec<Assignment>,
    sends: Vec<(usize, Assignment)>,
}

#[derive(Debug, PartialEq)]
struct Assignment {
    route: Route,
    downstream: Vec<TrackId>,
}

/// The candidate as it would enter an empty or replaced insert slot. Replacing an insert
/// clears that slot's state, sidechain, media and auxiliary assignments.
pub fn prospective_insert(session: &Session, track: TrackId, slot: usize, plugin: &str) -> Option<InstanceSpec> {
    let track = session.track(track)?;
    if !matches!(track.kind, TrackKind::Audio | TrackKind::Aux | TrackKind::Folder) || slot >= INSERT_SLOTS {
        return None;
    }
    let channels = super::track_processing_width(track.kind, track.format, super::master_path_width(session, track));
    let widening_id = soundcraft_dsp::plugins::auto_pan::STEREO_FROM_MONO_INFO.id;
    if track.kind == TrackKind::Audio
        && channels == 1
        && (plugin == widening_id
            || track
                .mixer
                .inserts
                .iter()
                .enumerate()
                .any(|(index, current)| index != slot && current.as_ref().is_some_and(|insert| insert.active && insert.plugin == widening_id)))
    {
        return None;
    }
    Some(InstanceSpec { track: track.id, slot, id: plugin.to_owned(), ch: channels, state: None })
}

fn candidates(session: &Session, track: &Track) -> Vec<InstanceSpec> {
    let widths = StripWidths::new(track, super::master_path_width(session, track));
    track
        .mixer
        .inserts
        .iter()
        .enumerate()
        .take(INSERT_SLOTS)
        .filter_map(|(slot, insert)| {
            let insert = insert.as_ref().filter(|insert| insert.active && !insert.bypass)?;
            // The first adapter contract covers only the insert's main path.
            if widths.widen_at.is_some()
                || insert.sample.is_some()
                || soundcraft_model::sidechain::insert_keys(&session.edit).any(|(id, index, _)| id == track.id && index == slot)
                || soundcraft_model::plugin_aux::routes(&session.edit).any(|route| route.track == track.id && route.slot == Some(slot))
            {
                return None;
            }
            Some(InstanceSpec { track: track.id, slot, id: insert.plugin.clone(), ch: widths.through(slot), state: insert.state_bytes() })
        })
        .collect()
}

pub fn plan(session: &Session) -> Plan {
    let roots: Vec<_> = session.tracks.iter().filter(|track| policy::requested(session, track)).map(|track| track.id).collect();
    if roots.is_empty() {
        return Plan::default();
    }
    let mut routing = RouteSettings::default();
    routing.sync(session);
    let mut readers = HashMap::<BusId, Vec<TrackId>>::new();
    let tracks: HashMap<_, _> = session.tracks.iter().map(|track| (track.id, track)).collect();
    for track in &session.tracks {
        if matches!(track.kind, TrackKind::Aux | TrackKind::Folder)
            && !track.inactive
            && !track.frozen
            && !policy::pinned(session, track.id)
            && !routing.input(track.id)
            && let Route::Bus(bus) = track.mixer.input
            && session.bus(bus).is_some()
        {
            readers.entry(bus).or_default().push(track.id);
        }
    }
    let mut visited: HashSet<_> = roots.iter().copied().collect();
    let mut queue = VecDeque::from(roots.clone());
    let mut paths = HashMap::new();
    while let Some(id) = queue.pop_front() {
        let Some(track) = tracks.get(&id) else { continue };
        let inserts = candidates(session, track);
        let mut assignment = |route: &Route| {
            let downstream = match route {
                Route::Bus(bus) => readers.get(bus).cloned().unwrap_or_default(),
                _ => Vec::new(),
            };
            for &reader in &downstream {
                if visited.insert(reader) {
                    queue.push_back(reader);
                }
            }
            Assignment { route: route.clone(), downstream }
        };
        let valid_bus = |route: &Route| matches!(route, Route::Bus(bus) if session.bus(*bus).is_some());
        let outputs = routing
            .direct_outputs(track)
            .filter(|route| !routing.output(id) && (**route == Route::Main || valid_bus(route)))
            .map(&mut assignment)
            .collect();
        let mask = routing.sends(id);
        let sends = track
            .mixer
            .sends
            .iter()
            .take(SEND_SLOTS)
            .enumerate()
            .filter_map(|(slot, send)| {
                let send = send.as_ref().filter(|send| !mask[slot] && (valid_bus(&send.target) || matches!(send.target, Route::Hardware(_))))?;
                Some((slot, assignment(&send.target)))
            })
            .collect();
        paths.insert(id, Path { inserts, outputs, sends });
    }
    Plan { roots, paths }
}

pub fn prepare(backend: &mut dyn Backend, plan: &Plan, sample_rate: f32, max_block: usize) -> Prepared {
    if !backend.available() {
        return Prepared::default();
    }
    let mut prepared = Prepared { online: true, ..Prepared::default() };
    let mut queue: VecDeque<_> = plan.roots.iter().map(|&id| (id, false)).collect();
    let mut visited: HashSet<_> = plan.roots.iter().copied().collect();
    let capacity = backend.insert_capacity().unwrap_or(usize::MAX);
    let routes = backend.route_capacity();
    let mut sends_left = routes.sends.unwrap_or(usize::MAX);
    let mut outputs_left = routes.outputs.unwrap_or(usize::MAX);
    while let Some((track, inherited)) = queue.pop_front() {
        let Some(path) = plan.paths.get(&track) else { continue };
        let mut allocation = PathAllocation { inherited, ..PathAllocation::default() };
        let mut active = false;
        for spec in &path.inserts {
            if spec.ch == 0 || spec.ch > MAX_CHANNELS || !backend.supports(spec) {
                continue;
            }
            if prepared.slots.len() >= capacity {
                allocation.inserts[spec.slot] = InsertStatus::Capacity;
                continue;
            }
            let Some(plugin) = backend.prepare(spec, sample_rate, max_block) else { continue };
            if !plugin.prepared_for_channel_width(spec.ch) {
                continue;
            }
            prepared.slots.push((track, spec.slot, PluginSlot::prepared(spec.id.clone(), spec.ch, plugin)));
            allocation.inserts[spec.slot] = if inherited { InsertStatus::Inherited } else { InsertStatus::Direct };
            active = true;
        }
        // Propagate only through assigned routes on a DSP-active path. An exhausted
        // route does not implicitly move a disconnected return off the host.
        if active {
            let mut propagate = |assignment: &Assignment| {
                for &id in &assignment.downstream {
                    if visited.insert(id) {
                        queue.push_back((id, true));
                    }
                }
            };
            let mut denied_outputs = Vec::new();
            for output in &path.outputs {
                if outputs_left == 0 {
                    denied_outputs.push(output.route.clone());
                } else {
                    outputs_left -= 1;
                    propagate(output);
                }
            }
            allocation.routes.outputs = (!denied_outputs.is_empty()).then(|| denied_outputs.into());
            for (slot, send) in &path.sends {
                if sends_left == 0 {
                    allocation.routes.sends[*slot] = true;
                } else {
                    sends_left -= 1;
                    propagate(send);
                }
            }
        }
        prepared.paths.insert(track, allocation);
    }
    prepared
}

#[cfg(test)]
mod tests {
    use super::*;
    use soundcraft_model::{ChannelFormat, SendSlot, inactive_input_flag, inactive_send_flag};

    #[test]
    fn prospective_dsp_insert_checks_the_layout_after_replacing_the_insert() {
        let mut session = Session::default();
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
        let widening = soundcraft_dsp::plugins::auto_pan::STEREO_FROM_MONO_INFO.id;
        session.track_mut(track).unwrap().mixer.inserts[1] = Some(soundcraft_model::Insert::new(widening));
        assert!(prospective_insert(&session, track, 0, "gain").is_none());
        assert!(prospective_insert(&session, track, 1, widening).is_none());
        let replacement = prospective_insert(&session, track, 1, "gain").unwrap();
        assert_eq!(replacement.ch, 1);
        assert!(replacement.state.is_none());
        assert!(prospective_insert(&session, track, INSERT_SLOTS, "gain").is_none());
    }

    #[test]
    fn tracking_dsp_plan_follows_bus_edges_once_and_ignores_disconnected_or_pinned_returns() {
        let mut session = Session::default();
        let source = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, None);
        let first = session.add_track(TrackKind::Aux, ChannelFormat::Stereo, None);
        let second = session.add_track(TrackKind::Aux, ChannelFormat::Stereo, None);
        let pinned = session.add_track(TrackKind::Aux, ChannelFormat::Stereo, None);
        let disconnected = session.add_track(TrackKind::Aux, ChannelFormat::Stereo, None);
        let incoming = session.add_bus("Tracking", ChannelFormat::Stereo);
        let second_bus = session.add_bus("Aux chain", ChannelFormat::Stereo);
        let disconnected_bus = session.add_bus("Disconnected", ChannelFormat::Stereo);
        session.edit.set_flag(policy::ENABLED, true);
        policy::pin(&mut session, pinned, true);
        session.edit.set_flag(&inactive_send_flag(source, 0), true);
        {
            let root = session.track_mut(source).unwrap();
            root.mixer.record_arm = true;
            root.mixer.output = Route::Bus(incoming);
            root.mixer.sends[0] = Some(SendSlot::new(Route::Bus(disconnected_bus)));
        }
        for (track, input, output) in [
            (first, incoming, second_bus),
            (second, second_bus, incoming),
            (pinned, incoming, disconnected_bus),
            (disconnected, disconnected_bus, incoming),
        ] {
            let track = session.track_mut(track).unwrap();
            track.mixer.input = Route::Bus(input);
            track.mixer.output = Route::Bus(output);
        }
        let graph = plan(&session);
        assert_eq!(graph.roots, [source]);
        let downstream = |id| {
            let path = &graph.paths[&id];
            path.outputs.iter().chain(path.sends.iter().map(|(_, send)| send)).flat_map(|a| a.downstream.iter().copied()).collect::<Vec<_>>()
        };
        assert_eq!(downstream(source), [first]);
        assert_eq!(downstream(first), [second]);
        assert_eq!(downstream(second), [first]);
        assert_eq!(graph.paths.len(), 3);

        session.edit.set_flag(&inactive_input_flag(first), true);
        assert_eq!(plan(&session).paths.len(), 1);
    }
}
