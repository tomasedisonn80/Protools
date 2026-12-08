use super::{BusId, Route, Session, Track, TrackId, TrackKind};
use soundcraft_model::object_presentation::{self, ObjectPresentation};
use soundcraft_model::surround_divergence::SurroundDivergence;
use soundcraft_model::surround_path::{self, Mode, SurroundPath};
use soundcraft_model::{
    INSERT_SLOTS, output_fanout, plugin_aux, sidechain,
    spatial_cluster::{self, SpatialCluster},
};
use soundcraft_model::{
    side_contribution,
    surround_height::{self, HeightMode},
};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::ops::Bound::{Included, Unbounded};
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct RouteSettings {
    sends: HashMap<TrackId, [bool; soundcraft_model::SEND_SLOTS]>,
    dsp_failures: HashMap<TrackId, super::tracking_dsp::RouteFailures>,
    stereo_send_pan_links: HashMap<TrackId, [bool; soundcraft_model::SEND_SLOTS]>,
    inputs: HashSet<TrackId>,
    outputs: HashSet<TrackId>,
    additional_outputs: HashMap<TrackId, Vec<Route>>,
    printed_mono: HashSet<TrackId>,
    forced_monitor_compensation: HashSet<TrackId>,
    surround_lfe_only: HashSet<TrackId>,
    spatial_clusters: HashMap<TrackId, SpatialCluster>,
    height_modes: HashMap<TrackId, HeightMode>,
    side_contributions: HashMap<TrackId, f32>,
    surround_divergence: HashMap<TrackId, SurroundDivergence>,
    renderer_objects: HashSet<BusId>,
    renderer_switches: HashMap<TrackId, RendererSwitch>,
    surround_paths: HashMap<TrackId, SurroundPath>,
    object_presentations: HashMap<TrackId, ObjectPresentation>,
    keys: HashMap<TrackId, [Option<BusId>; INSERT_SLOTS]>,
    plugin_aux: HashMap<TrackId, Vec<BusId>>,
}

pub(crate) struct RendererSwitch {
    pub(crate) bed: Route,
    pub(crate) points: Vec<soundcraft_model::renderer_inputs::SwitchPoint>,
}

