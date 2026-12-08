//! The SoundCraft mix engine.
//!
//! [`MixEngine::render`] produces one block of the main output for a session at a timeline
//! position: clips (with clip gain and fades) → trim/phase → inserts → pre-fader sends → fader and
//! mute (with automation) → pan → post-fader sends → busses → aux inputs → main → master faders.
//! The same code drives realtime playback and offline bounces, so what you hear is what you get.
//! Steady-state rendering does not allocate.
//!
//! ## Surround
//! The main mix has the format of the session's main output path ([`Session::main_format`]:
//! stereo by default, up to 16 channels such as 7.1.4 or 9.1.6) and every bus has its own format.
//! Channels are in SMPTE / WAV order (L R C LFE Ls Rs …, see
//! [`ChannelFormat::speakers`](soundcraft_model::ChannelFormat::speakers)). Routing a strip into a
//! destination builds a gain matrix per block:
//! - mono/stereo sources into a stereo destination use the stereo pan exactly as before;
//! - into a multichannel destination they use the track's [`SurroundPan`] (pairwise
//!   constant-power panner over the speaker layout, see `soundcraft_dsp::pan::surround_gains`),
//!   or go to L/R with the stereo pan when the track has no surround pan;
//! - sources whose format equals the destination's pass straight through, channel for channel;
//! - other multichannel sources fold to stereo with ITU-R BS.775 coefficients (C and surrounds at
//!   -3 dB, LFE dropped), or map speaker by speaker into other multichannel layouts.
//!
//! ## Plugin instances and threads
//! [`MixEngine::sync`] brings plugin instances in line with the session. Most built-in processors
//! are inexpensive to create there. Hosted plugins and Convolution Reverb are prepared on the
//! realtime host's control thread.
//! - With [`MixEngine::set_external_instances`]`(true)`, the host builds [`instance_specs`] and
//!   prepares their instances with [`InstanceSpec::create`], including stored plugin state and
//!   decoded impulse responses. It hands them over with [`MixEngine::adopt`], and `sync` moves
//!   the matching instance into its slot. A slot awaiting an instance passes audio through.
//! - every instance `sync` replaces or removes (built-in or not) goes to a retired list instead of
//!   being dropped; the host takes it with [`MixEngine::take_retired`] and drops it on the control
//!   thread, so plugin destruction never runs on the audio thread either.
//! - without external instances (the default: offline [`render_range`], bounces, tests) `sync`
//!   prepares all plugins synchronously and drops retired instances at the end of `sync`.
//!
//! An instance starts from its stored state; the insert's parameter values are then applied on
//! top before the first block (the session's values are kept in step with the plugin, including
//! edits made in its own editor, so both agree; the state carries everything else). A host reads
//! states back for saving through each instance's [`Plugin::state_reader`], on its UI thread.
//!
//! A built-in instrument's parameter values are applied the same way. A sample-playing
//! instrument (the Sampler) is handed the decoded audio of its insert's
//! [`Insert::sample`] source straight from the session's pool, shared and never copied.
//!
//! [`Insert::state`]: soundcraft_model::Insert::state
//! [`Insert::sample`]: soundcraft_model::Insert::sample
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

use soundcraft_dsp::pan::{PanLaw, SpeakerPos, SurroundParams, gains};
use soundcraft_dsp::{Plugin, SampleSource, Transport, db_to_gain};
use soundcraft_midi::CtrlKind;
use soundcraft_model::{
    AutoParam, BusId, ChannelFormat, Clip, ClipContent, Route, Session, SourceAudio, Speaker, SurroundPan, Track, TrackId, TrackKind,
};
use soundcraft_time::{Range, Samples, TICKS_PER_QUARTER};
use std::collections::{HashMap, HashSet};
use std::ops::Bound;
use std::sync::Arc;

mod automation;
mod clip_filters;
mod clips;
mod console;
mod drum_pattern;
mod drum_samples;
mod hardware_insert;
mod hardware_sends;
mod instances;
mod key_alignment;
mod live_midi;
mod meter;
mod midi;
mod midi_transposer;
mod mono_effects;
mod mpe;
mod offline;
mod pan;
mod plugin_aux;
mod routing;
mod send_automation;
mod strip;
mod threads;
pub mod tracking_dsp;

use automation::surround::SurroundAutomation;
pub use automation::transport_at;
pub use automation::{FaderAutomation, FaderAutomationSample, VcaMemberLevel};
use automation::{copy_with_gain, pan_at, pan_segment, send_level};
pub use clip_filters::{CLIP_CUT_MAX_HZ, CLIP_CUT_MIN_HZ, CLIP_EQ_BYPASS, ClipInputCut};
pub use clips::{
    AUTO_CLIP_FADE_KEY, CLIP_DYNAMICS_MODE, CLIP_FX_INPUT_INVERT, CLIP_FX_INPUT_TRIM, CLIP_FX_STAGE_ORDER, ClipDynamics, ClipEffectOrder,
    ClipEffectStage, ClipEffectsStatus, MAX_AUTO_CLIP_FADE_MS, automatic_clip_fade_ms, clip_effects_status, render_clip_scrub_span,
    render_clip_source_channel, render_clip_source_span, render_scrub_span,
};
pub use instances::{INSTRUMENT_SLOT, InstanceSpec, NewInstance, PluginFailures, PreparedInstance, create_instance, instance_specs, is_third_party};
use live_midi::MidiThru;
pub use live_midi::{LiveMidi, MAX_MIDI_PORTS, MAX_OWNERS, MidiPorts, has_midi_thru, midi_port_bit, midi_thru, midi_thru_for, midi_thru_target};
pub use meter::{StripDelay, StripMeter};
use midi::sync_sample;
pub use midi::{
    MIDI_CLIP_RTP_PREFIX, MIDI_GLOBAL_PLAYBACK_OFFSET_KEY, MIDI_GLOBAL_PLAYBACK_OFFSET_LIMIT, MIDI_NOTE_CHASE_DISABLED_PREFIX, MIDI_RTP_MAX_DELAY_MS,
    MidiClipRtp, MidiPlaybackNote, MidiPlaybackTransform, MidiRtpQuantize, global_midi_playback_offset, midi_clip_rtp, midi_note_chase_enabled,
    midi_patch_changes, midi_program_notes, midi_rtp_delay_ms, midi_rtp_quantize,
};
pub use midi_transposer::{MIDI_TRANSPOSER_BYPASS_PREFIX, MIDI_TRANSPOSER_PREFIX, MidiTransposer, midi_transposer};
pub use mpe::{MIDI_EXPRESSION_PREFIX, midi_expression_enabled};
pub use offline::{
    MAX_RENDER_SAMPLES, RangeRender, fold_down_stereo, render_aligned_commit_stems, render_bus, render_clips, render_one_clip, render_range,
    render_track_commit_controls, render_track_insert_prefix, render_track_insert_prefix_with_tail, render_track_pre_fader,
    render_track_pre_fader_with_tail, render_track_selection, render_track_selection_cancelable, source_channels, track_insert_tail_end,
};
pub use pan::itu_stereo_fold;
use pan::{PanSpec, apply_matrix_span, build_matrix};
pub use plugin_aux::{AuxOutputPort, plugin_auxiliary_outputs};
pub use routing::solo_mutes;
use routing::{FaderListen, RouteSettings, any_solo, processing_order, structure_fingerprint};
use strip::{Block, BusBuf, LiveInput, SlotCtx, Strip, StripWidths, apply_params, contain_failure, note_insert_latency, process_strip, strip_format};
#[cfg(test)]
use strip::{DelayLine, MAX_LATENCY};
use threads::run_strips;
pub use threads::{mark_audio_thread, on_audio_thread};

/// Top of the clip effects gain slider; a stored or wired gain is clamped to it (#884).
pub const CLIP_FX_MAX_GAIN_DB: f32 = 24.0;
/// Top of a send fader, the same +12 dB `AutoParam::SendLevel` ranges up to (#884).
pub const SEND_LEVEL_MAX_DB: f32 = 12.0;

/// Default (stereo) main mix width. The actual width is [`main_channels`].
pub const MAIN_CHANNELS: usize = 2;

/// Widest strip, bus or main mix (9.1.6 / 3rd-order Ambisonics). Wider formats are truncated.
pub const MAX_CHANNELS: usize = 16;

/// Number of channels used to prepare a track's strip processors for a given width.
pub fn track_processing_width(kind: TrackKind, format: ChannelFormat, main_channels: usize) -> usize {
    match kind {
        TrackKind::Master => main_channels,
        TrackKind::Instrument => format.channels().clamp(2, MAX_CHANNELS),
        _ => format.channels().clamp(1, MAX_CHANNELS),
    }
}

/// For a master assigned to an internal path, use that bus's channel count when preparing inserts.
pub fn master_path_width(session: &Session, track: &Track) -> usize {
    if track.kind == TrackKind::Master
        && let Route::Bus(id) = track.mixer.output
        && let Some(bus) = session.bus(id)
    {
        return bus.format.channels().clamp(1, MAX_CHANNELS);
    }
    main_channels(session)
}

/// Actual channel count a processor at this insert position receives and returns.
pub fn insert_processing_width(track: &Track, main_channels: usize, slot: usize) -> usize {
    StripWidths::new(track, main_channels).through(slot)
}

/// Number of channels of a session's main mix.
pub fn main_channels(s: &Session) -> usize {
    s.main_format().channels().clamp(MAIN_CHANNELS, MAX_CHANNELS)
}

/// A score preview for one instrument, at the start of the next block. Zero velocity releases it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuditionEvent {
    pub track: TrackId,
    pub pitch: u8,
    pub velocity: u8,
}