impl RouteSettings {
    pub(crate) fn sync(&mut self, s: &Session) {
        self.sends.clear();
        self.dsp_failures.clear();
        for (track, slot) in soundcraft_model::inactive_send_slots(&s.edit) {
            self.sends.entry(track).or_default()[slot] = true;
        }
        self.stereo_send_pan_links.clear();
        for (track, slot) in soundcraft_model::stereo_send_pan_links(&s.edit) {
            self.stereo_send_pan_links.entry(track).or_default()[slot] = true;
        }
        self.inputs.clear();
        self.inputs.extend(soundcraft_model::inactive_inputs(&s.edit));
        self.outputs.clear();
        self.outputs.extend(soundcraft_model::inactive_outputs(&s.edit));
        self.printed_mono.clear();
        self.printed_mono.extend(output_fanout::printed_mono_tracks(&s.edit));
        self.additional_outputs.clear();
        for (id, route) in output_fanout::entries(&s.edit) {
            if s.track(id).is_some_and(|track| output_fanout::supports(track) && track.mixer.output != route)
                && (route == Route::Main || matches!(route, Route::Bus(bus) if s.bus(bus).is_some()))
            {
                self.additional_outputs.entry(id).or_default().push(route);
            }
        }
        self.forced_monitor_compensation.clear();
        self.forced_monitor_compensation.extend(soundcraft_model::forced_monitor_compensation(&s.edit));
        self.surround_lfe_only.clear();
        self.surround_lfe_only.extend(soundcraft_model::surround_lfe_only_tracks(&s.edit));
        self.plugin_aux.clear();
        for route in plugin_aux::routes(&s.edit) {
            if s.track(route.track).is_some_and(|track| {
                let insert = route.slot.map_or(track.instrument.as_ref(), |slot| track.mixer.inserts.get(slot).and_then(Option::as_ref));
                insert.is_some_and(|insert| insert.active && insert.plugin == route.plugin)
            }) && s.bus(route.bus).is_some()
            {
                self.plugin_aux.entry(route.track).or_default().push(route.bus);
            }
        }
        self.surround_divergence.clear();
        for track in SurroundDivergence::configured_tracks(&s.edit) {
            self.surround_divergence.entry(track).or_insert_with(|| SurroundDivergence::read(&s.edit, track));
        }
        self.renderer_objects.clear();
        self.renderer_objects.extend(soundcraft_model::renderer_inputs::inputs(s).filter(|(address, _)| *address > 0).map(|(_, bus)| bus.id));
        self.renderer_switches.clear();
        for track in soundcraft_model::renderer_inputs::switch_tracks(s) {
            let Some(bed) = soundcraft_model::renderer_inputs::switch_bed(s, track) else { continue };
            let points = soundcraft_model::renderer_inputs::switch_lane(s, track);
            if !points.is_empty() {
                let bed = Route::Bus(bed);
                if let Some(outputs) = self.additional_outputs.get_mut(&track) {
                    outputs.retain(|route| route != &bed);
                }
                self.renderer_switches.insert(track, RendererSwitch { bed, points });
            }
        }
        self.surround_paths.clear();
        for id in surround_path::active_tracks(&s.edit) {
            let path = SurroundPath::read(&s.edit, id);
            if path.mode != Mode::Free {
                self.surround_paths.insert(id, path);
            }
        }
        self.side_contributions.clear();
        self.side_contributions.extend(side_contribution::overrides(&s.edit));
        self.height_modes.clear();
        self.height_modes.extend(surround_height::active_modes(&s.edit));
        self.spatial_clusters.clear();
        for id in spatial_cluster::enabled_tracks(&s.edit) {
            if let Some(track) = s.track(id).filter(|track| SpatialCluster::supports(track.format)) {
                self.spatial_clusters.insert(id, SpatialCluster::read(&s.edit, id, track.format));
            }
        }
        self.object_presentations.clear();
        for id in object_presentation::configured_tracks(&s.edit).filter(|&id| object_presentation::is_object(&s.edit, id)) {
            self.object_presentations.entry(id).or_insert_with(|| ObjectPresentation::read(&s.edit, id));
        }
        self.keys.clear();
        for (track, slot, bus) in sidechain::insert_keys(&s.edit) {
            if s.track(track).is_some_and(|t| {
                t.mixer.inserts.get(slot).and_then(Option::as_ref).is_some_and(|ins| sidechain::supports_insert_key(t.kind, &ins.plugin))
            }) {
                self.keys.entry(track).or_default()[slot].get_or_insert(bus);
            }
        }
    }

    pub(crate) fn keys(&self, track: TrackId) -> [Option<BusId>; INSERT_SLOTS] {
        self.keys.get(&track).copied().unwrap_or_default()
    }

    fn read_busses(&self, track: &Track) -> impl Iterator<Item = BusId> + '_ {
        let program = match track.mixer.input {
            Route::Bus(bus) if !self.input(track.id) => Some(bus),
            _ => None,
        };
        program.into_iter().chain(self.keys.get(&track.id).into_iter().flatten().flatten().copied())
    }

    pub(crate) fn sends(&self, track: TrackId) -> [bool; soundcraft_model::SEND_SLOTS] {
        let mut mask = self.sends.get(&track).copied().unwrap_or_default();
        if let Some(failed) = self.dsp_failures.get(&track) {
            for (slot, denied) in mask.iter_mut().zip(failed.sends) {
                *slot |= denied;
            }
        }
        mask
    }

    pub(crate) fn set_dsp_failures(&mut self, track: TrackId, failed: &super::tracking_dsp::RouteFailures) {
        if failed.any() {
            self.dsp_failures.insert(track, failed.clone());
        }
    }

    pub(crate) fn dsp_failures(&self, track: TrackId) -> Option<&super::tracking_dsp::RouteFailures> {
        self.dsp_failures.get(&track)
    }

    pub(crate) fn stereo_send_pan_links(&self, track: TrackId) -> [bool; soundcraft_model::SEND_SLOTS] {
        self.stereo_send_pan_links.get(&track).copied().unwrap_or_default()
    }

    pub(crate) fn output(&self, track: TrackId) -> bool {
        self.outputs.contains(&track)
    }

    pub(crate) fn direct_outputs<'a>(&'a self, track: &'a Track) -> impl Iterator<Item = &'a Route> + 'a {
        std::iter::once(&track.mixer.output)
            .chain(self.renderer_switch(track.id).map(|switch| &switch.bed))
            .chain(self.additional_outputs.get(&track.id).into_iter().flatten())
            .filter(|route| self.dsp_failures(track.id).and_then(|failed| failed.outputs.as_deref()).is_none_or(|failed| !failed.contains(route)))
    }

    pub(crate) fn renderer_switch(&self, track: TrackId) -> Option<&RendererSwitch> {
        self.renderer_switches.get(&track)
    }

    pub(crate) fn printed_mono(&self, track: TrackId) -> bool {
        self.printed_mono.contains(&track)
    }

    pub(crate) fn force_monitor_compensation(&self, track: TrackId) -> bool {
        self.forced_monitor_compensation.contains(&track)
    }

    pub(crate) fn input(&self, track: TrackId) -> bool {
        self.inputs.contains(&track)
    }

    pub(crate) fn object_presentation(&self, track: TrackId) -> Option<ObjectPresentation> {
        self.object_presentations.get(&track).copied()
    }

    pub(crate) fn surround_divergence(&self, track: TrackId) -> Option<SurroundDivergence> {
        self.surround_divergence.get(&track).copied().filter(|value| *value != SurroundDivergence::default())
    }

    pub(crate) fn surround_path(&self, track: TrackId) -> Option<SurroundPath> {
        self.surround_paths.get(&track).copied()
    }

    pub(crate) fn is_renderer_object(&self, bus: BusId) -> bool {
        self.renderer_objects.contains(&bus)
    }

    pub(crate) fn side_contribution(&self, track: TrackId) -> Option<f32> {
        self.side_contributions.get(&track).copied().filter(|percent| *percent < 100.0)
    }

    pub(crate) fn height_mode(&self, track: TrackId) -> HeightMode {
        self.height_modes.get(&track).copied().unwrap_or_default()
    }

    pub(crate) fn spatial_cluster(&self, track: TrackId) -> Option<&SpatialCluster> {
        self.spatial_clusters.get(&track)
    }

    pub(crate) fn surround_lfe_only(&self, track: TrackId) -> bool {
        self.surround_lfe_only.contains(&track)
    }
}