/// Renders sessions. Keep one per playback stream; plugin state persists across blocks.
pub struct MixEngine {
    sample_rate: f32,
    max_block: usize,
    strips: HashMap<TrackId, Strip>,
    busses: HashMap<BusId, BusBuf>,
    hardware_sends: hardware_sends::HardwareSends,
    main: Vec<Vec<f32>>,
    main_fmt: ChannelFormat,
    /// Separate control-room solo feed; it never changes the authored outputs.
    listen: Vec<Vec<f32>>,
    listen_fmt: ChannelFormat,
    listen_mode: Option<FaderListen>,
    pub meters: HashMap<TrackId, StripMeter>,
    pub main_meter: StripMeter,
    bus_meters: HashMap<BusId, StripMeter>,
    bus_meter_delays: HashMap<BusId, meter::MeterDelay>,
    /// Bus whose audio the main meter displays instead of the main mix.
    meter_source: Option<BusId>,
    input_meter: StripMeter,
    input_meter_delay: meter::MeterDelay,
    pub pan_law: PanLaw,
    /// Last rendered position end (to detect seeks).
    last_end: Samples,
    /// Snapshot key of the session the strips/order were synced to.
    synced: (usize, usize, usize, Option<bool>),
    order: Vec<usize>,
    route_settings: RouteSettings,
    /// Current total compensation delay (samples) of the main mix: the slowest track and aux
    /// returns, and the master faders' inserts.
    pub latency: usize,
    /// Delay already applied to audio written onto busses: the slowest track insert.
    /// A bus render drops this so the bus lines up with the timeline. The extra delay
    /// that lines direct outputs up with aux returns stays in `latency` and is removed
    /// only from the main mix.
    track_latency: usize,
    /// Busses an aux returns onto, and the latency of the slowest aux return: audio written onto
    /// such a bus waits for it, so a bounce of the bus drops it as well.
    aux_fed: Vec<BusId>,
    aux_latency: usize,
    /// Live input for the next block (planar), set by the audio host for input monitoring.
    pub input: Vec<Vec<f32>>,
    /// Live MIDI input for the next block, set by the audio host: record-enabled and
    /// input-monitored MIDI and instrument tracks play it. Keep its capacity; `render` only reads.
    pub midi: Vec<LiveMidi>,
    /// Direct editor previews, independent of the recorded MIDI input feed.
    pub audition: [Option<AuditionEvent>; 2],
    /// Names of the ports the events in `midi` come from (for tracks that listen to one device).
    pub midi_ports: Option<Arc<MidiPorts>>,
    /// Ports ([`midi_port_bit`]) whose events were dropped before this block, set by the audio
    /// host for one block: what they hold is released at its start, before `midi` is played.
    pub midi_lost: u64,
    /// Transport stopped: only monitored inputs sound (no clips).
    pub monitor_only: bool,
    /// While stopped, live audio needs explicit monitoring even on an armed track.
    pub mute_armed_while_stopped: bool,
    /// Recording: record-armed tracks hear their input (auto input).
    pub recording: bool,
    /// The span a punch pass captures into; Auto Input monitors live input only inside it.
    pub punch: Option<Range>,
    clip_midi_activity: bool,
    /// Mix the metronome (Options > Click) into the output. Playback turns this on; offline renders
    /// (bounces, stems, exports) leave it off so the click is never printed into a file.
    pub metronome: bool,
    /// Third-party instances come from [`MixEngine::adopt`] instead of being created in `sync`.
    external: bool,
    /// An offline render: the plugins `sync` creates are told so ([`Plugin::set_offline`]).
    offline: bool,
    /// Instances handed over by the host, waiting for `sync` to place them.
    adopt: HashMap<(TrackId, usize), PreparedInstance>,
    dsp: tracking_dsp::Prepared,
    /// Instances `sync` took out of service, for the host to drop (see [`MixEngine::take_retired`]).
    retired: Vec<Box<dyn Plugin>>,
    /// Ownership workspace reused for parallel strip processing.
    work: Vec<(usize, Strip)>,
    /// Tracks without a playback voice in the current block, silenced before routing.
    voice_muted: std::collections::HashSet<TrackId>,
}

impl MixEngine {
    pub fn new(sample_rate: f32, max_block: usize) -> Self {
        let max_block = max_block.clamp(16, 16_384);
        MixEngine {
            sample_rate: if sample_rate.is_finite() && sample_rate > 0.0 { sample_rate } else { 48_000.0 },
            max_block,
            strips: HashMap::new(),
            busses: HashMap::new(),
            hardware_sends: Default::default(),
            main: vec![vec![0.0; max_block]; MAIN_CHANNELS],
            main_fmt: ChannelFormat::Stereo,
            listen: Vec::new(),
            listen_fmt: ChannelFormat::Stereo,
            listen_mode: None,
            meters: HashMap::new(),
            main_meter: StripMeter::default(),
            bus_meters: HashMap::new(),
            bus_meter_delays: HashMap::new(),
            meter_source: None,
            input_meter: Default::default(),
            input_meter_delay: Default::default(),
            pan_law: PanLaw::Minus3,
            last_end: 0,
            synced: (0, 0, 0, None),
            order: Vec::new(),
            route_settings: RouteSettings::default(),
            latency: 0,
            track_latency: 0,
            aux_fed: Vec::new(),
            aux_latency: 0,
            input: Vec::new(),
            midi: Vec::new(),
            midi_ports: None,
            midi_lost: 0,
            audition: [None; 2],
            monitor_only: false,
            mute_armed_while_stopped: false,
            recording: false,
            punch: None,
            clip_midi_activity: false,
            metronome: false,
            external: false,
            offline: false,
            adopt: HashMap::new(),
            dsp: Default::default(),
            retired: Vec::new(),
            work: Vec::new(),
            voice_muted: std::collections::HashSet::new(),
        }
    }

    /// In realtime mode, plugins that need off-thread preparation arrive via [`MixEngine::adopt`].
    pub fn set_external_instances(&mut self, on: bool) {
        self.external = on;
    }

    /// Offline render (a bounce): plugins created from now on are told they render offline.
    pub fn set_offline(&mut self, on: bool) {
        self.offline = on;
    }

    /// Takes instances created off the audio thread; the next render's `sync` places them.
    /// An earlier instance waiting for the same slot is retired.
    pub fn adopt(&mut self, instances: Vec<PreparedInstance>) {
        for p in instances {
            if let Some(old) = self.adopt.insert((p.track, p.slot), p) {
                self.retired.push(old.plugin);
            }
        }
        // Force a re-sync so waiting slots pick their instance up.
        self.synced = (usize::MAX, usize::MAX, usize::MAX, None);
    }

    /// Replace the tracking DSP set, placing displaced processors on the usual retirement path.
    pub fn install_tracking_dsp(&mut self, prepared: tracking_dsp::Prepared) {
        for strip in self.strips.values_mut() {
            self.retired.extend(strip.dsp_plugins.iter_mut().filter_map(Option::take).map(|slot| slot.plugin));
        }
        self.retired.extend(self.dsp.slots.drain(..).map(|(_, _, slot)| slot.plugin));
        self.dsp = prepared;
        self.synced = (usize::MAX, usize::MAX, usize::MAX, None);
    }

    /// Instances taken out of service since the last call (drop them off the audio thread).
    /// Does not allocate.
    pub fn take_retired(&mut self) -> Vec<Box<dyn Plugin>> {
        std::mem::take(&mut self.retired)
    }

    /// Every instance this engine holds (strips, instruments, clip effects excluded) plus the
    /// retired and waiting ones, leaving the engine empty: hand them to another thread to drop
    /// before replacing the engine.
    pub fn drain_plugins(&mut self) -> Vec<Box<dyn Plugin>> {
        let mut out = std::mem::take(&mut self.retired);
        for st in self.strips.values_mut() {
            for plugin in st.plugins.iter_mut().filter_map(Option::take) {
                plugin.retire_into(&mut out);
            }
            out.extend(st.instrument.take().map(|s| s.plugin));
            out.extend(st.dsp_plugins.iter_mut().filter_map(Option::take).map(|slot| slot.plugin));
        }
        out.extend(self.adopt.drain().map(|(_, p)| p.plugin));
        out.extend(self.dsp.slots.drain(..).map(|(_, _, slot)| slot.plugin));
        self.synced = (usize::MAX, usize::MAX, usize::MAX, None);
        out
    }

    pub fn max_block(&self) -> usize {
        self.max_block
    }

    /// Format of the main mix as of the last sync.
    pub fn main_format(&self) -> ChannelFormat {
        self.main_fmt
    }

    /// Channels of the main mix as of the last sync.
    pub fn main_channels(&self) -> usize {
        self.main.len()
    }

    /// Reset all plugin state (on stop / seek).
    pub fn reset(&mut self) {
        self.audition = [None; 2];
        for s in self.strips.values_mut() {
            for slot in s.plugins.iter_mut().flatten().chain(s.instrument.as_mut()) {
                slot.aux.reset();
            }
            for p in s.plugins.iter_mut().flatten().chain(s.dsp_plugins.iter_mut().flatten()) {
                p.reset_audio();
                p.key_alignment.clear();
                if p.failed && !p.retried {
                    p.failed = false;
                    p.retried = true;
                }
            }
            if let Some(i) = &mut s.instrument {
                s.mpe.release_all(i.plugin.as_mut());
                i.plugin.all_notes_off();
                i.plugin.reset();
                if i.failed && !i.retried {
                    i.failed = false;
                    i.retried = true;
                }
            }
            s.held.clear();
            s.restart_clip_notes = false;
            s.chase = true;
            s.live.clear();
            s.console_tone.clear();
            s.align.clear();
            s.align_pre.clear();
            s.out_extra.clear();
            for fx in s.clip_fx.values_mut() {
                fx.reset();
            }
        }
        // Zeroed in place: rebuilding the entries would allocate on the audio thread at every
        // play, stop and locate.
        self.meters.values_mut().for_each(StripMeter::reset_levels);
        self.main_meter.reset_levels();
        self.clear_meter_history();
    }