/// Hash of everything `sync`/`processing_order` depend on (tracks, kinds, routing, plugins, sends).
pub(crate) fn structure_fingerprint(s: &Session) -> usize {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for t in &s.tracks {
        t.id.hash(&mut h);
        t.kind.hash(&mut h);
        t.format.hash(&mut h);
        t.inactive.hash(&mut h);
        t.frozen.hash(&mut h);
        if s.edit.flag(soundcraft_model::tracking_dsp::ENABLED) {
            t.mixer.record_arm.hash(&mut h);
            t.mixer.input_monitor.hash(&mut h);
            for insert in t.mixer.inserts.iter().flatten() {
                insert.bypass.hash(&mut h);
            }
        }
        t.mixer.inserts.len().hash(&mut h);
        t.mixer.input.hash(&mut h);
        if t.kind == TrackKind::Audio && matches!(t.mixer.input, Route::Bus(_)) {
            t.mixer.record_arm.hash(&mut h);
            t.mixer.input_monitor.hash(&mut h);
        }
        t.mixer.output.hash(&mut h);
        for i in &t.mixer.inserts {
            i.as_ref().map(|x| (x.plugin.as_str(), x.active)).hash(&mut h);
            if let Some(insert) = i.as_ref().filter(|insert| insert.plugin == soundcraft_model::hardware_insert::ID) {
                insert.bypass.hash(&mut h);
                soundcraft_model::hardware_insert::Ports::of(insert).hash(&mut h);
            }
            i.as_ref().and_then(|insert| super::instances::insert_media(s, insert)).map(|audio| Arc::as_ptr(audio) as usize).hash(&mut h);
        }
        for snd in t.mixer.sends.iter().flatten() {
            snd.target.hash(&mut h);
        }
        t.instrument.as_ref().map(|x| x.plugin.as_str()).hash(&mut h);
        let sample = t.instrument.as_ref().and_then(|x| x.sample);
        sample.hash(&mut h);
        // Which decoded audio it is, so new audio under the same id (another session) re-syncs.
        sample.and_then(|id| s.pool.get(id)).map(|a| Arc::as_ptr(a) as usize).hash(&mut h);
        if let Some(instrument) = t.instrument.as_ref().filter(|i| i.plugin == soundcraft_model::drum_samples::DRUM_SYNTH_ID) {
            soundcraft_model::drum_samples::drum_round_robin_pads(instrument).hash(&mut h);
            for (layer, sample) in soundcraft_model::drum_samples::drum_samples(instrument) {
                (layer, sample.source, sample.gain.to_bits(), s.pool.get(sample.source).map(Arc::as_ptr)).hash(&mut h);
            }
        }
    }
    for b in &s.busses {
        b.id.hash(&mut h);
        b.format.hash(&mut h);
    }
    for output in &s.outputs {
        (output.name.as_str(), output.first_channel, output.format).hash(&mut h);
    }
    s.main_format().hash(&mut h);
    if let Some(mode) = solo_listen(s) {
        mode.hash(&mut h);
        listen_format(s).hash(&mut h);
    }
    for slot in soundcraft_model::inactive_send_slots(&s.edit) {
        slot.hash(&mut h);
    }
    "stereo_send_pan_links".hash(&mut h);
    for link in soundcraft_model::stereo_send_pan_links(&s.edit) {
        link.hash(&mut h);
    }
    "inactive_inputs".hash(&mut h);
    for track in soundcraft_model::inactive_inputs(&s.edit) {
        track.hash(&mut h);
    }
    for track in output_fanout::printed_mono_tracks(&s.edit) {
        track.hash(&mut h);
    }
    for entry in output_fanout::entries(&s.edit) {
        entry.hash(&mut h);
    }
    "inactive_outputs".hash(&mut h);
    for track in soundcraft_model::inactive_outputs(&s.edit) {
        track.hash(&mut h);
    }
    "surround_lfe_only".hash(&mut h);
    for track in soundcraft_model::surround_lfe_only_tracks(&s.edit) {
        track.hash(&mut h);
    }
    "forced_monitor_compensation".hash(&mut h);
    for track in soundcraft_model::forced_monitor_compensation(&s.edit) {
        track.hash(&mut h);
    }
    "ignored_reported_delays".hash(&mut h);
    for track in soundcraft_model::ignored_reported_delays(&s.edit) {
        track.hash(&mut h);
    }
    "manual_delay_offsets".hash(&mut h);
    for offset in soundcraft_model::manual_delay_offsets(&s.edit) {
        offset.hash(&mut h);
    }
    "bypassed_manual_delays".hash(&mut h);
    for track in soundcraft_model::bypassed_manual_delays(&s.edit) {
        track.hash(&mut h);
    }
    "console_post_insert_tracks".hash(&mut h);
    for track in soundcraft_model::console::post_insert_tracks(&s.edit) {
        track.hash(&mut h);
    }
    "console_bypassed_tracks".hash(&mut h);
    for track in soundcraft_model::console::bypassed_tracks(&s.edit) {
        track.hash(&mut h);
    }
    for cache in soundcraft_model::freeze::caches(&s.edit) {
        cache.hash(&mut h);
        s.pool.get(cache.1.source).map(|audio| Arc::as_ptr(audio) as usize).hash(&mut h);
    }
    for route in plugin_aux::routes(&s.edit) {
        route.hash(&mut h);
    }
    for key in sidechain::insert_keys(&s.edit) {
        key.hash(&mut h);
    }
    s.edit.flag(soundcraft_model::tracking_dsp::ENABLED).hash(&mut h);
    soundcraft_model::linear_timecode::destination(s).hash(&mut h);
    hash_spatial_settings(s, &mut h);
    h.finish() as usize
}

fn hash_spatial_settings(session: &Session, hash: &mut impl Hasher) {
    for prefix in ["mix.surround.", "mix.spatial_cluster.", "mix.object."] {
        for (key, value) in session.edit.values.range::<str, _>((Included(prefix), Unbounded)).take_while(|(key, _)| key.starts_with(prefix)) {
            key.hash(hash);
            value.to_bits().hash(hash);
        }
    }
    for prefix in [
        "mix.spatial_cluster.",
        "io.output_",
        "io.monitor_output=",
        "io.audition_output.",
        "renderer.monitor.bus.",
        "object.",
        "renderer.local.input.",
        soundcraft_model::renderer_inputs::SWITCH_PREFIX,
        soundcraft_model::renderer_returns::PREFIX,
        soundcraft_model::tracking_dsp::HOST_PREFIX,
    ] {
        for key in session.edit.flags.range::<str, _>((Included(prefix), Unbounded)).take_while(|key| key.starts_with(prefix)) {
            key.hash(hash);
        }
    }
}