    /// [`MixEngine::reset`], then prepares the hosted plugins again: their own `reset` may keep
    /// audio (a VST3 processor's only flushes notes), and activating them again clears it.
    /// Offline only: plugins allocate when they activate.
    pub(crate) fn reset_and_reprepare(&mut self) {
        self.reset();
        let (sr, mb) = (self.sample_rate, self.max_block);
        for s in self.strips.values_mut() {
            for p in s.plugins.iter_mut().flatten().chain(s.instrument.as_mut()) {
                if is_third_party(&p.id) {
                    p.plugin.prepare(sr, mb, p.ch);
                }
            }
        }
    }

    /// Main-thread time for every plugin ([`Plugin::idle`]): offline renders give it between
    /// blocks, the audio thread never does. True when an insert's or an instrument's latency
    /// changed (both are delay-compensated).
    pub(crate) fn idle_plugins(&mut self) -> bool {
        let mut changed = false;
        for s in self.strips.values_mut() {
            for p in s.plugins.iter_mut().flatten().chain(s.instrument.as_mut()) {
                let before = p.plugin.latency();
                p.plugin.idle();
                changed |= p.plugin.latency() != before;
            }
        }
        changed
    }

    /// Bring plugin instances in line with the session (creates/destroys as needed). Allocates;
    /// call outside the realtime thread when the document changes, or let `render` do it.
    pub fn sync(&mut self, s: &Session) {
        let mb = self.max_block;
        let hardware_inserts = hardware_insert::bindings(s, self.hardware_sends.device_channels());
        let main_ch = main_channels(s);
        self.main_fmt = s.main_format();
        if self.main.len() != main_ch {
            self.main = vec![vec![0.0; mb]; main_ch];
        }
        let listen = routing::solo_listen(s);
        if listen.is_some() {
            self.listen_fmt = routing::listen_format(s);
            self.listen.resize_with(self.listen_fmt.channels(), || vec![0.0; mb]);
        }
        let mut cx =
            SlotCtx { sr: self.sample_rate, mb, external: self.external, offline: self.offline, adopt: &mut self.adopt, retired: &mut self.retired };
        let gone: Vec<TrackId> = self.strips.keys().filter(|id| s.track(**id).is_none()).copied().collect();
        for id in gone {
            self.meters.remove(&id);
            if let Some(mut st) = self.strips.remove(&id) {
                for p in st.plugins.drain(..) {
                    cx.retire(p);
                }
                cx.retire(st.instrument.take());
                for plugin in st.dsp_plugins.iter_mut().filter_map(Option::take) {
                    cx.retire(Some(plugin));
                }
            }
        }
        self.route_settings.sync(s);
        for (track, index, slot) in self.dsp.slots.drain(..) {
            if s.track(track).is_some() && index < soundcraft_model::INSERT_SLOTS {
                let strip = self.strips.entry(track).or_insert_with(Strip::new);
                cx.retire(strip.dsp_plugins[index].replace(slot));
            } else {
                cx.retire(Some(slot));
            }
        }
        let console_post_inserts: HashSet<_> = soundcraft_model::console::post_insert_tracks(&s.edit).collect();
        let console_bypassed: HashSet<_> = soundcraft_model::console::bypassed_tracks(&s.edit).collect();
        for t in &s.tracks {
            let widths = StripWidths::new(t, master_path_width(s, t));
            let ch = widths.through(usize::MAX);
            let strip = self.strips.entry(t.id).or_insert_with(Strip::new);
            use soundcraft_model::tracking_dsp as policy;
            use tracking_dsp::{InsertStatus, Status};
            let allocation = self.dsp.paths.get(&t.id);
            let direct = policy::requested(s, t);
            let inherited = allocation.is_some_and(|plan| plan.inherited);
            strip.dsp_insert_status.fill(InsertStatus::Host);
            strip.dsp_status = if self.offline || !s.edit.flag(policy::ENABLED) || t.inactive || t.frozen {
                Status::Host
            } else if policy::pinned(s, t.id) {
                Status::HostPinned
            } else if !direct && !inherited {
                Status::Host
            } else if !self.dsp.online {
                Status::Unavailable
            } else {
                if let Some(plan) = allocation.filter(|plan| plan.inherited != direct) {
                    for (index, (&state, insert)) in plan.inserts.iter().zip(&t.mixer.inserts).enumerate() {
                        let Some(insert) = insert.as_ref().filter(|insert| insert.active && !insert.bypass) else { continue };
                        if state == InsertStatus::Capacity
                            || strip.dsp_plugins[index].as_ref().is_some_and(|slot| slot.id == insert.plugin && slot.ch == widths.through(index))
                        {
                            strip.dsp_insert_status[index] = state;
                        }
                    }
                }
                if strip.dsp_insert_status.iter().any(|state| matches!(state, InsertStatus::Direct | InsertStatus::Inherited)) {
                    if inherited { Status::Inherited } else { Status::Active }
                } else if strip.dsp_insert_status.contains(&InsertStatus::Capacity) {
                    Status::CapacityUnavailable
                } else {
                    Status::NoCompatibleInsert
                }
            };
            if strip.dsp_status.active()
                && let Some(plan) = allocation.filter(|plan| plan.inherited != direct)
            {
                self.route_settings.set_dsp_failures(t.id, &plan.routes);
            }
            let external_insert = hardware_inserts.iter().find(|(track, _)| *track == t.id).map(|(_, binding)| *binding);
            strip.hardware_insert.sync(external_insert, mb);
            strip.offline_hardware = self.offline || !self.external;
            strip.key_inputs = self.route_settings.keys(t.id);
            strip.input_inactive = self.route_settings.input(t.id);
            strip.renderer_return = strip::RendererReturn::of(s, t);
            strip.set_console_track(console_post_inserts.contains(&t.id), console_bypassed.contains(&t.id));
            strip.ignore_reported_delay = false;
            strip.manual_delay = 0;
            if strip.buf.len() != ch || strip.buf.first().map_or(0, Vec::len) != mb {
                strip.clip_fx.clear();
                strip.buf = vec![vec![0.0; mb]; ch];
                strip.console_tone.clear();
            }
            if t.kind == TrackKind::Master
                && self.route_settings.output(t.id)
                && let Some(meter) = self.meters.get_mut(&t.id)
            {
                meter.peak.fill(0.0);
                meter.peaks.fill(0.0);
                meter.gain_reduction_db = 0.0;
                meter.delay = None;
            }
            if listen == Some(FaderListen::Before) && is_live(t) {
                strip.pre.resize_with(ch, Vec::new);
                for samples in &mut strip.pre {
                    if samples.capacity() < mb {
                        samples.reserve(mb - samples.len());
                    }
                }
            }
            if t.inactive {
                strip.console_tone.clear();
                strip.clear_key_alignment();
                if let Some(meter) = self.meters.get_mut(&t.id) {
                    meter.console_activity = None;
                    meter.send_peaks.fill(0.0);
                }
            }
            let frozen = instances::frozen_input(s, t, &widths);
            strip.widen_at = widths.widen_at.filter(|&slot| !frozen.is_some_and(|(cache, _)| cache.covers(slot)));
            if strip.frozen_audio.is_some() != frozen.is_some() {
                strip.clip_fx.clear();
                strip.console_tone.clear();
                strip.held.clear();
                strip.chase = true;
            }
            strip.frozen_audio = frozen.map(|(_, audio)| Arc::clone(audio));
            while strip.plugins.len() > t.mixer.inserts.len() {
                let p = strip.plugins.pop().flatten();
                cx.retire(p);
            }
            strip.plugins.resize_with(t.mixer.inserts.len(), || None);
            for (idx, (slot, ins)) in strip.plugins.iter_mut().zip(t.mixer.inserts.iter()).enumerate() {
                let ch = widths.through(idx);
                let media_key = ins.as_ref().and_then(|i| instances::insert_media(s, i)).map(|audio| Arc::as_ptr(audio) as usize);
                let want = ins.as_ref().filter(|insert| insert.active && !frozen.is_some_and(|(cache, _)| cache.covers(idx)));
                let mono = ch > 1
                    && want.is_some_and(|insert| soundcraft_model::multi_mono::supported(&insert.plugin))
                    && soundcraft_model::multi_mono::enabled(&s.edit, t.id, idx);
                match want {
                    Some(i)
                        if slot.as_ref().is_none_or(|p| p.id != i.plugin || p.ch != ch || p.media_key != media_key || p.mono.is_some() != mono)
                            || cx.waiting(t.id, idx) =>
                    {
                        let old = slot.take();
                        cx.retire(old);
                        *slot = cx.make(t.id, idx, i, ch, s, mono);
                    }
                    None => {
                        let old = slot.take();
                        cx.retire(old);
                    }
                    _ => {}
                }
                if let (Some(i), Some(slot)) = (want, slot)
                    && slot.mono.is_some()
                {
                    slot.sync_mono_settings(i, soundcraft_model::multi_mono::settings(&s.edit, t.id, idx));
                }
            }
            for (index, slot) in strip.plugins.iter_mut().enumerate() {
                if let Some(slot) = slot {
                    slot.aux.configure(s, t.id, Some(index), &slot.id, mb);
                }
            }
            let want = t.instrument.as_ref().filter(|_| frozen.is_none());
            let ich = ch.max(2);
            let wanted =
                want.map(|insert| (insert.plugin.as_str(), ich, instances::insert_media(s, insert).map(|audio| Arc::as_ptr(audio) as usize)));
            if strip.instrument.as_ref().map(|p| (p.id.as_str(), p.ch, p.media_key)) != wanted
                || (want.is_some() && cx.waiting(t.id, INSTRUMENT_SLOT))
            {
                let mut old = strip.instrument.take();
                if let Some(instrument) = &mut old {
                    strip.live.release_audition(instrument.plugin.as_mut());
                }
                cx.retire(old);
                strip.instrument = want.and_then(|i| cx.make(t.id, INSTRUMENT_SLOT, i, ich, s, false));
                strip.sample = None;
                strip.drum_samples.clear();
                strip.drum_round_robin = 0;
            }
            if t.inactive
                && let Some(instrument) = &mut strip.instrument
            {
                strip.live.release_audition(instrument.plugin.as_mut());
            }
            if let Some(slot) = &mut strip.instrument {
                slot.aux.configure(s, t.id, None, &slot.id, mb);
            }
            sync_sample(strip, want, s);
            if want.is_some_and(|i| i.plugin == soundcraft_model::drum_samples::DRUM_SYNTH_ID) {
                drum_samples::sync(strip, want, s);
            }
        }
        for track in soundcraft_model::ignored_reported_delays(&s.edit) {
            if let Some(strip) = self.strips.get_mut(&track) {
                strip.ignore_reported_delay = true;
            }
        }
        for (track, samples) in soundcraft_model::manual_delay_offsets(&s.edit) {
            if s.track(track).is_some_and(|track| soundcraft_model::supports_manual_delay(track.kind))
                && let Some(strip) = self.strips.get_mut(&track)
            {
                strip.manual_delay = samples;
            }
        }
        for track in soundcraft_model::bypassed_manual_delays(&s.edit) {
            if let Some(strip) = self.strips.get_mut(&track) {
                strip.manual_delay = 0;
            }
        }
        // Instances nobody claimed (the session changed again before they arrived).
        let leftovers: Vec<(TrackId, usize)> = cx.adopt.keys().copied().collect();
        for k in leftovers {
            if let Some(p) = cx.adopt.remove(&k) {
                cx.retired.push(p.plugin);
            }
        }
        if !self.external {
            self.retired.clear();
        }
        for b in &s.busses {
            let n = b.format.channels().clamp(1, MAX_CHANNELS);
            let bus = self.busses.entry(b.id).or_insert_with(|| BusBuf {
                fmt: b.format,
                buf: Vec::new(),
                age: send_automation::SignalAge::Empty,
                masters: Vec::new(),
                mastered: false,
            });
            bus.fmt = b.format;
            bus.masters.clear();
            if bus.buf.len() != n {
                bus.buf = vec![vec![0.0; mb]; n];
            }
        }
        for track in s.tracks.iter().filter(|track| track.kind == TrackKind::Master && !track.inactive) {
            if let Route::Bus(id) = track.mixer.output
                && !self.route_settings.output(track.id)
                && let Some(bus) = self.busses.get_mut(&id)
            {
                bus.masters.push(track.id);
            }
        }
        self.busses.retain(|id, _| s.bus(*id).is_some());
        self.hardware_sends.sync(s, mb);
        self.hardware_sends.extend_physical(hardware_insert::output_width(&hardware_inserts), mb);
        self.bus_meters.retain(|id, _| self.busses.contains_key(id));
        self.bus_meter_delays.retain(|id, _| self.busses.contains_key(id));
    }

    /// Re-syncs plugin instances and the routing order when the session's structure changed
    /// since the last sync (or instances were adopted). `render` calls it; a realtime host may
    /// also call it right after swapping sessions so slots are filled before playback starts.
    pub fn ensure_synced(&mut self, s: &Session) {
        let bus_monitor = self.bus_monitor();
        let order_monitor =
            bus_monitor.filter(|_| s.tracks.iter().any(|t| t.kind == TrackKind::Audio && !t.frozen && matches!(t.mixer.input, Route::Bus(_))));
        let key = (structure_fingerprint(s), s.tracks.len(), s.busses.len(), order_monitor);
        if key != self.synced {
            self.sync(s);
            self.order = processing_order(s, &self.route_settings, bus_monitor);
            self.synced = key;
        }
    }

    fn bus_monitor(&self) -> Option<bool> {
        (self.external && !self.offline).then_some(if self.monitor_only { !self.mute_armed_while_stopped } else { self.recording })
    }

    /// Inspect the prepared processors at a stopped position without consuming audio.
    pub fn reported_path_latency(&mut self, s: &Session, pos: Samples) -> usize {
        self.ensure_synced(s);
        let blk = Block {
            pos,
            frames: 0,
            any_solo: false,
            pre_fader_listen: false,
            automation_suspended: s.edit.flag(soundcraft_model::AUTOMATION_SUSPENDED),
            click_track: None,
            console: Default::default(),
            console_tone: None,
        };
        let (mut tracks, mut masters) = (0, 0_usize);
        let pdc = s.edit.delay_compensation;
        let bus_monitor = self.bus_monitor();
        for track in s.tracks.iter().filter(|track| {
            !track.inactive && track.kind != TrackKind::Vca && (track.kind != TrackKind::Master || !self.route_settings.output(track.id))
        }) {
            let Some(strip) = self.strips.get_mut(&track.id) else { continue };
            note_insert_latency(track, strip, blk, &s.edit);
            if track.kind == TrackKind::Master {
                if !matches!(track.mixer.output, Route::Bus(_)) {
                    masters = masters.saturating_add(strip.compensation_latency());
                }
            } else if !reads_bus(track, bus_monitor) {
                strip.set_reported_latency(strip.reported_latency.saturating_add(strip.instrument_latency()));
                tracks = tracks.max(strip.alignment_floor());
            }
        }
        let returns = self.aux_latency_floor(s, bus_monitor);
        self.note_aux_bus_outputs(s);
        self.meters.values_mut().for_each(|meter| meter.delay = None);
        for track in s.tracks.iter().filter(|track| {
            !track.inactive && track.kind != TrackKind::Vca && (track.kind != TrackKind::Master || !self.route_settings.output(track.id))
        }) {
            let master_delay = self.input_master_delay(track);
            let Some(strip) = self.strips.get(&track.id) else { continue };
            let compensation = if !pdc || track.kind == TrackKind::Master || self.bypasses_monitor_alignment(track) {
                0
            } else if reads_bus(track, bus_monitor) {
                strip.alignment_delay(returns.saturating_sub(master_delay))
            } else {
                strip.alignment_delay(tracks) + if self.waits_for_aux_output(track) { returns } else { 0 }
            };
            self.meters.entry(track.id).or_default().delay = Some(StripDelay { reported: strip.reported_latency, compensation });
        }
        if pdc { tracks.saturating_add(returns).saturating_add(masters) } else { 0 }
    }

    /// Render `frames` (≤ max_block) samples starting at `pos` into `out` (≥ 2 channels).
    pub fn render(&mut self, s: &Session, pos: Samples, frames: usize, out: &mut [Vec<f32>]) {
        let frames = frames.min(self.max_block);
        self.begin_block(s, pos, frames);
        for strip in self.strips.values_mut() {
            strip.hardware_insert.begin(self.input.len());
        }
        // A stopped transport would play the same part of a beat on every monitoring block.
        // Only playback enables the metronome. Offline renders never print it.
        let click_enabled = self.metronome && !self.monitor_only && s.edit.click && (!s.edit.flag("click.only_during_record") || self.recording);
        let click_track = click_enabled.then(|| soundcraft_model::metronome::routed_track(s)).flatten();
        let console = soundcraft_model::console::ConsoleColoration::of(&s.edit);
        let blk = Block {
            pos,
            frames,
            any_solo: routing::solo_listen(s).is_none() && any_solo(s),
            pre_fader_listen: self.listen_mode == Some(FaderListen::Before),
            automation_suspended: s.edit.flag(soundcraft_model::AUTOMATION_SUSPENDED),
            click_track,
            console,
            console_tone: console::ToneFilter::new(console, self.sample_rate),
        };
        let order = std::mem::take(&mut self.order);
        let bus_monitor = self.bus_monitor();
        // Phase 1: independent strips (audio, instrument, MIDI), in parallel except on the audio thread.
        let mut work = std::mem::take(&mut self.work);
        work.clear();
        for &i in &order {
            let Some(t) = s.tracks.get(i).filter(|t| is_live(t) && !reads_bus(t, bus_monitor)) else { continue };
            if let Some(st) = self.strips.remove(&t.id) {
                work.push((i, st));
            }
        }
        for (_, st) in work.iter_mut() {
            if st.scratch.len() < self.max_block {
                st.scratch.resize(self.max_block, 0.0);
            }
        }
        let busses = std::mem::take(&mut self.busses);
        let midi_thru = MidiThru::of(s);
        let live_in = self.live_input(midi_thru, s);
        run_strips(&mut work, |(i, st)| {
            if let Some(t) = s.tracks.get(*i) {
                process_strip(s, t, st, &busses, &live_in, blk);
            }
        });
        let (_, waiting, off) = voice_slots(s, pos, frames);
        self.voice_muted.clear();
        self.voice_muted.extend(waiting);
        self.voice_muted.extend(off);
        for (i, st) in &mut work {
            let Some(track) = s.tracks.get(*i) else { continue };
            if self.voice_muted.contains(&track.id) {
                for channel in &mut st.buf {
                    channel.iter_mut().take(frames).for_each(|sample| *sample = 0.0);
                }
            }
        }
        self.busses = busses;
        // Delay compensation: align every strip to the slowest. Direct-to-main outputs also wait
        // for the slowest aux return. Aux latency has to be read before those outputs are routed,
        // or the first block (and a one-block bounce probe) still sees zero.
        let law = match soundcraft_model::stereo_pan_depth(&s.edit) {
            Some(0.0) => PanLaw::Zero,
            Some(-3.0) => PanLaw::Minus3,
            Some(-4.5) => PanLaw::Minus4_5,
            Some(-6.0) => PanLaw::Minus6,
            _ => self.pan_law,
        };
        self.compensate_delay(s, &mut work, blk, law);
        self.work = work;
        self.render_auxes(s, &order, blk, midi_thru, law);
        self.order = order;
        self.render_masters(s, blk);
        // Projects with the standalone metronome retain their post-master click.
        if click_enabled && click_track.is_none() {
            click::render(s, pos, frames, &mut self.main);
        }
        self.hardware_sends.sum(frames);
        for strip in self.strips.values() {
            if let Some((first, signal)) = strip.hardware_insert.output() {
                self.hardware_sends.add_physical(first, signal, frames);
            }
        }
        self.write_output(frames, out);
    }