/// Audio/instrument tracks first, then auxes ordered so bus producers come before consumers.
pub(crate) fn processing_order(s: &Session, inactive: &RouteSettings, monitor: Option<bool>) -> Vec<usize> {
    let mut order: Vec<usize> = (0..s.tracks.len()).filter(|&i| s.tracks.get(i).is_some_and(|t| !super::reads_bus(t, monitor))).collect();
    let mut auxes: Vec<usize> = (0..s.tracks.len()).filter(|&i| s.tracks.get(i).is_some_and(|t| super::reads_bus(t, monitor))).collect();
    if let Some(depths) = acyclic_aux_depths(s, &auxes, inactive) {
        // Stable sorting preserves session order among auxes at the same longest-path depth.
        auxes.sort_by_key(|&i| depths.get(i).copied().unwrap_or(0));
    } else {
        // A cycle keeps the existing bounded ordering for the entire graph, including any
        // independent acyclic branches. Feedback does not have a finite longest-path depth.
        let depths = bounded_aux_depths(s, inactive, monitor);
        auxes.sort_by_key(|&i| depths.get(i).copied().unwrap_or(0));
    }
    order.extend(auxes);
    order
}

#[derive(Default)]
struct BusDependencies {
    remaining: usize,
    depth: usize,
    last_producer: Option<usize>,
    last_processed: Option<usize>,
    consumers: Vec<usize>,
}

impl BusDependencies {
    fn producer_finished(
        &mut self,
        producer: usize,
        depth: usize,
        depths: &mut [usize],
        waiting: &mut [usize],
        ready: &mut Vec<usize>,
    ) -> Option<()> {
        if self.last_processed == Some(producer) {
            return Some(());
        }
        self.last_processed = Some(producer);
        self.depth = self.depth.max(depth);
        self.remaining = self.remaining.checked_sub(1)?;
        if self.remaining == 0 {
            for &consumer in &self.consumers {
                let depth = depths.get_mut(consumer)?;
                *depth = (*depth).max(self.depth);
                let pending = waiting.get_mut(consumer)?;
                *pending = pending.checked_sub(1)?;
                if *pending == 0 {
                    ready.push(consumer);
                }
            }
        }
        Some(())
    }
}

/// Exact aux-hop depths when the whole Aux/Folder graph is acyclic. Bus joins retain only
/// producer counts and consumers, avoiding a producer-by-consumer adjacency matrix.
fn acyclic_aux_depths(s: &Session, auxes: &[usize], inactive: &RouteSettings) -> Option<Vec<usize>> {
    let mut busses = HashMap::<BusId, BusDependencies>::new();
    for &i in auxes {
        for bus in aux_output_busses(s.tracks.get(i)?, inactive) {
            let dependency = busses.entry(bus).or_default();
            // Output and multiple sends from this producer may name the same bus.
            if dependency.last_producer != Some(i) {
                dependency.last_producer = Some(i);
                dependency.remaining = dependency.remaining.checked_add(1)?;
            }
        }
    }
    let mut depths = vec![0usize; s.tracks.len()];
    let mut ready = Vec::with_capacity(auxes.len());
    let mut waiting = vec![0usize; s.tracks.len()];
    for &i in auxes {
        let pending = waiting.get_mut(i)?;
        for bus in inactive.read_busses(s.tracks.get(i)?) {
            let dependency = busses.entry(bus).or_default();
            if dependency.remaining > 0 {
                dependency.consumers.push(i);
                *pending = pending.checked_add(1)?;
            }
        }
        if *pending == 0 {
            ready.push(i);
        }
    }
    let mut processed = 0usize;
    while let Some(&i) = ready.get(processed) {
        processed = processed.checked_add(1)?;
        let next_depth = depths.get(i)?.checked_add(1)?;
        for bus in aux_output_busses(s.tracks.get(i)?, inactive) {
            busses.get_mut(&bus)?.producer_finished(i, next_depth, &mut depths, &mut waiting, &mut ready)?;
        }
    }
    (processed == auxes.len()).then_some(depths)
}

pub(crate) fn program_output_busses<'a>(t: &'a Track, inactive: &'a RouteSettings) -> impl Iterator<Item = BusId> + 'a {
    let mask = inactive.sends(t.id);
    inactive
        .direct_outputs(t)
        .filter(move |_| !inactive.output(t.id))
        .chain(
            t.mixer
                .sends
                .iter()
                .enumerate()
                .filter_map(move |(slot, send)| send.as_ref().filter(|_| !mask.get(slot).copied().unwrap_or_default()).map(|send| &send.target)),
        )
        .filter_map(|route| if let Route::Bus(bus) = route { Some(*bus) } else { None })
}