    /// The current control-room solo feed, when a listen mode has eligible soloed tracks.
    pub fn listen_audio(&self) -> Option<&[Vec<f32>]> {
        self.listen_mode.map(|_| self.listen.as_slice())
    }

    /// Whether the last rendered block sent MIDI events from a session clip.
    pub fn clip_midi_activity(&self) -> bool {
        self.clip_midi_activity
    }

    /// The live audio and MIDI input of the block.
    fn live_input(&self, midi_thru: MidiThru, session: &Session) -> LiveInput<'_> {
        LiveInput {
            input: &self.input,
            bus_monitor: self.bus_monitor(),
            midi: &self.midi,
            audition: &self.audition,
            ports: self.midi_ports.as_deref(),
            midi_lost: self.midi_lost,
            midi_thru,
            monitor_only: self.monitor_only,
            mute_armed_while_stopped: self.mute_armed_while_stopped,
            recording: self.recording,
            low_latency_monitoring: session.edit.flag("options.low_latency_monitoring"),
            punch: self.punch,
        }
    }

    /// Release held notes that used previous clip properties, without resetting other tracks or live input.
    pub fn refresh_midi_clip_rtp(&mut self, previous: &Session, next: &Session, pos: Samples) {
        let offset_changed = global_midi_playback_offset(previous) != global_midi_playback_offset(next);
        for track in previous.tracks.iter().filter(|track| track.kind.is_midi()) {
            if let Some(strip) = self.strips.get_mut(&track.id) {
                if offset_changed && strip.clips_played {
                    strip.chase = true;
                }
                if !strip.held.is_empty() && (offset_changed || midi::held_clip_notes_changed(previous, next, track, pos, &strip.held)) {
                    strip.restart_clip_notes = true;
                }
            }
        }
    }

    /// Whether a stopped block is needed to release a monitored instrument or render an audition tail.
    pub fn has_pending_live_midi(&self, session: &Session) -> bool {
        session.tracks.iter().filter(|track| track.kind.is_midi() && !track.inactive).any(|track| {
            self.strips.get(&track.id).is_some_and(|strip| {
                (strip.live.touched() || strip.live.audition_pending() || strip.mpe.pending())
                    && strip.instrument.as_ref().is_some_and(|instrument| !instrument.failed)
            })
        })
    }

    /// Silence what a seek leaves ringing, sync to the session and clear the block's accumulators.
    fn begin_block(&mut self, s: &Session, pos: Samples, frames: usize) {
        // While stopped (monitoring only) the position stands still: that is not a seek, and
        // notes played live keep sounding.
        if !self.monitor_only {
            if pos != self.last_end {
                self.clear_meter_history();
                // Seek: silence held notes and ringing plugins.
                for st in self.strips.values_mut() {
                    if let Some(i) = &mut st.instrument {
                        st.mpe.release_all(i.plugin.as_mut());
                        i.plugin.all_notes_off();
                    }
                    st.held.clear();
                    st.restart_clip_notes = false;
                    st.chase = true;
                    st.live.clear();
                    st.console_tone.clear();
                    st.clear_key_alignment();
                }
            }
            self.last_end = pos.saturating_add(frames as i64);
        }
        self.ensure_synced(s);
        self.meter_source = s.edit.values.get("meter.source_bus").filter(|value| **value >= 0.0).map(|value| BusId(*value as u64));
        self.listen_mode = routing::solo_listen(s).filter(|_| s.tracks.iter().any(|track| is_live(track) && routing::solo_source(s, track)));
        if self.listen_mode.is_some() {
            for channel in &mut self.listen {
                channel[..frames].fill(0.0);
            }
        }
        self.main_meter.console_activity = None;
        self.hardware_sends.clear(frames);
        for b in self.busses.values_mut() {
            b.age = send_automation::SignalAge::Empty;
            b.mastered = false;
            for c in b.buf.iter_mut() {
                c.iter_mut().take(frames).for_each(|x| *x = 0.0);
            }
        }
        for c in &mut self.main {
            c.iter_mut().take(frames).for_each(|x| *x = 0.0);
        }
    }

    fn note_aux_bus_outputs(&mut self, s: &Session) {
        self.aux_fed.clear();
        let bus_monitor = self.bus_monitor();
        if s.edit.delay_compensation {
            for t in s.tracks.iter().filter(|t| reads_bus(t, bus_monitor) && is_live(t)) {
                if self.route_settings.output(t.id) {
                    continue;
                }
                for route in self.route_settings.direct_outputs(t) {
                    if let Route::Bus(bus) = route
                        && !self.aux_fed.contains(bus)
                    {
                        self.aux_fed.push(*bus);
                    }
                }
            }
        }
    }

    /// Only an armed Audio strip actively listening to its input skips parallel alignment.
    /// Its inserts and all compensation for the other playback tracks remain in the graph.
    fn bypasses_monitor_alignment(&self, track: &Track) -> bool {
        if track.kind != TrackKind::Audio
            || !track.mixer.record_arm
            || track.frozen
            || self.route_settings.input(track.id)
            || self.route_settings.force_monitor_compensation(track.id)
        {
            return false;
        }
        let automatic = if self.monitor_only { !self.mute_armed_while_stopped } else { self.recording };
        match &track.mixer.input {
            Route::Bus(_) => monitors_bus(track, self.bus_monitor()),
            Route::None => false,
            _ => !self.input.is_empty() && (track.mixer.input_monitor || automatic),
        }
    }

    fn waits_for_aux_output(&self, track: &Track) -> bool {
        self.route_settings.direct_outputs(track).any(|route| route_waits_for_aux(route, &self.aux_fed))
    }

    /// Delay compensation for the independent strips (`work`), then route them back into the engine.
    fn compensate_delay(&mut self, s: &Session, work: &mut Vec<(usize, Strip)>, blk: Block, law: PanLaw) {
        let frames = blk.frames;
        let pdc = s.edit.delay_compensation;
        let bus_monitor = self.bus_monitor();
        if pdc {
            for t in s.tracks.iter().filter(|t| reads_bus(t, bus_monitor) && !t.inactive) {
                if let Some(st) = self.strips.get_mut(&t.id) {
                    note_insert_latency(t, st, blk, &s.edit);
                }
            }
        }
        // The master faders' inserts delay the whole main mix, so their latency is part of the
        // mix's too (the faders run one after the other: it adds up).
        let mut lmax_m = 0usize;
        if pdc {
            for t in s.tracks.iter().filter(|t| t.kind == TrackKind::Master && !t.inactive && !self.route_settings.output(t.id)) {
                if let Some(st) = self.strips.get_mut(&t.id) {
                    note_insert_latency(t, st, blk, &s.edit);
                    if !matches!(t.mixer.output, Route::Bus(_)) {
                        lmax_m = lmax_m.saturating_add(st.compensation_latency());
                    }
                }
            }
        }
        let lmax_t = if pdc { work.iter().map(|(_, st)| st.alignment_floor()).max().unwrap_or(0) } else { 0 };
        let lmax_a = if pdc { self.aux_latency_floor(s, bus_monitor) } else { 0 };
        self.track_latency = lmax_t;
        self.latency = lmax_t + lmax_a + lmax_m;
        // An aux that returns onto a bus delays it by the slowest aux return, so the tracks routed
        // to that bus wait as well (as the ones routed to the main mix do) and the bus lines up.
        self.aux_latency = lmax_a;
        self.note_aux_bus_outputs(s);
        for (i, st) in work.iter_mut() {
            let Some(t) = s.tracks.get(*i) else { continue };
            let ch = st.buf.len();
            let align_monitor = !self.bypasses_monitor_alignment(t);
            st.set_monitor_alignment_bypassed(!align_monitor);
            let align = if pdc && align_monitor { st.alignment_delay(lmax_t) } else { 0 };
            st.align.set(align, ch);
            st.align.process(&mut st.buf, frames);
            st.send_post_age = st.send_post_age.delayed(st.align.len);
            if strip::needs_pre_fader_audio(s, t, blk) {
                st.align_pre.set(align, ch);
                st.align_pre.process(&mut st.pre, frames);
                st.send_pre_age = st.send_pre_age.delayed(st.align_pre.len);
            }
            st.out_extra.set(if align_monitor && self.waits_for_aux_output(t) { lmax_a } else { 0 }, ch);
        }
        for (i, st) in work.iter_mut() {
            if let Some(t) = s.tracks.get(*i) {
                self.route_strip(t, st, blk, law, s);
            }
        }
        self.clip_midi_activity = false;
        for (i, st) in work.drain(..) {
            self.clip_midi_activity |= st.clip_midi_activity;
            if let Some(t) = s.tracks.get(i) {
                self.strips.insert(t.id, st);
            }
        }
    }

    /// Phase 2: auxes in dependency order (they read busses).
    fn render_auxes(&mut self, s: &Session, order: &[usize], blk: Block, midi_thru: MidiThru, law: PanLaw) {
        let frames = blk.frames;
        let pdc = s.edit.delay_compensation;
        let lmax_a = self.aux_latency;
        let bus_monitor = self.bus_monitor();
        let transport = transport_at(s, blk.pos, !self.monitor_only, self.recording);
        for t in order.iter().filter_map(|&i| s.tracks.get(i)).filter(|t| is_live(t) && reads_bus(t, bus_monitor)) {
            self.finish_input_busses(s, t, &transport, blk);
            let Some(mut st) = self.strips.remove(&t.id) else { continue };
            if st.scratch.len() < self.max_block {
                st.scratch.resize(self.max_block, 0.0);
            }
            let compensated = lmax_a.saturating_sub(self.input_master_delay(t));
            let align_monitor = !self.bypasses_monitor_alignment(t);
            st.set_monitor_alignment_bypassed(!align_monitor);
            let live_in = self.live_input(midi_thru, s);
            st.key_program_budget = pdc.then(|| if align_monitor { st.alignment_delay(compensated) } else { 0 });
            st.frozen_input_delay = self.track_latency;
            process_strip(s, t, &mut st, &self.busses, &live_in, blk);
            let ch = st.buf.len();
            let tail_alignment = if pdc && align_monitor { st.alignment_delay(compensated).saturating_sub(st.key_program_delay) } else { 0 };
            st.align.set(tail_alignment, ch);
            st.align.process(&mut st.buf, frames);
            st.send_post_age = st.send_post_age.delayed(st.align.len);
            st.out_extra.set(0, ch);
            self.route_strip(t, &mut st, blk, law, s);
            self.strips.insert(t.id, st);
        }
    }

    /// A bus is processed after its upstream contributors and before its first downstream reader.
    fn finish_input_busses(&mut self, s: &Session, track: &Track, transport: &Transport, block: Block) {
        let program = match track.mixer.input {
            Route::Bus(id) if !self.route_settings.input(track.id) => Some(id),
            _ => None,
        };
        for id in program.into_iter().chain(self.route_settings.keys(track.id).into_iter().flatten()) {
            if let Some(path) = self.busses.get_mut(&id) {
                finish_bus(s, path, &mut self.strips, &mut self.meters, transport, block);
            }
        }
    }

    /// Finish unconsumed bus sends for metering and offline delivery, then process the main path.
    fn render_masters(&mut self, s: &Session, block: Block) {
        let transport = transport_at(s, block.pos, !self.monitor_only, self.recording);
        for path in self.busses.values_mut() {
            finish_bus(s, path, &mut self.strips, &mut self.meters, &transport, block);
        }
        for t in s
            .tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Master && !t.inactive && !self.route_settings.output(t.id) && !matches!(t.mixer.output, Route::Bus(_)))
        {
            if let Some(strip) = self.strips.get_mut(&t.id) {
                process_master_path(s, t, strip, &mut self.main, self.meters.entry(t.id).or_default(), &transport, block);
            }
        }
    }

    /// Copy the main mix to `out`.
    fn write_output(&mut self, frames: usize, out: &mut [Vec<f32>]) {
        // Output: min(out.len(), main channels) channels; any further output channels are silent.
        for (c, o) in out.iter_mut().enumerate() {
            let src = self.main.get(c);
            for i in 0..frames {
                let v = src.and_then(|m| m.get(i)).copied().unwrap_or(0.0);
                if let Some(d) = o.get_mut(i) {
                    *d = if v.is_finite() { v } else { 0.0 };
                }
            }
        }
        self.main_meter.measure(&self.main, frames, 0.0);
        if let Some(bus) = self.meter_source.and_then(|id| self.busses.get(&id)) {
            self.main_meter.measure(&bus.buf, frames, 0.0);
        }
    }

    /// Measure destination peaks from the completed bus buffers. Playback calls this after each
    /// rendered block; offline bounces do not need meter samples.
    pub fn measure_bus_peaks(&mut self, frames: usize) -> &HashMap<BusId, StripMeter> {
        self.measure_bus_peaks_for_output(frames, false)
    }

    /// Measure the bus meters immediately or at the same timeline age as the main output.
    pub fn measure_bus_peaks_for_output(&mut self, frames: usize, align: bool) -> &HashMap<BusId, StripMeter> {
        let frames = frames.min(self.max_block);
        if !align {
            self.bus_meter_delays.clear();
        }
        for (id, bus) in &self.busses {
            if align && self.latency > 0 {
                let age = match bus.age {
                    send_automation::SignalAge::Known(age) => {
                        let masters = bus.masters.iter().filter_map(|id| self.strips.get(id));
                        masters.fold(usize::try_from(age).unwrap_or(usize::MAX), |age, strip| age.saturating_add(strip.reported_latency))
                    }
                    _ => self.bus_latency(*id, true),
                };
                let history = self.bus_meter_delays.entry(*id).or_default();
                let remaining = if bus.age == send_automation::SignalAge::Empty && history.frames > 0 {
                    history.frames
                } else {
                    self.latency.saturating_sub(age)
                };
                history.measure(self.bus_meters.entry(*id).or_default(), &bus.buf, frames, remaining);
            } else {
                self.bus_meter_delays.remove(id);
                self.bus_meters.entry(*id).or_default().measure(&bus.buf, frames, 0.0);
            }
        }
        &self.bus_meters
    }

    /// Hardware input meters read the raw inputs, independently of track routing or fader levels.
    pub fn measure_input_peaks(&mut self, frames: usize, align: bool) -> &[f32] {
        let delay = if align { self.latency } else { 0 };
        self.input_meter_delay.measure(&mut self.input_meter, &self.input, frames.min(self.max_block), delay);
        &self.input_meter.peaks
    }

    fn clear_meter_history(&mut self) {
        self.input_meter_delay.clear();
        for history in self.bus_meter_delays.values_mut() {
            history.clear();
        }
    }

    /// The delay-compensation latency written onto `bus`: the slowest track insert, plus the
    /// slowest aux return when an aux returns onto this bus.
    fn bus_latency(&self, bus: BusId, pdc: bool) -> usize {
        let returns = if self.aux_fed.contains(&bus) { self.aux_latency } else { 0 };
        let masters = if pdc { self.bus_master_latency(bus) } else { 0 };
        self.track_latency.saturating_add(returns).saturating_add(masters)
    }

    fn input_master_delay(&self, track: &Track) -> usize {
        match track.mixer.input {
            Route::Bus(bus) if !self.route_settings.input(track.id) => self.bus_master_latency(bus),
            _ => 0,
        }
    }

    fn bus_master_latency(&self, bus: BusId) -> usize {
        self.busses
            .get(&bus)
            .into_iter()
            .flat_map(|path| &path.masters)
            .filter_map(|id| self.strips.get(id))
            .fold(0usize, |delay, strip| delay.saturating_add(strip.compensation_latency()))
    }

    fn aux_latency_floor(&self, session: &Session, bus_monitor: Option<bool>) -> usize {
        session
            .tracks
            .iter()
            .filter(|track| !track.inactive && reads_bus(track, bus_monitor))
            .filter_map(|track| self.strips.get(&track.id).map(|strip| strip.alignment_floor().saturating_add(self.input_master_delay(track))))
            .max()
            .unwrap_or(0)
    }

    /// Enable physical sends for a device of this width. Offline renders leave this at zero.
    pub fn set_hardware_output_channels(&mut self, channels: usize) {
        if self.hardware_sends.set_channels(channels) {
            self.synced = (0, 0, 0, None);
        }
    }

    /// This render's independent sends in physical channel order, before device conversion.
    pub fn hardware_send_audio(&self) -> &[Vec<f32>] {
        self.hardware_sends.audio()
    }

    /// Measured signal delay of an unmixed-age bus on the latest render.
    pub fn bus_signal_delay(&self, bus: BusId) -> Option<u64> {
        match self.busses.get(&bus)?.age {
            send_automation::SignalAge::Known(age) => Some(age),
            _ => None,
        }
    }

    /// The current block on a mixer bus, after all source faders, sends and auxiliary returns.
    pub fn bus_audio(&self, bus: BusId) -> Option<&[Vec<f32>]> {
        self.busses.get(&bus).map(|bus| bus.buf.as_slice())
    }

    /// Copy one rendered block of `bus` into `out`. A missing bus stays silent.
    fn copy_bus(&self, bus: BusId, frames: usize, out: &mut [Vec<f32>]) {
        for o in out.iter_mut() {
            for x in o.iter_mut().take(frames) {
                *x = 0.0;
            }
        }
        let Some(src) = self.busses.get(&bus) else { return };
        for (o, c) in out.iter_mut().zip(src.buf.iter()) {
            for i in 0..frames {
                let v = c.get(i).copied().unwrap_or(0.0);
                if let Some(d) = o.get_mut(i) {
                    *d = if v.is_finite() { v } else { 0.0 };
                }
            }
        }
    }

    /// Apply a track's playback or record monitor trim to its audible output. Offline renders are the
    /// delivered mix, not a listening path, so they never take the trim.
    fn apply_monitor_trim(offline: bool, recording: bool, edit: &soundcraft_model::EditState, t: &Track, strip: &mut Strip, frames: usize) {
        let monitor_db = if offline { 0.0 } else { crate::strip::monitor_db(edit, t.id, recording) };
        if monitor_db == 0.0 || t.kind != TrackKind::Audio {
            return;
        }
        let gain = db_to_gain(monitor_db);
        for channel in &mut strip.buf {
            for sample in channel.iter_mut().take(frames) {
                *sample *= gain;
            }
        }
    }

    /// Send, meter and pan a processed strip into the busses / main mix.
    fn route_strip(&mut self, t: &Track, strip: &mut Strip, blk: Block, law: PanLaw, session: &Session) {
        let edit = &session.edit;
        let Block { pos, frames, automation_suspended, .. } = blk;
        Self::apply_monitor_trim(self.offline, self.recording, edit, t, strip, frames);
        let m = self.meters.entry(t.id).or_default();
        m.measure_inserts(&strip.buf, frames, strip.gr, &strip.insert_gr);
        m.send_peaks.fill(0.0);
        m.console_activity = strip.console_activity;
        if let Some(activity) = strip.console_activity {
            let aggregate = &mut self.main_meter.console_activity;
            *aggregate = Some(aggregate.map_or(activity, |peak| peak.max(activity)));
        }
        m.plugin_failures = strip.failures;
        m.hardware_insert = strip.hardware_insert_state;
        m.tracking_dsp = strip.dsp_status;
        m.tracking_dsp_inserts = strip.dsp_insert_status;
        m.tracking_dsp_routes = self.route_settings.dsp_failures(t.id).cloned().unwrap_or_default();
        m.delay =
            Some(StripDelay { reported: strip.reported_latency, compensation: strip.key_program_delay + strip.align.len + strip.out_extra.len });
        if !strip.muted {
            let alignment = edit.delay_compensation.then_some((strip.reported_latency + strip.key_program_delay, strip.align.len));
            for slot in strip.plugins.iter_mut().flatten().chain(strip.instrument.as_mut()) {
                slot.aux.mix_to_busses(&mut self.busses, frames, alignment);
            }
        }
        let src_fmt = strip_format(t, strip.buf.len());
        let inactive_sends = self.route_settings.sends(t.id);
        let stereo_send_pan_links = self.route_settings.stereo_send_pan_links(t.id);
        let lfe_only = self.route_settings.surround_lfe_only(t.id);
        let side = self.route_settings.side_contribution(t.id);
        let trajectory = self.route_settings.surround_path(t.id);
        let track_surround =
            t.mixer.surround.or_else(|| trajectory.map(|_| SurroundPan::from_stereo(t.mixer.pan.first().copied().unwrap_or(0.0)))).map(|mut pan| {
                pan.z = self.route_settings.height_mode(t.id).elevation(pan);
                pan
            });
        for (i, snd) in t.mixer.sends.iter().enumerate() {
            let Some(snd) = snd else { continue };
            let Some(peak) = m.send_peaks.get_mut(i) else { continue };
            if strip.muted || inactive_sends.get(i).copied().unwrap_or_default() {
                continue;
            }
            let src = if snd.pre_fader { &strip.pre } else { &strip.buf };
            let age = if snd.pre_fader { strip.send_pre_age } else { strip.send_post_age };
            let clock = age.clock(pos);
            let (dst_fmt, dst, bus_age) = match &snd.target {
                Route::Bus(bus) => match self.busses.get_mut(bus) {
                    Some(bus) => (bus.fmt, bus.buf.as_mut_slice(), Some(&mut bus.age)),
                    None => continue,
                },
                Route::Hardware(name) => match self.hardware_sends.target(name) {
                    Some((format, output)) => (format, output, None),
                    None => continue,
                },
                _ => continue,
            };
            let automate_send = !automation_suspended && !src_fmt.is_ambisonic() && !dst_fmt.is_ambisonic();
            let mute = automate_send.then(|| send_automation::Reader::for_send(t, AutoParam::SendMute, i, clock.at(0), edit)).flatten();
            if mute.is_none() && snd.mute {
                continue;
            }
            let lvl = if automation_suspended { snd.level_db } else { send_level(t, i, snd.level_db, pos, edit) };
            let gain = db_to_gain(lvl);
            if gain <= 0.0 {
                continue;
            }
            if let Some(bus_age) = bus_age {
                bus_age.include(age);
            }
            if dst_fmt == ChannelFormat::Stereo && src.len() <= 2 && stereo_send_pan_links.get(i).copied().unwrap_or_default() {
                let mut mute = mute;
                let mut start = 0;
                while start < frames {
                    let (at, end) = pan_segment(t, pos, start, frames, automation_suspended, false);
                    let stereo = stereo_pan_positions(t, src.len(), at, automation_suspended, edit);
                    let matrix = build_matrix(
                        src_fmt,
                        src.len(),
                        dst_fmt,
                        dst.len(),
                        &PanSpec { stereo, surround: None, spatial: None, object: None, path: None, divergence: None },
                        law,
                    );
                    let span_peak = if let Some(mute) = &mut mute {
                        send_automation::apply_gated_span(src, start..end, dst, &matrix, gain, clock, mute)
                    } else {
                        pan::apply_send_matrix_span(src, start..end, dst, &matrix, gain)
                    };
                    *peak = peak.max(span_peak);
                    start = end;
                }
                continue;
            }
            let pan = (automate_send && src.len() == 1 && dst_fmt == ChannelFormat::Stereo)
                .then(|| send_automation::Reader::for_send(t, AutoParam::SendPan, i, clock.at(0), edit))
                .flatten();
            if let Some(pan) = pan {
                *peak = send_automation::apply_mono_stereo(src, frames, dst, gain, law, clock, pan, mute);
                continue;
            }
            // Mono sends use the send's own pan; stereo sends go straight to L/R.
            let stereo = if src.len() == 1 { [snd.pan, 0.0] } else { [-1.0, 1.0] };
            let surround = snd.surround.as_ref().or(if snd.follow_main_pan && !lfe_only { track_surround.as_ref() } else { None });
            let path = if snd.follow_main_pan && snd.surround.is_none() { trajectory } else { None };
            let mut m = build_matrix(
                src_fmt,
                src.len(),
                dst_fmt,
                dst.len(),
                &PanSpec { stereo, surround, spatial: None, object: None, path, divergence: None },
                law,
            );
            if let Some(side) = side.filter(|_| snd.follow_main_pan && snd.surround.is_none() && surround.is_some()) {
                pan::side_mix(&mut m, dst_fmt, side, None);
            }
            if let Some(mute) = mute {
                *peak = send_automation::apply_gated(src, frames, dst, &m, gain, clock, mute);
            } else {
                *peak = pan::apply_send_matrix(src, frames, dst, &m, gain);
            }
        }
        if let Some(mode) = self.listen_mode
            && !strip.muted
            && routing::solo_source(session, t)
        {
            let tap = match mode {
                FaderListen::After => &strip.buf,
                FaderListen::Before => &strip.pre,
            };
            pan_track_output(session, t, tap, (&mut self.listen, self.listen_fmt, OutputPan::Normal), &self.route_settings, (blk, 0..frames), law);
        }
        if strip.out_extra.len > 0 {
            if strip.outbuf.len() != strip.buf.len() {
                strip.outbuf = vec![Vec::new(); strip.buf.len()];
            }
            for (d, src) in strip.outbuf.iter_mut().zip(strip.buf.iter()) {
                d.clear();
                d.extend_from_slice(src.get(..frames).unwrap_or(&[]));
            }
            strip.out_extra.process(&mut strip.outbuf, frames);
        }
        // Keep the output delay line current while the assignment is off.
        if self.route_settings.output(t.id) {
            return;
        }
        let switch = self.route_settings.renderer_switch(t.id);
        let switching = !automation_suspended && t.mixer.automation_mode.reads();
        for route in self.route_settings.direct_outputs(t) {
            let alternate_bed = switch.is_some_and(|switch| route == &switch.bed);
            let pair = switch.filter(|_| alternate_bed || route == &t.mixer.output);
            if alternate_bed && !switching {
                continue;
            }
            // Both sides must use the same delay and clock. Routing them from buffers of
            // different ages would repeat or drop samples when crossing a switch.
            let delay_for = |route| route_waits_for_aux(route, &self.aux_fed);
            let delayed = strip.out_extra.len > 0
                && pair.filter(|_| switching).map_or_else(|| delay_for(route), |switch| delay_for(&switch.bed) || delay_for(&t.mixer.output));
            let age = strip.send_post_age.delayed(if delayed { strip.out_extra.len } else { 0 });
            let src = if delayed { &strip.outbuf } else { &strip.buf };
            let mode = if alternate_bed {
                OutputPan::Bed
            } else if matches!(route, Route::Bus(bus) if self.route_settings.is_renderer_object(*bus)) {
                OutputPan::Object
            } else {
                OutputPan::Normal
            };
            let (dst, dst_fmt, mut bus_age) = match route {
                Route::Main => (&mut self.main, self.main_fmt, None),
                Route::Bus(bus) => {
                    let Some(destination) = self.busses.get_mut(bus) else { continue };
                    (&mut destination.buf, destination.fmt, Some(&mut destination.age))
                }
                _ => continue,
            };
            if let Some(switch) = pair.filter(|_| switching) {
                let clock = age.clock(pos);
                let mut start = 0;
                while start < frames {
                    let (mode_at, next) = soundcraft_model::renderer_inputs::switch_at(&switch.points, clock.at(start));
                    let end = next.map_or(frames, |at| first_switch_frame(clock, start + 1, frames, at));
                    if alternate_bed == (mode_at == soundcraft_model::renderer_inputs::Destination::Bed) {
                        if let Some(bus_age) = bus_age.take() {
                            bus_age.include(age);
                        }
                        pan_track_output(session, t, src, (dst, dst_fmt, mode), &self.route_settings, (blk, start..end), law);
                    }
                    start = end;
                }
            } else {
                if let Some(bus_age) = bus_age {
                    bus_age.include(age);
                }
                pan_track_output(session, t, src, (dst, dst_fmt, mode), &self.route_settings, (blk, 0..frames), law);
            }
        }
    }
}

fn route_waits_for_aux(route: &Route, aux_fed: &[BusId]) -> bool {
    match route {
        Route::Main => true,
        Route::Bus(bus) => aux_fed.contains(bus),
        _ => false,
    }
}

fn first_switch_frame(clock: send_automation::Clock, mut low: usize, mut high: usize, at: Samples) -> usize {
    while low < high {
        let mid = low + (high - low) / 2;
        if clock.at(mid) < at {
            low = mid + 1;
        } else {
            high = mid;
        }
    }
    low
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OutputPan {
    Normal,
    Bed,
    Object,
}

fn pan_track_output(
    session: &Session,
    t: &Track,
    src: &[Vec<f32>],
    destination: (&mut [Vec<f32>], ChannelFormat, OutputPan),
    settings: &RouteSettings,
    (block, span): (Block, std::ops::Range<usize>),
    law: PanLaw,
) {
    let (dst, dst_fmt, mode) = destination;
    let Block { pos, automation_suspended, .. } = block;
    if src.len() == 1 && dst.len() == 1 && settings.printed_mono(t.id) {
        apply_matrix_span(src, span, dst, &pan::identity_matrix(1), 1.0);
        return;
    }
    let edit = &session.edit;
    let src_fmt = strip_format(t, src.len());
    let lfe_only = settings.surround_lfe_only(t.id);
    let side = settings.side_contribution(t.id);
    let trajectory = settings.surround_path(t.id);
    let track_surround =
        t.mixer.surround.or_else(|| trajectory.map(|_| SurroundPan::from_stereo(t.mixer.pan.first().copied().unwrap_or(0.0)))).map(|mut pan| {
            pan.z = settings.height_mode(t.id).elevation(pan);
            pan
        });
    let object = (mode != OutputPan::Bed).then(|| settings.object_presentation(t.id)).flatten();
    let divergence = settings.surround_divergence(t.id).filter(|_| soundcraft_model::surround_path::SurroundPath::supports(dst_fmt));
    let surround_lanes = SurroundAutomation::new(t, edit, automation_suspended);
    let automate_surround = dst_fmt.channels() > 2 && !dst_fmt.is_ambisonic() && surround_lanes.active();
    let output_pan = if object.is_some() || divergence.is_some() || automate_surround {
        Some(track_surround.unwrap_or_else(|| SurroundPan::from_stereo(t.mixer.pan.first().copied().unwrap_or(0.0))))
    } else if lfe_only {
        None
    } else {
        track_surround
    };
    let mut start = span.start;
    while start < span.end {
        let (at, end) = pan_segment(t, pos, start, span.end, automation_suspended, automate_surround);
        let stereo = stereo_pan_positions(t, src.len(), at, automation_suspended, edit);
        let position = output_pan.map(|base| {
            if automate_surround {
                let mut pan = surround_lanes.at(at, base);
                pan.z = settings.height_mode(t.id).elevation(pan);
                pan
            } else {
                base
            }
        });
        let spec = PanSpec { stereo, surround: position.as_ref(), spatial: settings.spatial_cluster(t.id), object, path: trajectory, divergence };
        let destinations = dst.len();
        let matrix = |panner: &PanSpec<'_>| {
            if mode == OutputPan::Object && src.len() == destinations {
                return pan::identity_matrix(destinations);
            }
            let mut matrix = build_matrix(src_fmt, src.len(), dst_fmt, destinations, panner, law);
            if let Some(side) = side.filter(|_| panner.surround.is_some() || panner.spatial.is_some()) {
                pan::side_mix(&mut matrix, dst_fmt, side, panner.object.map(|object| object.zone));
            }
            if lfe_only
                && object.is_none()
                && let Some(pan) = t.mixer.surround
            {
                pan::add_lfe(&mut matrix, dst_fmt, destinations, src.len(), pan.lfe_db);
            }
            matrix
        };
        if let Some(cluster) = spec
            .spatial
            .filter(|cluster| cluster.orbit != soundcraft_model::spatial_cluster::Orbit::Stationary && destinations > 2 && !dst_fmt.is_ambisonic())
        {
            pan::apply_orbit(src, dst, session, (pos, start..end), cluster, |at| matrix(&PanSpec { spatial: Some(at), ..spec }));
        } else {
            apply_matrix_span(src, start..end, dst, &matrix(&spec), 1.0);
        }
        start = end;
    }
}