fn aux_output_busses<'a>(t: &'a Track, inactive: &'a RouteSettings) -> impl Iterator<Item = BusId> + 'a {
    program_output_busses(t, inactive).chain(inactive.plugin_aux.get(&t.id).into_iter().flatten().copied())
}

/// Hop cap for the bounded depth used when the aux graph has a cycle.
const MAX_BOUNDED_DEPTH: usize = 8;

/// For each track, the bounded depth used for a cyclic graph: the length of the longest chain of
/// Aux/Folder feeders into it (through a bus its input reads and the feeder's output or a send
/// writes), capped at [`MAX_BOUNDED_DEPTH`] hops. One pass per hop over the tracks and their bus
/// writes, so the cost is linear in the routing, not a fresh feeder search per track per
/// sort comparison.
fn bounded_aux_depths(s: &Session, inactive: &RouteSettings, monitor: Option<bool>) -> Vec<usize> {
    let is_aux = |t: &Track| super::reads_bus(t, monitor);
    // Tracks with a feeder chain of the current length ending at them (length 0: every aux).
    let mut reached: Vec<bool> = s.tracks.iter().map(is_aux).collect();
    let mut depths = vec![0usize; s.tracks.len()];
    let mut fed = std::collections::HashSet::<BusId>::new();
    for hop in 1..=MAX_BOUNDED_DEPTH {
        fed.clear();
        for (t, _) in s.tracks.iter().zip(&reached).filter(|(t, r)| **r && is_aux(t)) {
            fed.extend(aux_output_busses(t, inactive));
        }
        let mut any = false;
        for ((t, r), d) in s.tracks.iter().zip(reached.iter_mut()).zip(depths.iter_mut()) {
            *r = inactive.read_busses(t).any(|bus| fed.contains(&bus));
            if *r {
                *d = hop;
                any = true;
            }
        }
        if !any {
            break;
        }
    }
    depths
}

/// Implicit solo: an aux is not muted when a soloed track feeds its input bus.
pub(crate) fn receives_solo(s: &Session, t: &Track) -> bool {
    let Route::Bus(b) = &t.mixer.input else { return false };
    if soundcraft_model::inactive_inputs(&s.edit).any(|id| id == t.id) {
        return false;
    }
    s.tracks.iter().any(|source| {
        ((!soundcraft_model::inactive_outputs(&s.edit).any(|track| track == source.id)
            && (source.mixer.output == Route::Bus(*b) || output_fanout::additional(&s.edit, source.id).any(|route| route == Route::Bus(*b))))
            || source.mixer.sends.iter().enumerate().any(|(slot, send)| {
                send.as_ref().is_some_and(|send| send.target == Route::Bus(*b))
                    && !soundcraft_model::inactive_send_slots(&s.edit).any(|inactive| inactive == (source.id, slot))
            }))
            && solo_source(s, source)
    })
}

/// A track's own solo, or the solo of the active VCA master it belongs to: soloing a VCA solos its members.
fn soloed(s: &Session, t: &Track) -> bool {
    t.mixer.solo || t.mixer.vca.is_some_and(|vid| s.tracks.iter().any(|v| v.id.0 == vid && v.kind == TrackKind::Vca && !v.inactive && v.mixer.solo))
}