fn stereo_pan_positions(t: &Track, channels: usize, at: Samples, suspended: bool, edit: &soundcraft_model::EditState) -> [f32; 2] {
    let pan = pan_at(t, 0, at, suspended, edit);
    if t.kind == TrackKind::Audio && t.channels() == 1 && channels == 2 {
        // A stereo effect on a mono track keeps both sides at center and moves them together toward an edge.
        [(2.0 * pan - 1.0).max(-1.0), (2.0 * pan + 1.0).min(1.0)]
    } else {
        [pan, pan_at(t, 1, at, suspended, edit)]
    }
}

std::thread_local! {
    static AUDIO_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn finish_bus(
    session: &Session,
    path: &mut BusBuf,
    strips: &mut HashMap<TrackId, Strip>,
    meters: &mut HashMap<TrackId, StripMeter>,
    transport: &Transport,
    block: Block,
) {
    if path.masters.is_empty() || std::mem::replace(&mut path.mastered, true) {
        return;
    }
    for &id in &path.masters {
        if let (Some(track), Some(strip)) = (session.track(id), strips.get_mut(&id)) {
            process_master_path(session, track, strip, &mut path.buf, meters.entry(id).or_default(), transport, block);
        }
    }
}

fn process_master_path(
    session: &Session,
    track: &Track,
    strip: &mut Strip,
    path: &mut [Vec<f32>],
    meter: &mut StripMeter,
    transport: &Transport,
    block: Block,
) {
    let Block { pos, frames, .. } = block;
    // Master inserts process the signal after the path fader, on both main and bus paths.
    let fader = FaderAutomation::new(track, &session.edit);
    copy_with_gain(&fader.levels, pos, frames, fader.max_db, path, &mut strip.buf);
    for channel in strip.buf.iter_mut().skip(path.len()) {
        channel.iter_mut().take(frames).for_each(|sample| *sample = 0.0);
    }
    let mut reported = 0_usize;
    for (i, (insert, slot)) in track.mixer.inserts.iter().zip(&mut strip.plugins).enumerate() {
        if let (Some(insert), Some(slot)) = (insert, slot)
            && insert.active
            && !insert.bypass
            && !slot.failed
        {
            apply_params(slot, insert, track, i, pos, &session.edit);
            slot.set_audio_transport(transport);
            slot.process_audio(&mut strip.buf, frames);
            if contain_failure(slot, &mut strip.buf, frames) {
                strip.failures.record(i);
            } else {
                reported = reported.saturating_add(slot.plugin.latency());
            }
        }
    }
    for (destination, processed) in path.iter_mut().zip(&strip.buf) {
        if let (Some(destination), Some(processed)) = (destination.get_mut(..frames), processed.get(..frames)) {
            destination.copy_from_slice(processed);
        }
    }
    meter.measure(path, frames, 0.0);
    meter.plugin_failures = strip.failures;
    meter.delay = Some(StripDelay { reported, compensation: 0 });
}

fn is_live(t: &Track) -> bool {
    !(t.kind == TrackKind::Master || t.inactive || t.kind == TrackKind::Vca)
}

/// Saved playback-voice limit. Zero (or absent) means every eligible track gets a voice.
pub const VOICE_LIMIT: &str = "mix.voice_limit";

/// Flag that keeps a track's voice off independently of its routing, inserts and record arm.
pub fn voice_off_flag(track: TrackId) -> String {
    format!("mix.voice_off.{}", track.0)
}

/// Allocate the limited playback voices to the first eligible tracks in session order. A track is
/// eligible when a clip is under the block or its input is record-armed; disabled voices are
/// reported separately. Returns `(assigned, waiting, off)`.
pub fn voice_slots(s: &Session, pos: Samples, frames: usize) -> (Vec<TrackId>, Vec<TrackId>, Vec<TrackId>) {
    let limit = s.edit.values.get(VOICE_LIMIT).copied().filter(|limit| limit.is_finite() && *limit >= 1.0).map_or(0, |limit| limit as usize);
    let end = pos.saturating_add(frames as i64);
    let range = Range::new(pos, end);
    let (mut assigned, mut waiting, mut off) = (Vec::new(), Vec::new(), Vec::new());
    for track in s.tracks.iter().filter(|track| is_live(track)) {
        let active = track.mixer.record_arm || track.clips().iter().any(|clip| clip.range().intersect(&range).is_some());
        if !active {
            continue;
        }
        if s.edit.flag(&voice_off_flag(track.id)) {
            off.push(track.id);
        } else if limit == 0 || assigned.len() < limit {
            assigned.push(track.id);
        } else {
            waiting.push(track.id);
        }
    }
    (assigned, waiting, off)
}

fn is_aux(t: &Track) -> bool {
    matches!(t.kind, TrackKind::Aux | TrackKind::Folder)
}

fn monitors_bus(t: &Track, auto_input: Option<bool>) -> bool {
    t.kind == TrackKind::Audio
        && !t.frozen
        && matches!(t.mixer.input, Route::Bus(_))
        && auto_input.is_some_and(|auto| t.mixer.input_monitor || (auto && t.mixer.record_arm))
}

fn reads_bus(t: &Track, auto_input: Option<bool>) -> bool {
    is_aux(t) || monitors_bus(t, auto_input)
}

/// Metronome: a short synthesized blip on every beat of the tempo map, accented on beat 1 of
/// each bar. Settings come from `setup.click_countoff` (`click.*` values).
mod click;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod send_age_tests;