/// `t` makes the solo: it plays and is soloed, by itself or through its VCA. A VCA passes no audio, so it is no source.
pub(crate) fn solo_source(s: &Session, t: &Track) -> bool {
    !t.inactive && t.kind != TrackKind::Vca && soloed(s, t)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum FaderListen {
    After,
    Before,
}

pub(crate) fn solo_listen(session: &Session) -> Option<FaderListen> {
    match session.edit.solo_mode.split('+').next() {
        Some("afl") => Some(FaderListen::After),
        Some("pfl") => Some(FaderListen::Before),
        _ => None,
    }
}

pub(crate) fn listen_format(session: &Session) -> soundcraft_model::ChannelFormat {
    soundcraft_model::renderer_monitor::bus(session).map_or_else(|| session.main_format(), |bus| bus.format)
}

/// The solo is on: a track makes it ([`solo_source`]). A soloed VCA with no members solos nothing.
pub(crate) fn any_solo(s: &Session) -> bool {
    s.tracks.iter().any(|t| solo_source(s, t))
}

/// The solo mutes `t`: it is on (`any_solo`, see [`any_solo`]) and `t` is neither soloed, Solo Safe nor fed by a
/// soloed track. A VCA passes no audio, so the solo never mutes it: its fader still drives the members that sound.
pub(crate) fn solo_muted(s: &Session, t: &Track, any_solo: bool) -> bool {
    any_solo && t.kind != TrackKind::Vca && !t.mixer.solo_safe && !soloed(s, t) && !receives_solo(s, t)
}

/// [`solo_muted`] for displays, such as the implied-mute shade of a track's Mute key.
pub fn solo_mutes(s: &Session, t: &Track) -> bool {
    solo_listen(s).is_none() && solo_muted(s, t, any_solo(s))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod processing_order_tests {
    use super::*;
    use soundcraft_model::ChannelFormat;
    use soundcraft_model::SendSlot;

    #[test]
    fn acyclic_bus_joins_use_longest_depth_and_keep_session_order_for_ties() {
        let mut s = Session::default();
        s.add_track(TrackKind::Audio, ChannelFormat::Stereo, None);
        let consumer = s.add_track(TrackKind::Aux, ChannelFormat::Stereo, None);
        let first_root = s.add_track(TrackKind::Aux, ChannelFormat::Stereo, None);
        let second_root = s.add_track(TrackKind::Aux, ChannelFormat::Stereo, None);
        let middle = s.add_track(TrackKind::Folder, ChannelFormat::Stereo, None);
        let first_bus = s.add_bus("First", ChannelFormat::Stereo);
        let join = s.add_bus("Join", ChannelFormat::Stereo);
        s.track_mut(consumer).unwrap().mixer.input = Route::Bus(join);
        let root = s.track_mut(first_root).unwrap();
        root.mixer.output = Route::Main;
        root.mixer.sends[0] = Some(SendSlot::new(Route::Bus(first_bus)));
        let root = s.track_mut(second_root).unwrap();
        root.mixer.output = Route::Bus(join);
        root.mixer.sends[0] = Some(SendSlot::new(Route::Bus(join)));
        root.mixer.sends[1] = Some(SendSlot::new(Route::Bus(join)));
        let folder = s.track_mut(middle).unwrap();
        folder.mixer.input = Route::Bus(first_bus);
        folder.mixer.output = Route::Bus(join);
        folder.mixer.sends[0] = Some(SendSlot::new(Route::Bus(join)));

        assert_eq!(processing_order(&s, &RouteSettings::default(), None), vec![0, 2, 3, 4, 1]);
    }

    #[test]
    fn a_cycle_preserves_bounded_order_for_the_whole_graph() {
        let mut s = Session::default();
        let busses: Vec<_> = (0..10).map(|i| s.add_bus(&format!("Chain {i}"), ChannelFormat::Stereo)).collect();
        let tracks: Vec<_> = (0..10).map(|_| s.add_track(TrackKind::Aux, ChannelFormat::Stereo, None)).collect();
        for (i, id) in tracks.iter().enumerate() {
            let track = s.track_mut(*id).unwrap();
            track.mixer.input = Route::Bus(busses[i]);
            track.mixer.output = if i == 0 { Route::Main } else { Route::Bus(busses[i - 1]) };
        }
        assert_eq!(processing_order(&s, &RouteSettings::default(), None), vec![9, 8, 7, 6, 5, 4, 3, 2, 1, 0]);
        let cycle_bus = s.add_bus("Feedback", ChannelFormat::Stereo);
        let cycle = s.add_track(TrackKind::Aux, ChannelFormat::Stereo, None);
        let track = s.track_mut(cycle).unwrap();
        track.mixer.input = Route::Bus(cycle_bus);
        track.mixer.output = Route::Bus(cycle_bus);

        // Both deepest independent returns tie with the cycle at the legacy eight-hop cap.
        assert_eq!(processing_order(&s, &RouteSettings::default(), None), vec![9, 8, 7, 6, 5, 4, 3, 2, 0, 1, 10]);
    }

    #[test]
    fn an_inactive_aux_output_removes_only_its_own_graph_edge() {
        let mut s = Session::default();
        let bus = s.add_bus("Aux join", ChannelFormat::Stereo);
        let receiver = s.add_track(TrackKind::Aux, ChannelFormat::Stereo, None);
        let producer = s.add_track(TrackKind::Aux, ChannelFormat::Stereo, None);
        s.track_mut(receiver).unwrap().mixer.input = Route::Bus(bus);
        s.track_mut(producer).unwrap().mixer.output = Route::Bus(bus);
        let mut inactive = RouteSettings::default();
        assert_eq!(processing_order(&s, &inactive, None), [1, 0]);

        s.edit.set_flag(&soundcraft_model::inactive_output_flag(producer), true);
        inactive.sync(&s);
        assert_eq!(processing_order(&s, &inactive, None), [0, 1]);
        s.track_mut(producer).unwrap().mixer.sends[0] = Some(SendSlot::new(Route::Bus(bus)));
        assert_eq!(processing_order(&s, &inactive, None), [1, 0]);
    }

    /// The per-track feeder search `bounded_aux_depths` replaced, kept as its reference.
    fn reference_depth(s: &Session, i: usize) -> usize {
        let mut d = 0;
        let mut cur = vec![i];
        for _ in 0..MAX_BOUNDED_DEPTH {
            let inputs: Vec<&Route> = cur.iter().filter_map(|&k| s.tracks.get(k)).map(|t| &t.mixer.input).collect();
            let feeders: Vec<usize> = s
                .tracks
                .iter()
                .enumerate()
                .filter(|(_, t)| matches!(t.kind, TrackKind::Aux | TrackKind::Folder))
                .filter(|(_, t)| {
                    inputs
                        .iter()
                        .any(|r| matches!(r, Route::Bus(_)) && (&&t.mixer.output == r || t.mixer.sends.iter().flatten().any(|sn| &&sn.target == r)))
                })
                .map(|(i, _)| i)
                .collect();
            if feeders.is_empty() {
                break;
            }
            d += 1;
            cur = feeders;
        }
        d
    }

    #[test]
    fn bounded_depths_match_the_per_track_feeder_search() {
        // A small pseudo-random graph of auxes, folders and audio tracks with cycles, joins,
        // sends and unrouted inputs.
        let mut s = Session::default();
        let busses: Vec<_> = (0..6).map(|i| s.add_bus(&format!("B{i}"), ChannelFormat::Stereo)).collect();
        let mut x = 12345u32;
        let mut next = |m: usize| {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (x >> 16) as usize % m
        };
        for i in 0..30 {
            let kind = [TrackKind::Aux, TrackKind::Folder, TrackKind::Audio][next(3)];
            let id = s.add_track(kind, ChannelFormat::Stereo, None);
            let pick = |n: usize| if n < busses.len() { Route::Bus(busses[n]) } else { Route::Main };
            let (input, output, send) = (pick(next(8)), pick(next(8)), pick(next(8)));
            let t = s.track_mut(id).unwrap();
            t.mixer.input = input;
            t.mixer.output = output;
            if i % 2 == 0 {
                t.mixer.sends[0] = Some(SendSlot::new(send));
            }
        }
        let depths = bounded_aux_depths(&s, &RouteSettings::default(), None);
        for (i, (t, depth)) in s.tracks.iter().zip(&depths).enumerate() {
            if matches!(t.kind, TrackKind::Aux | TrackKind::Folder) {
                assert_eq!(*depth, reference_depth(&s, i), "track {i}");
            }
        }
        assert!(depths.contains(&MAX_BOUNDED_DEPTH));
    }

    #[test]
    fn a_large_cyclic_graph_orders_quickly() {
        // Thousands of auxes all reading and writing one bus: every aux feeds every other.
        let mut s = Session::default();
        let bus = s.add_bus("Loop", ChannelFormat::Stereo);
        for _ in 0..3000 {
            let id = s.add_track(TrackKind::Aux, ChannelFormat::Stereo, None);
            let t = s.track_mut(id).unwrap();
            t.mixer.input = Route::Bus(bus);
            t.mixer.output = Route::Bus(bus);
            t.mixer.sends[0] = Some(SendSlot::new(Route::Bus(bus)));
        }
        let start = std::time::Instant::now();
        let order = processing_order(&s, &RouteSettings::default(), None);
        assert!(start.elapsed() < std::time::Duration::from_secs(5), "{:?}", start.elapsed());
        assert_eq!(order, (0..3000).collect::<Vec<_>>());
    }
}
