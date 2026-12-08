use super::automation::{FaderAutomation, Level, apply_gain, transport_at, volume_level};
use super::clips::{ClipFx, automatic_clip_fade_ms, automatic_fades, clip_fx_params, render_clip_with_fades};
use super::instances::{
    INSTRUMENT_SLOT, PluginFailures, PreparedInstance, create_convolution, create_instance_for, insert_media, is_third_party, prepare_off_thread,
};
use super::live_midi::{LiveMidi, LiveNotes, MidiPorts, MidiThru};
use super::midi::{NotePlayback, chase_controllers, chase_expression, midi_note_chase_enabled, schedule_notes};
use super::mpe::{ExpressionNotes, midi_expression_enabled};
use super::pan::{PanSpec, apply_matrix, build_matrix, identity_matrix};
use super::routing::solo_muted;
use super::send_automation::SignalAge;
use super::{
    AutoParam, BusId, ChannelFormat, MAX_CHANNELS, PanLaw, Plugin, Range, Route, Samples, Session, SourceAudio, Track, TrackId, TrackKind, Transport,
    db_to_gain,
};
use std::collections::HashMap;
use std::sync::Arc;

/// A bus: its format and one buffer per channel.
pub(crate) struct BusBuf {
    pub(crate) fmt: ChannelFormat,
    pub(crate) buf: Vec<Vec<f32>>,
    /// Age shared by the routed contributions in this block, or Mixed when they differ.
    pub(crate) age: SignalAge,
    pub(crate) masters: Vec<TrackId>,
    pub(crate) mastered: bool,
}

pub(crate) struct PluginSlot {
    pub(crate) id: String,
    /// Channel count the plugin was prepared for.
    pub(crate) ch: usize,
    pub(crate) plugin: Box<dyn Plugin>,
    pub(crate) mono: Option<super::mono_effects::MonoBank>,
    pub(crate) aux: super::plugin_aux::AuxOutputs,
    pub(crate) media_key: Option<usize>,
    /// Last values pushed to the plugin, in the insert's parameter-map order.
    pub(crate) applied: Vec<f32>,
    /// Scratch for `apply_params`: indexes of the track's automation lanes for this slot, kept
    /// so the audio thread reuses its allocation.
    lanes: Vec<usize>,
    pub(crate) key_alignment: super::key_alignment::KeyAlignment,
    pub(crate) failed: bool,
    /// A failed plugin is retried once on the next reset; a second failure keeps it out for the
    /// rest of the session, so a plugin that always fails stops oscillating the track's latency
    /// (and the compensation reallocations that go with it) on every stop or seek (#919).
    pub(crate) retried: bool,
}

impl PluginSlot {
    #[cfg(test)]
    pub(crate) fn test_instance(id: String, ch: usize, plugin: Box<dyn Plugin>) -> Self {
        Self::prepared(id, ch, plugin)
    }

    pub(crate) fn prepared(id: String, ch: usize, plugin: Box<dyn Plugin>) -> Self {
        Self {
            id,
            ch,
            plugin,
            mono: None,
            aux: Default::default(),
            media_key: None,
            applied: Vec::new(),
            lanes: Vec::new(),
            key_alignment: Default::default(),
            failed: false,
            retried: false,
        }
    }
}

pub(crate) struct Strip {
    pub(crate) buf: Vec<Vec<f32>>,
    pub(crate) widen_at: Option<usize>,
    /// Pre-fader copy for pre-fader sends.
    pub(crate) pre: Vec<Vec<f32>>,
    pub(crate) scratch: Vec<f32>,
    pub(crate) plugins: Vec<Option<PluginSlot>>,
    pub(crate) dsp_plugins: [Option<PluginSlot>; soundcraft_model::INSERT_SLOTS],
    pub(crate) dsp_status: super::tracking_dsp::Status,
    pub(crate) dsp_insert_status: [super::tracking_dsp::InsertStatus; soundcraft_model::INSERT_SLOTS],
    pub(crate) instrument: Option<PluginSlot>,
    /// Cached input and processed insert prefix, synchronized with the session outside the block loop.
    pub(crate) frozen_audio: Option<Arc<SourceAudio>>,
    /// A cached aux input follows the independent track stage's live compensation.
    pub(crate) frozen_input_delay: usize,
    /// The pool audio handed to the instrument with `set_sample` (sample-playing instruments).
    pub(crate) sample: Option<Arc<SourceAudio>>,
    pub(crate) drum_samples: super::drum_samples::LoadedPads,
    pub(crate) drum_round_robin: u128,
    /// MIDI notes currently sounding on the instrument (pitch), for note-offs at stops/seek.
    pub(crate) held: Vec<u8>,
    /// Notes held by live MIDI input.
    pub(crate) live: LiveNotes,
    pub(crate) mpe: ExpressionNotes,
    /// The instrument's next block starts somewhere new: send it the controllers in effect there.
    pub(crate) chase: bool,
    /// First allowed note onset when the current playback pass skipped held notes at its start.
    note_onsets_from: Option<Samples>,
    /// Live controllers moved the instrument and were let go: the next block sends it the clips'
    /// controllers again, without striking the notes already sounding (that is `chase`).
    pub(crate) restore_controllers: bool,
    /// A clip property changed while notes were held. Release their old pitches before chasing.
    pub(crate) restart_clip_notes: bool,
    midi_shift: i8,
    pub(crate) clip_midi_activity: bool,
    /// The last block played the clips: stopped monitoring has their sustain pedal to let go of.
    pub(crate) clips_played: bool,
    pub(crate) muted: bool,
    pub(crate) input_inactive: bool,
    pub(crate) renderer_return: RendererReturn,
    monitor_alignment_bypassed: bool,
    pub(crate) gr: f32,
    /// Dynamics reduction of every insert slot in the latest block, dB.
    pub(crate) insert_gr: Vec<f32>,
    /// Per-clip effect chains (Clip Effects) and a scratch buffer to render clips into.
    pub(crate) clip_fx: HashMap<u64, ClipFx>,
    clipbuf: Vec<Vec<f32>>,
    /// Total latency of the active inserts (samples).
    pub(crate) latency: usize,
    pub(crate) reported_latency: usize,
    pub(crate) key_inputs: [Option<BusId>; soundcraft_model::INSERT_SLOTS],
    pub(super) hardware_insert: super::hardware_insert::Slot,
    pub(super) offline_hardware: bool,
    pub(super) hardware_insert_state: Option<(usize, bool)>,
    /// The part of the ordinary aux alignment available to move ahead of keyed inserts.
    pub(crate) key_program_budget: Option<usize>,
    pub(crate) key_program_delay: usize,
    pub(crate) console_tone: super::console::ToneState,
    console_post_insert: bool,
    console_bypass: bool,
    pub(crate) console_activity: Option<f32>,
    pub(crate) ignore_reported_delay: bool,
    pub(crate) manual_delay: i32,
    /// Sample ages of the selected send taps after their actual applied alignment.
    pub(crate) send_pre_age: SignalAge,
    pub(crate) send_post_age: SignalAge,
    /// Delay compensation: align this strip with the slowest one (post- and pre-fader paths),
    /// plus extra delay for direct-to-main outputs so they line up with aux returns.
    pub(crate) align: DelayLine,
    pub(crate) align_pre: DelayLine,
    pub(crate) out_extra: DelayLine,
    pub(crate) outbuf: Vec<Vec<f32>>,
    pub(crate) failures: PluginFailures,
}

/// Most latency delay compensation handles: 2^20 samples, about 22 s at 48 kHz. A strip reports
/// at most this, whatever its plugins claim, so a bogus value can't stall offline renders.
pub(crate) const MAX_LATENCY: usize = soundcraft_model::MAX_DELAY_COMPENSATION_SAMPLES as usize;

/// A multichannel delay line (samples). The rings only grow (keeping their contents), so a delay
/// change in the callback moves the read offset instead of reallocating and zeroing.
#[derive(Default)]
pub(crate) struct DelayLine {
    pub(crate) bufs: Vec<Vec<f32>>,
    /// Write position in the rings.
    idx: usize,
    /// Current delay (samples).
    pub(crate) len: usize,
}

impl DelayLine {
    pub(crate) fn set(&mut self, len: usize, ch: usize) {
        let len = len.min(MAX_LATENCY);
        self.len = len;
        let cap = self.bufs.first().map_or(0, Vec::len);
        if self.bufs.len() != ch {
            self.bufs.resize_with(ch, || vec![0.0; cap]);
        }
        let need = if len == 0 { 0 } else { len + 1 };
        if need > cap {
            let new_cap = need.next_power_of_two().min(MAX_LATENCY + 1);
            let start = self.idx.min(cap);
            for ring in &mut self.bufs {
                let mut grown = Vec::with_capacity(new_cap);
                grown.extend_from_slice(ring.get(start..).unwrap_or(&[]));
                grown.extend_from_slice(ring.get(..start).unwrap_or(&[]));
                grown.resize(new_cap, 0.0);
                *ring = grown;
            }
            self.idx = cap;
        }
    }
    pub(crate) fn process(&mut self, io: &mut [Vec<f32>], frames: usize) {
        if self.len == 0 {
            return;
        }
        let start = self.idx;
        let mut end = start;
        for (c, ch) in io.iter_mut().enumerate() {
            let Some(ring) = self.bufs.get_mut(c) else { continue };
            let cap = ring.len();
            if cap <= self.len {
                continue;
            }
            let mut i = start % cap;
            for x in ch.iter_mut().take(frames) {
                if let Some(w) = ring.get_mut(i) {
                    *w = *x;
                }
                if let Some(r) = ring.get((i + cap - self.len) % cap) {
                    *x = *r;
                }
                i += 1;
                if i >= cap {
                    i = 0;
                }
            }
            end = i;
        }
        self.idx = end;
    }
    pub(crate) fn clear(&mut self) {
        self.bufs.iter_mut().for_each(|b| b.fill(0.0));
    }
}

impl Strip {
    pub(crate) fn set_reported_latency(&mut self, samples: usize) {
        self.reported_latency = samples;
        self.latency = samples.min(MAX_LATENCY);
    }

    pub(crate) fn compensation_latency(&self) -> usize {
        if self.ignore_reported_delay { 0 } else { self.latency }
    }

    /// The stage may need more common latency so a negative offset can advance this strip
    /// relative to its peers by delaying the peers, without reading future audio.
    pub(crate) fn alignment_floor(&self) -> usize {
        self.compensation_latency().saturating_add(self.manual_delay.min(0).unsigned_abs() as usize).min(MAX_LATENCY)
    }

    pub(crate) fn alignment_delay(&self, floor: usize) -> usize {
        floor.saturating_sub(self.compensation_latency()).saturating_add_signed(self.manual_delay as isize).min(MAX_LATENCY)
    }

    pub(crate) fn set_monitor_alignment_bypassed(&mut self, bypassed: bool) {
        if bypassed && !self.monitor_alignment_bypassed {
            // Zero-length delay lines do not advance. Drop old queued audio before suspending them.
            self.align.clear();
            self.align_pre.clear();
            self.out_extra.clear();
        }
        self.monitor_alignment_bypassed = bypassed;
    }

    pub(crate) fn clear_key_alignment(&mut self) {
        for slot in self.plugins.iter_mut().flatten() {
            slot.key_alignment.clear();
        }
    }

    pub(crate) fn set_console_track(&mut self, post_insert: bool, bypass: bool) {
        if (self.console_post_insert, self.console_bypass) != (post_insert, bypass) {
            self.console_post_insert = post_insert;
            self.console_bypass = bypass;
            self.console_tone.clear();
        }
    }

    fn input_channels(&self) -> usize {
        if self.widen_at.is_some() { 1 } else { self.buf.len() }
    }

    fn apply_console(&mut self, blk: Block, channels: usize) {
        if self.console_bypass {
            return;
        }
        let signal = &mut self.buf[..channels];
        self.console_activity = super::console::apply(blk.console, signal, blk.frames);
        self.console_tone.process(blk.console_tone, signal, blk.frames);
    }

    pub(crate) fn instrument_latency(&self) -> usize {
        self.instrument.as_ref().filter(|slot| !slot.failed).map_or(0, |slot| slot.plugin.latency())
    }

    pub(crate) fn new() -> Self {
        Strip {
            buf: Vec::new(),
            widen_at: None,
            pre: Vec::new(),
            scratch: Vec::new(),
            plugins: Vec::new(),
            dsp_plugins: std::array::from_fn(|_| None),
            dsp_status: Default::default(),
            dsp_insert_status: Default::default(),
            instrument: None,
            frozen_audio: None,
            frozen_input_delay: 0,
            sample: None,
            drum_samples: Default::default(),
            drum_round_robin: 0,
            held: Vec::new(),
            live: LiveNotes::default(),
            mpe: ExpressionNotes::default(),
            chase: true,
            note_onsets_from: None,
            restore_controllers: false,
            restart_clip_notes: false,
            midi_shift: 0,
            clip_midi_activity: false,
            clips_played: false,
            muted: false,
            input_inactive: false,
            renderer_return: RendererReturn::Unassigned,
            monitor_alignment_bypassed: false,
            gr: 0.0,
            insert_gr: Vec::new(),
            clip_fx: HashMap::new(),
            clipbuf: Vec::new(),
            latency: 0,
            reported_latency: 0,
            key_inputs: Default::default(),
            hardware_insert: Default::default(),
            offline_hardware: true,
            hardware_insert_state: None,
            key_program_budget: None,
            key_program_delay: 0,
            console_tone: Default::default(),
            console_post_insert: false,
            console_bypass: false,
            console_activity: None,
            ignore_reported_delay: false,
            manual_delay: 0,
            send_pre_age: SignalAge::Known(0),
            send_post_age: SignalAge::Known(0),
            align: DelayLine::default(),
            align_pre: DelayLine::default(),
            out_extra: DelayLine::default(),
            outbuf: Vec::new(),
            failures: PluginFailures::default(),
        }
    }
}

/// What `sync` needs to fill a slot.
pub(crate) struct SlotCtx<'a> {
    pub(crate) sr: f32,
    pub(crate) mb: usize,
    pub(crate) external: bool,
    /// The engine renders offline: plugins it creates are told so.
    pub(crate) offline: bool,
    pub(crate) adopt: &'a mut HashMap<(TrackId, usize), PreparedInstance>,
    pub(crate) retired: &'a mut Vec<Box<dyn Plugin>>,
}

impl SlotCtx<'_> {
    pub(crate) fn retire(&mut self, slot: Option<PluginSlot>) {
        if let Some(s) = slot {
            s.retire_into(self.retired);
        }
    }

    /// True when the host handed over an instance for this slot. It replaces whatever the slot
    /// holds, even an instance of the same plugin: the host made it because it no longer tracks
    /// the old one (it was removed and re-added between two renders), and drives its editor.
    pub(crate) fn waiting(&self, t: TrackId, idx: usize) -> bool {
        self.external && self.adopt.contains_key(&(t, idx))
    }

    /// A new instance for `ins` on track `t`, slot `idx`, prepared for `ch` channels.
    pub(crate) fn make(
        &mut self,
        t: TrackId,
        idx: usize,
        ins: &soundcraft_model::Insert,
        ch: usize,
        session: &Session,
        mono: bool,
    ) -> Option<PluginSlot> {
        let media = insert_media(session, ins);
        let plugin_channels = if mono { 1 } else { ch };
        let plugin = if prepare_off_thread(&ins.plugin) && self.external {
            match self.adopt.remove(&(t, idx)) {
                Some(p) if p.id == ins.plugin && p.ch == ch => Some(p.plugin),
                Some(p) => {
                    self.retired.push(p.plugin);
                    None
                }
                None => None,
            }
        } else if ins.plugin == soundcraft_dsp::plugins::convolution::ID {
            Some(create_convolution(media, self.sr, self.mb, ch, self.offline).plugin)
        } else {
            let state = is_third_party(&ins.plugin).then(|| ins.state_bytes()).flatten();
            let mut instance = create_instance_for(&ins.plugin, state.as_deref(), self.sr, self.mb, plugin_channels, self.offline)?;
            if idx == INSTRUMENT_SLOT {
                super::instances::prepare_sample(&mut instance, media)?;
            }
            Some(instance.plugin)
        }?;
        let mono = if mono { Some(super::mono_effects::MonoBank::new(&ins.plugin, ch, self.sr, self.mb, self.offline)?) } else { None };
        Some(PluginSlot {
            id: ins.plugin.clone(),
            ch,
            plugin,
            mono,
            aux: Default::default(),
            media_key: media.map(|audio| Arc::as_ptr(audio) as usize),
            applied: Vec::new(),
            lanes: Vec::new(),
            key_alignment: Default::default(),
            failed: false,
            retried: false,
        })
    }
}

/// Source → trim → inserts → (pre-fader copy) → mute/fader for one strip. Independent of other
/// strips except that aux inputs read `busses`, so non-aux strips can run in parallel.
/// Live input routed to monitored tracks.
pub(crate) struct LiveInput<'a> {
    pub bus_monitor: Option<bool>,
    pub(crate) input: &'a [Vec<f32>],
    pub(crate) midi: &'a [LiveMidi],
    pub(crate) audition: &'a [Option<crate::AuditionEvent>; 2],
    pub(crate) ports: Option<&'a MidiPorts>,
    /// Ports whose events were dropped before this block.
    pub(crate) midi_lost: u64,
    pub(crate) midi_thru: MidiThru,
    pub(crate) monitor_only: bool,
    pub(crate) mute_armed_while_stopped: bool,
    pub(crate) recording: bool,
    /// Hardware-direct monitoring already carries the live input; suppress automatic software
    /// monitoring so the performer does not hear it twice.
    pub(crate) low_latency_monitoring: bool,
    /// Auto Input switches to live input only within this punch span.
    pub(crate) punch: Option<Range>,
}

/// The block being rendered and its session-wide control state.
#[derive(Clone, Copy)]
pub(crate) struct Block {
    pub(crate) pos: Samples,
    pub(crate) frames: usize,
    pub(crate) any_solo: bool,
    pub(crate) pre_fader_listen: bool,
    pub(crate) automation_suspended: bool,
    pub(crate) click_track: Option<soundcraft_model::TrackId>,
    pub(crate) console: soundcraft_model::console::ConsoleColoration,
    pub(crate) console_tone: Option<super::console::ToneFilter>,
}

fn zero_buf(buf: &mut [Vec<f32>], frames: usize) {
    for c in buf.iter_mut() {
        c.iter_mut().take(frames).for_each(|x| *x = 0.0);
    }
}

#[derive(Clone, Copy)]
pub(crate) enum RendererReturn {
    Unassigned,
    Silent,
    Live { first: usize, channels: usize },
}

impl RendererReturn {
    pub(crate) fn of(session: &Session, track: &Track) -> Self {
        use soundcraft_model::renderer_returns as returns;
        if !returns::is_return(&track.mixer.input) {
            return Self::Unassigned;
        }
        returns::live(session, track).map_or(Self::Silent, |feed| Self::Live { first: usize::from(feed.first), channels: feed.format.channels() })
    }

    fn copy(self, input: &[Vec<f32>], output: &mut [Vec<f32>], frames: usize) {
        if let Self::Live { first, channels } = self
            && let Some(input) = input.get(first..first + channels)
        {
            // Missing channels never wrap to earlier inputs. A complete return keeps the
            // device's sample clock and the declared speaker order.
            for (dst, src) in output.iter_mut().zip(input) {
                for (dst, src) in dst.iter_mut().zip(src).take(frames) {
                    *dst = if src.is_finite() { *src } else { 0.0 };
                }
            }
        }
    }
}

/// Input monitoring: the track hears its hardware input instead of its clips. With no input
/// (`Route::None`) it hears nothing.
fn monitor_input(t: &Track, strip: &mut Strip, live: &LiveInput<'_>, frames: usize) {
    let first = match &t.mixer.input {
        Route::None => return,
        Route::Hardware(h) => {
            h.trim_start_matches("In ").split(['-', ' ']).next().and_then(|n| n.parse::<usize>().ok()).map_or(0, |n| n.saturating_sub(1))
        }
        _ => 0,
    };
    let n_in = live.input.len().max(1);
    let channels = strip.input_channels();
    for (k, dst) in strip.buf.iter_mut().take(channels).enumerate() {
        if let Some(src) = live.input.get((first + k) % n_in) {
            for (d, x) in dst.iter_mut().zip(src.iter()).take(frames) {
                *d = *x;
            }
        }
    }
}

/// Render the audio clips overlapping the block into the strip, through their clip effects.
fn render_audio_clips(s: &Session, t: &Track, strip: &mut Strip, blk: Block) {
    let Block { pos, frames, .. } = blk;
    let block = Range { start: pos, end: pos.saturating_add(frames as i64) };
    let nch = strip.input_channels();
    let fade_length = s.sample_rate.samples(automatic_clip_fade_ms(s) / 1_000.0);
    for clip in t.clips() {
        if clip.muted || !clip.is_audio() || !clip.range().overlaps(&block) {
            continue;
        }
        let fades = automatic_fades(clip, t.clips(), fade_length);
        match clip_fx_params(s, clip.id.0) {
            None => {
                if let Some(fx) = strip.clip_fx.get_mut(&clip.id.0) {
                    fx.reset_cuts();
                }
                render_clip_with_fades(s, clip, pos, frames, &mut strip.buf[..nch], fades);
            }
            Some(params) => {
                if strip.clipbuf.len() != nch || strip.clipbuf.first().map_or(0, Vec::len) < frames {
                    strip.clipbuf = vec![vec![0.0; frames.max(strip.scratch.len())]; nch];
                }
                zero_buf(&mut strip.clipbuf, frames);
                render_clip_with_fades(s, clip, pos, frames, &mut strip.clipbuf, fades);
                let fx = strip.clip_fx.entry(clip.id.0).or_insert_with(|| ClipFx::new(s.sample_rate.as_f64() as f32, nch));
                fx.configure(params);
                fx.process(&mut strip.clipbuf, frames);
                for (d, c) in strip.buf.iter_mut().zip(strip.clipbuf.iter()) {
                    for (x, y) in d.iter_mut().zip(c.iter()).take(frames) {
                        *x += *y;
                    }
                }
            }
        }
    }
}

/// An aux or folder reads the bus its input is routed from.
fn read_aux_bus(t: &Track, strip: &mut Strip, busses: &HashMap<BusId, BusBuf>, frames: usize) -> SignalAge {
    if let Route::Bus(b) = &t.mixer.input
        && let Some(src) = busses.get(b)
    {
        let input_age = src.age.input();
        let (ns, nd) = (src.buf.len(), strip.input_channels());
        let dst_fmt = strip_format(t, nd);
        let m = if src.fmt == dst_fmt && ns == nd {
            identity_matrix(ns)
        } else if ns == 1 && nd == 2 {
            // A mono bus feeds both sides of a stereo aux.
            let mut m = [[0.0; MAX_CHANNELS]; MAX_CHANNELS];
            m[0][0] = 1.0;
            m[0][1] = 1.0;
            m
        } else {
            let stereo = if ns == 1 { [0.0, 0.0] } else { [-1.0, 1.0] };
            build_matrix(
                src.fmt,
                ns,
                dst_fmt,
                nd,
                &PanSpec { stereo, surround: None, spatial: None, object: None, path: None, divergence: None },
                PanLaw::Minus3,
            )
        };
        apply_matrix(&src.buf, frames, &mut strip.buf[..nd], &m, 1.0);
        return input_age;
    }
    SignalAge::Known(0)
}

/// Render the track's instrument into the strip.
fn render_instrument(s: &Session, t: &Track, strip: &mut Strip, live: &LiveInput<'_>, blk: Block, transport: &Transport) {
    let Block { pos, frames, .. } = blk;
    if let Some(mut inst) = strip.instrument.take() {
        if inst.failed {
            strip.instrument = Some(inst);
            return;
        }
        // #152: push the instrument's stored parameter values into the live plugin
        // before processing, the same way inserts do below. Without this, the values
        // loaded from a session (or set via `mix.insert_state`) never reach the plugin
        // instance and the rendered audio matches the plugin's defaults — e.g. a saved
        // `level = -12 dB` sounds the same as `level = -6 dB`.
        if let Some(ins) = &t.instrument {
            apply_params(&mut inst, ins, t, INSTRUMENT_SLOT, pos, &s.edit);
            if !live.monitor_only {
                super::drum_pattern::schedule(s, ins, inst.plugin.as_mut(), pos, frames);
            }
        }
        inst.plugin.set_transport(transport);
        update_expression_mode(s, t, strip, &mut inst);
        let shift = crate::midi_transposer(s, t.id).map_or(0, crate::MidiTransposer::shift);
        if shift != strip.midi_shift {
            strip.restart_clip_notes |= strip.clips_played;
            strip.midi_shift = shift;
        }
        strip.live.shift = shift;
        if strip.mpe.active {
            render_expression(s, t, strip, live, blk, &mut inst);
        } else {
            render_standard_midi(s, t, strip, live, blk, &mut inst);
        }
        if strip.buf.len() >= 2 {
            inst.aux.process(inst.plugin.as_mut(), &mut strip.buf, frames);
        } else if let Some(c0) = strip.buf.first_mut() {
            // Mono MIDI track: render the instrument in stereo and fold.
            let mut st = [std::mem::take(c0), std::mem::take(&mut strip.scratch)];
            inst.aux.process(inst.plugin.as_mut(), &mut st, frames);
            let [a, b] = st;
            *c0 = a;
            strip.scratch = b;
            for (x, y) in c0.iter_mut().zip(strip.scratch.iter()).take(frames) {
                *x = 0.5 * (*x + *y);
            }
        }
        strip.live.advance_audition_tail(frames);
        if contain_failure(&mut inst, &mut strip.buf, frames) {
            strip.failures.record(INSTRUMENT_SLOT);
        } else {
            let latency = inst.plugin.latency();
            inst.aux.produced = Some((SignalAge::Known(latency as u64), latency));
        }
        strip.instrument = Some(inst);
    }
}

fn update_expression_mode(s: &Session, t: &Track, strip: &mut Strip, inst: &mut PluginSlot) {
    let enabled = midi_expression_enabled(s, t.id) && inst.plugin.supports_mpe();
    if enabled != strip.mpe.active {
        strip.mpe.release_all(inst.plugin.as_mut());
        inst.plugin.all_notes_off();
        inst.plugin.midi(0, [0xB0, 121, 0]);
        strip.mpe.active = enabled;
        strip.live.clear();
        strip.held.clear();
        strip.chase = true;
    }
}

fn render_expression(s: &Session, t: &Track, strip: &mut Strip, live: &LiveInput<'_>, blk: Block, inst: &mut PluginSlot) {
    let Block { pos, frames, .. } = blk;
    let restart = std::mem::take(&mut strip.restart_clip_notes);
    if restart || (live.monitor_only && std::mem::take(&mut strip.clips_played)) {
        strip.mpe.release_clips(inst.plugin.as_mut());
        strip.held.clear();
    }
    let chase = std::mem::take(&mut strip.chase) || restart;
    if chase {
        strip.note_onsets_from = (!midi_note_chase_enabled(s, t.id)).then_some(pos);
        if !live.monitor_only {
            chase_expression(s, t, pos, inst);
        }
    }
    if !live.monitor_only {
        let playback = NotePlayback { chase, onsets_from: strip.note_onsets_from, expression: Some(&mut strip.mpe), shift: strip.midi_shift };
        strip.clip_midi_activity = schedule_notes(s, t, pos, frames, inst, &mut strip.held, &mut strip.live, playback);
        strip.clips_played = true;
    }
    strip.live.begin_block();
    for event in live.audition.iter().flatten().filter(|event| event.track == t.id) {
        strip.live.audition(inst.plugin.as_mut(), event.pitch, event.velocity, s.sample_rate.hz());
    }
    let route = soundcraft_model::MidiInput::of(&t.mixer.input);
    strip.mpe.monitor(inst.plugin.as_mut(), route, live, frames, live.midi_thru.monitors(t), strip.midi_shift);
}

fn render_standard_midi(s: &Session, t: &Track, strip: &mut Strip, live: &LiveInput<'_>, blk: Block, inst: &mut PluginSlot) {
    let Block { pos, frames, .. } = blk;
    // Whether the clips' controller values were sent to the instrument for this block.
    // A start or seek: notes already sounding are struck again too (not when only a live
    // source went away, below; those notes are still held).
    let restart = std::mem::take(&mut strip.restart_clip_notes);
    if restart {
        for pitch in strip.held.drain(..) {
            if !strip.live.holds(pitch) {
                inst.plugin.note_off(0, pitch);
            }
        }
    }
    let chase = std::mem::take(&mut strip.chase) || restart;
    if chase {
        strip.note_onsets_from = (!midi_note_chase_enabled(s, t.id)).then_some(pos);
    }
    let mut chased = chase | std::mem::take(&mut strip.restore_controllers);
    if chased {
        let from_clips = chase_controllers(s, t, pos, inst);
        strip.live.restore_defaults(from_clips, inst.plugin.as_mut());
    }
    // Live sources that went away (a port that lost input, an input the track no longer
    // listens to) let go first, before anything of this block reaches the instrument. The
    // clip notes are the ones held when the block starts (told at the end of the last one).
    // When such a source had moved the instrument's controllers and the track still plays
    // live input, nothing else would set them back: the clips' values as they stand at the
    // start of the block, then those of the devices that are still there. The clips' own
    // events of this block come after that, so a controller a clip changes right at the
    // start of the block keeps its new value.
    strip.live.begin_block();
    let monitor_midi = live.midi_thru.monitors(t);
    if monitor_midi && strip.live.reconcile(t, live.midi_lost, live.ports, inst.plugin.as_mut()) {
        let from_clips = chase_controllers(s, t, pos, inst);
        strip.live.restore_defaults(from_clips, inst.plugin.as_mut());
        strip.live.resend_controllers(inst.plugin.as_mut());
        chased = true;
    }
    if !live.monitor_only {
        let playback = NotePlayback { chase, onsets_from: strip.note_onsets_from, expression: None, shift: strip.midi_shift };
        strip.clip_midi_activity = schedule_notes(s, t, pos, frames, inst, &mut strip.held, &mut strip.live, playback);
        strip.clips_played = true;
    } else {
        // Stopped: the clips are silent, only live MIDI input plays. Playback that ran to its
        // end left the clips' notes without their note-offs: end them here, except a pitch a
        // live key still holds.
        for note in strip.held.drain(..) {
            if !strip.live.holds(note) {
                inst.plugin.note_off(0, note);
            }
        }
        // The clips' sustain pedal goes up too (its own pedal-up will not be played), or the
        // instrument would hold those notes for good. Live input keeps its pedal in
        // `strip.live`, not on the instrument, so keys held live are not released by this.
        // The same after the clips' controllers were sent again while stopped (a live device
        // went away): a pedal the clips hold down there has no pedal-up coming either.
        if std::mem::take(&mut strip.clips_played) || chased {
            inst.plugin.midi(0, [0xB0, 64, 0]);
        }
    }
    strip.live.set_clip_notes(&strip.held);
    for event in live.audition.iter().flatten().filter(|event| event.track == t.id) {
        strip.live.audition(inst.plugin.as_mut(), event.pitch, event.velocity, s.sample_rate.hz());
    }
    if monitor_midi {
        strip.live.play(t, inst.plugin.as_mut(), live.midi, live.ports, frames);
    } else if strip.live.touched() && strip.live.release(inst.plugin.as_mut()) {
        // Live controllers moved the instrument: the next block sets them from the clips.
        strip.restore_controllers = true;
    }
}

struct InsertContext<'a> {
    busses: &'a HashMap<BusId, BusBuf>,
    edit: &'a soundcraft_model::EditState,
    input: &'a [Vec<f32>],
}

/// Run the active inserts in order; records their latency and the first gain reduction.
fn run_inserts(t: &Track, strip: &mut Strip, blk: Block, transport: &Transport, input_age: SignalAge, context: InsertContext<'_>) {
    let InsertContext { busses, edit, input } = context;
    let Block { pos, frames, .. } = blk;
    let mut gr = 0.0f32;
    if strip.insert_gr.len() != t.mixer.inserts.len() {
        strip.insert_gr.resize(t.mixer.inserts.len(), 0.0);
    }
    strip.insert_gr.fill(0.0);
    strip.hardware_insert_state = None;
    let inst_latency = strip.instrument_latency();
    let mut latency = inst_latency;
    let mut send_age = input_age.delayed(inst_latency);
    let mut program_delay = 0usize;
    let mut channels = strip.input_channels();
    for (i, ins) in t.mixer.inserts.iter().enumerate() {
        if strip.widen_at == Some(i) {
            // A centered mono input has the same power with or without the widening insert.
            if let [left, right] = strip.buf.as_mut_slice() {
                for (left, right) in left.iter_mut().zip(right).take(frames) {
                    *left *= std::f32::consts::FRAC_1_SQRT_2;
                    *right = *left;
                }
            }
            channels = 2;
        }
        let signal = &mut strip.buf[..channels];
        let Some(ins) = ins else { continue };
        if ins.plugin == soundcraft_model::hardware_insert::ID {
            if !ins.active || ins.bypass || strip.offline_hardware || strip.dsp_status.active() {
                continue;
            }
            let connected = strip.hardware_insert.ready(i, channels);
            strip.hardware_insert_state = Some((i, connected));
            if connected {
                strip.hardware_insert.exchange(signal, input, frames);
                let round_trip = strip.hardware_insert.latency(i, channels);
                latency = latency.saturating_add(round_trip);
                send_age = send_age.delayed(round_trip);
            } else {
                zero_buf(signal, frames);
            }
            continue;
        }
        if strip.dsp_insert_status.get(i) == Some(&super::tracking_dsp::InsertStatus::Capacity) {
            continue;
        }
        let slot = if strip.dsp_status.active() {
            strip.dsp_plugins.get_mut(i).and_then(Option::as_mut).filter(|slot| slot.id == ins.plugin && slot.ch == channels)
        } else {
            strip.plugins.get_mut(i).and_then(Option::as_mut)
        };
        let Some(slot) = slot else { continue };
        if !ins.active || ins.bypass || slot.failed {
            slot.key_alignment.clear();
            continue;
        }
        apply_params(slot, ins, t, i, pos.saturating_sub(program_delay as Samples), edit);
        slot.set_audio_transport(transport);
        if let Some(id) = strip.key_inputs.get(i).copied().flatten().filter(|_| slot.mono.is_none()) {
            let bus = busses.get(&id).filter(|bus| soundcraft_model::sidechain::supports_key_format(bus.fmt));
            let budget = strip.key_program_budget.map(|base| base.saturating_sub(program_delay));
            let (key, pad) = slot.key_alignment.align(id, bus, signal, frames, budget, send_age);
            slot.plugin.process_with_key(signal, frames, key);
            program_delay += pad;
            send_age = send_age.delayed(pad);
        } else {
            slot.key_alignment.clear();
            if slot.mono.is_some() {
                slot.process_audio(signal, frames);
            } else {
                slot.aux.process(slot.plugin.as_mut(), signal, frames);
            }
        }
        if contain_failure(slot, signal, frames) {
            strip.failures.record(i);
            continue;
        }
        let declared_latency = slot.plugin.latency();
        latency = latency.saturating_add(declared_latency);
        send_age = send_age.delayed(declared_latency);
        slot.aux.produced = Some((send_age, latency.saturating_add(program_delay)));
        let reduction = slot.plugin.gain_reduction_db();
        if let Some(slot_reduction) = strip.insert_gr.get_mut(i) {
            *slot_reduction = reduction.max(0.0);
        }
        if gr == 0.0 {
            gr = reduction;
        }
    }
    strip.gr = gr;
    strip.key_program_delay = program_delay;
    strip.set_reported_latency(latency);
    strip.send_pre_age = send_age;
    strip.send_post_age = send_age;
}

/// The saved monitor trim for the transport mode, dB. A missing value is the ordinary fader.
pub(crate) fn monitor_db(edit: &soundcraft_model::EditState, track: soundcraft_model::TrackId, recording: bool) -> f32 {
    let key = if recording { "monitor.record." } else { "monitor.playback." };
    edit.values.get(&format!("{key}{}", track.0)).copied().map_or(0.0, |db| db.clamp(-144.0, 12.0) as f32)
}

/// Fader gain (volume, trim and VCA automation), read at every sample of the block.
fn apply_fader(t: &Track, vca: Option<&Track>, strip: &mut Strip, blk: Block, edit: &soundcraft_model::EditState) {
    let Block { pos, frames, .. } = blk;
    let fader = FaderAutomation::new(t, edit);
    let [base, trim] = fader.levels;
    // VCA master: its fader offsets the member's, and its mute mutes the member.
    let vca_level = vca.map_or(Level::Fixed(0.0), |master| volume_level(master, edit));
    if strip.muted {
        apply_gain(&[Level::Fixed(-144.0)], pos, frames, fader.max_db, &mut strip.buf);
    } else if vca.is_some()
        && let Some(db) = soundcraft_model::vca_monitor_level(edit, t.id)
    {
        apply_gain(&[Level::Fixed(db)], pos, frames, fader.max_db, &mut strip.buf);
    } else {
        apply_gain(&[base, trim, vca_level], pos, frames, fader.max_db, &mut strip.buf);
    }
}

/// Track mute gates the audio and its pre-fader tap without splitting processor blocks.
/// A VCA's mute lane is combined with the member's mute at the same render position.
fn gate_mute_automation(t: &Track, vca: Option<&Track>, strip: &mut Strip, blk: Block, edit: &soundcraft_model::EditState) {
    let Block { pos, frames, .. } = blk;
    if blk.automation_suspended {
        return;
    }
    let member_muting = mute_lane(t, edit);
    let vca_muting = vca.and_then(|track| mute_lane(track, edit));
    if member_muting.is_none() && vca_muting.is_none() {
        return;
    }
    for i in 0..frames {
        let at = pos.saturating_add(i64::try_from(i).unwrap_or(i64::MAX));
        if member_muting.is_some_and(|lane| lane.value_at(at, 0.0) >= 0.5) || vca_muting.is_some_and(|lane| lane.value_at(at, 0.0) >= 0.5) {
            for channel in strip.buf.iter_mut().chain(strip.pre.iter_mut()) {
                if let Some(sample) = channel.get_mut(i) {
                    *sample = 0.0;
                }
            }
        }
    }
}

fn mute_lane<'a>(t: &'a Track, edit: &soundcraft_model::EditState) -> Option<&'a soundcraft_model::AutomationLane> {
    let lane = t.lane(&AutoParam::Mute)?;
    (t.mixer.automation_mode.reads()
        && !lane.points.is_empty()
        && soundcraft_model::automation_lane_enabled(edit, soundcraft_model::AutomationLaneAccess::Read, t.id, &lane.param))
    .then_some(lane)
}

fn monitors_instrument(track: &Track, strip: &Strip, live: &LiveInput<'_>) -> bool {
    live.midi_thru.monitors(track)
        || strip.live.touched()
        || strip.live.audition_pending()
        || live.audition.iter().flatten().any(|event| event.track == track.id)
}

pub(crate) fn needs_pre_fader_audio(s: &Session, track: &Track, block: Block) -> bool {
    (block.pre_fader_listen && super::routing::solo_source(s, track)) || track.mixer.sends.iter().flatten().any(|send| send.pre_fader)
}

pub(crate) fn process_strip(s: &Session, t: &Track, strip: &mut Strip, busses: &HashMap<BusId, BusBuf>, live: &LiveInput<'_>, blk: Block) {
    let Block { pos, frames, any_solo, click_track, .. } = blk;
    strip.console_activity = None;
    strip.clip_midi_activity = false;
    for slot in strip.plugins.iter_mut().flatten().chain(strip.instrument.as_mut()) {
        slot.aux.produced = None;
    }
    zero_buf(&mut strip.buf, frames);
    let channels = strip.input_channels();
    let mut input_age = SignalAge::Known(0);
    let transport = transport_at(s, pos, !live.monitor_only, live.recording);
    let auto_input =
        if live.monitor_only { !live.mute_armed_while_stopped } else { live.recording && live.punch.is_none_or(|punch| punch.contains(pos)) };
    let software_monitor = if live.recording && live.low_latency_monitoring && t.mixer.record_arm {
        false
    } else {
        t.mixer.input_monitor || (t.mixer.record_arm && auto_input)
    };
    if let Some(audio) = &strip.frozen_audio {
        if !live.monitor_only {
            let delay = strip.frozen_input_delay;
            input_age = input_age.delayed(delay);
            copy_freeze_audio(audio, &mut strip.buf[..channels], pos.saturating_sub(delay as Samples), frames);
        }
    } else {
        match t.kind {
            TrackKind::Audio if !strip.input_inactive && super::monitors_bus(t, live.bus_monitor) => {
                input_age = read_aux_bus(t, strip, busses, frames)
            }
            TrackKind::Audio if !strip.input_inactive && software_monitor && !matches!(strip.renderer_return, RendererReturn::Unassigned) => {
                strip.renderer_return.copy(live.input, &mut strip.buf[..channels], frames);
            }
            TrackKind::Audio if !strip.input_inactive && !matches!(t.mixer.input, Route::Bus(_)) && !live.input.is_empty() && software_monitor => {
                monitor_input(t, strip, live, frames);
            }
            TrackKind::Audio if live.monitor_only => {}
            // Stopped instruments play monitored MIDI or editor audition, including bounded release.
            TrackKind::Instrument | TrackKind::Midi if live.monitor_only && !monitors_instrument(t, strip, live) => {}
            TrackKind::Audio => render_audio_clips(s, t, strip, blk),
            TrackKind::Aux | TrackKind::Folder if !strip.input_inactive => {
                input_age = read_aux_bus(t, strip, busses, frames);
            }
            TrackKind::Instrument | TrackKind::Midi => render_instrument(s, t, strip, live, blk, &transport),
            _ => {}
        }
    }
    if click_track == Some(t.id) {
        super::click::render(s, pos, frames, &mut strip.buf[..channels]);
        input_age.include(SignalAge::Known(0));
    }
    let trim = db_to_gain(t.mixer.trim_db) * if t.mixer.phase_invert { -1.0 } else { 1.0 };
    if strip.frozen_audio.is_none() && (trim - 1.0).abs() > f32::EPSILON {
        for c in strip.buf.iter_mut() {
            c.iter_mut().take(frames).for_each(|x| *x *= trim);
        }
    }
    let audio = t.kind == TrackKind::Audio;
    if audio && !strip.console_post_insert && strip.frozen_audio.is_none() {
        strip.apply_console(blk, channels);
    }
    run_inserts(t, strip, blk, &transport, input_age, InsertContext { busses, edit: &s.edit, input: live.input });
    if audio && strip.console_post_insert {
        strip.apply_console(blk, strip.buf.len());
    }
    let soloed_out = solo_muted(s, t, any_solo);
    let vca = t.mixer.vca.and_then(|id| s.track(TrackId(id))).filter(|track| track.kind == TrackKind::Vca);
    strip.muted = t.mixer.mute || soloed_out || vca.is_some_and(|track| track.mixer.mute);
    if needs_pre_fader_audio(s, t, blk) {
        strip.pre.resize_with(strip.buf.len(), Vec::new);
        for (d, src) in strip.pre.iter_mut().zip(strip.buf.iter()) {
            d.clear();
            d.extend_from_slice(src.get(..frames).unwrap_or(&[]));
        }
    }
    let fader_block = Block { pos: pos.saturating_sub(strip.key_program_delay as Samples), ..blk };
    apply_fader(t, vca, strip, fader_block, &s.edit);
    gate_mute_automation(t, vca, strip, fader_block, &s.edit);
}

/// Frozen media starts at session zero. The strip was already cleared, including
/// samples before or after the cache and playback while the transport is stopped.
fn copy_freeze_audio(source: &SourceAudio, dest: &mut [Vec<f32>], pos: Samples, frames: usize) {
    let offset = usize::try_from(pos.saturating_neg().max(0)).unwrap_or(usize::MAX).min(frames);
    let Ok(first) = usize::try_from(pos.max(0)) else { return };
    for (from, to) in source.buffer.channels.iter().zip(dest) {
        let count = (frames - offset).min(from.len().saturating_sub(first));
        if count > 0 {
            to[offset..offset + count].copy_from_slice(&from[first..first + count]);
        }
    }
}

/// Silences a block the plugin filled with NaN or infinity and takes the plugin out until the
/// next [`MixEngine::reset`]. True then.
pub(crate) fn contain_failure(slot: &mut PluginSlot, buf: &mut [Vec<f32>], frames: usize) -> bool {
    // A branch-free fold vectorizes; `all` runs about 8 times slower here.
    if buf.iter().all(|c| c.get(..frames).unwrap_or(c).iter().fold(true, |ok, x| ok & x.is_finite())) {
        return false;
    }
    for c in buf.iter_mut() {
        c.iter_mut().take(frames).for_each(|x| *x = 0.0);
    }
    slot.failed = true;
    true
}

pub(crate) struct StripWidths {
    pub input: usize,
    pub widen_at: Option<usize>,
}

impl StripWidths {
    pub fn new(track: &Track, main_channels: usize) -> Self {
        let input = super::track_processing_width(track.kind, track.format, main_channels);
        let widen_at = if track.kind == TrackKind::Audio && input == 1 {
            let widening = soundcraft_dsp::plugins::auto_pan::STEREO_FROM_MONO_INFO.id;
            track.mixer.inserts.iter().position(|insert| insert.as_ref().is_some_and(|insert| insert.active && insert.plugin == widening))
        } else {
            None
        };
        Self { input, widen_at }
    }

    pub fn through(&self, slot: usize) -> usize {
        if self.widen_at.is_some_and(|widen_at| widen_at <= slot) { 2 } else { self.input }
    }
}

/// The format a strip's buffer actually carries (a mono instrument renders in stereo).
pub(crate) fn strip_format(t: &Track, n: usize) -> ChannelFormat {
    if t.format.channels().min(MAX_CHANNELS) == n { t.format } else { ChannelFormat::for_channels(n) }
}

/// Record insert latency without processing audio, so this block can compensate for it.
pub(crate) fn note_insert_latency(t: &Track, strip: &mut Strip, blk: Block, edit: &soundcraft_model::EditState) {
    let mut latency = 0usize;
    for (i, ins) in t.mixer.inserts.iter().enumerate() {
        let Some(ins) = ins else { continue };
        if ins.plugin == soundcraft_model::hardware_insert::ID {
            if ins.active && !ins.bypass && !strip.offline_hardware && !strip.dsp_status.active() {
                latency += strip.hardware_insert.latency(i, strip.input_channels());
            }
            continue;
        }
        if strip.dsp_insert_status.get(i) == Some(&super::tracking_dsp::InsertStatus::Capacity) {
            continue;
        }
        let slot = if strip.dsp_status.active() {
            strip.dsp_plugins.get_mut(i).and_then(Option::as_mut).filter(|slot| slot.id == ins.plugin)
        } else {
            strip.plugins.get_mut(i).and_then(Option::as_mut)
        };
        let Some(slot) = slot else { continue };
        if !ins.active || ins.bypass || slot.failed {
            continue;
        }
        apply_params(slot, ins, t, i, blk.pos, edit);
        latency = latency.saturating_add(slot.plugin.latency());
    }
    strip.set_reported_latency(latency);
}

pub(crate) fn apply_params(
    slot: &mut PluginSlot,
    ins: &soundcraft_model::Insert,
    t: &Track,
    i: usize,
    pos: Samples,
    edit: &soundcraft_model::EditState,
) {
    // Automation lanes address insert slots; the instrument (`INSTRUMENT_SLOT`) has none, so it
    // must not pick up slot A's lanes.
    let Some(slot_u8) = u8::try_from(i).ok().filter(|_| !edit.flag(soundcraft_model::AUTOMATION_SUSPENDED)) else {
        return apply_values(slot, ins, |_, v| v);
    };
    let lanes = &t.automation;
    let name = |j: usize| match lanes.get(j).map(|l| &l.param) {
        Some(AutoParam::Plugin { param, .. }) => param.as_str(),
        _ => "",
    };
    // This slot's lanes, ordered by parameter name (the parameter map's order) and keeping only
    // the first lane per name (the one a lookup by name finds). Matching them to the parameters
    // in one merge costs O(lanes log lanes + params) per block, not O(lanes x params).
    let mut order = std::mem::take(&mut slot.lanes);
    order.clear();
    if t.mixer.automation_mode.reads() {
        order
            .extend(lanes.iter().enumerate().filter(|(_, l)| matches!(&l.param, AutoParam::Plugin { slot, .. } if *slot == slot_u8)).map(|(j, _)| j));
        if !order.iter().any(|&j| lanes.get(j).is_some_and(|l| !l.points.is_empty())) {
            order.clear();
        }
        order.sort_unstable_by(|&a, &b| name(a).cmp(name(b)).then(a.cmp(&b)));
        order.dedup_by(|later, kept| name(*later) == name(*kept));
    }
    let mut next = order.iter().copied().peekable();
    apply_values(slot, ins, |k, val| {
        while next.next_if(|&j| name(j) < k).is_some() {}
        if let Some(l) = next.peek().filter(|&&j| name(j) == k).and_then(|&j| lanes.get(j))
            && !l.points.is_empty()
            && soundcraft_model::automation_lane_enabled(edit, soundcraft_model::AutomationLaneAccess::Read, t.id, &l.param)
        {
            return l.value_at(pos, val);
        }
        val
    });
    slot.lanes = order;
}

/// Sends each stored param (as mapped by `value`) to the plugin when it changed since last time.
fn apply_values(slot: &mut PluginSlot, ins: &soundcraft_model::Insert, mut value: impl FnMut(&str, f32) -> f32) {
    let drums = ins.plugin == soundcraft_model::drum_samples::DRUM_SYNTH_ID;
    if drums {
        slot.plugin.set_drum_delay_sends(&soundcraft_model::drum_samples::drum_delay_sends(ins));
    }
    if drums || ins.plugin == "sampler" {
        // Instrument media and macro assignments share the serialized parameter map.
        // Visit only the actual DSP controls.
        let params = slot.plugin.info().params;
        if slot.applied.len() != params.len() {
            slot.applied = vec![f32::NAN; params.len()];
        }
        for (param, last) in params.iter().zip(&mut slot.applied) {
            let val = value(param.id, ins.params.get(param.id).copied().unwrap_or(param.default));
            if val.to_bits() != last.to_bits() {
                slot.plugin.set_param(param.id, val);
                *last = val;
            }
        }
        return;
    }
    if slot.applied.len() != ins.params.len() {
        slot.applied = vec![f32::NAN; ins.params.len()];
    }
    for (index, (parameter, v)) in ins.params.iter().enumerate() {
        let val = value(parameter, *v);
        if val.to_bits() != slot.applied[index].to_bits() {
            slot.apply_channel_parameter(parameter, val);
            slot.applied[index] = val;
        }
    }
}

#[cfg(test)]
mod apply_params_tests {
    use super::*;
    use soundcraft_model::{AutomationLane, Insert};
    use std::sync::Mutex;

    /// A built-in gain that logs every parameter set.
    struct Recorder {
        inner: Box<dyn Plugin>,
        sets: Arc<Mutex<Vec<(String, f32)>>>,
    }

    impl Plugin for Recorder {
        fn info(&self) -> &'static soundcraft_dsp::PluginInfo {
            self.inner.info()
        }
        fn prepare(&mut self, sr: f32, mb: usize, ch: usize) {
            self.inner.prepare(sr, mb, ch);
        }
        fn reset(&mut self) {
            self.inner.reset();
        }
        fn set_param(&mut self, id: &str, v: f32) -> bool {
            self.sets.lock().unwrap().push((id.to_string(), v));
            true
        }
        fn param(&self, id: &str) -> Option<f32> {
            self.inner.param(id)
        }
        fn process(&mut self, io: &mut [Vec<f32>], frames: usize) {
            self.inner.process(io, frames);
        }
    }

    fn recorder() -> (PluginSlot, Arc<Mutex<Vec<(String, f32)>>>) {
        let sets = Arc::new(Mutex::new(Vec::new()));
        let plugin = Box::new(Recorder { inner: soundcraft_dsp::create("gain").unwrap(), sets: Arc::clone(&sets) });
        (
            PluginSlot {
                id: "gain".into(),
                ch: 2,
                mono: None,
                media_key: None,
                plugin,
                aux: Default::default(),
                applied: Vec::new(),
                lanes: Vec::new(),
                key_alignment: Default::default(),
                failed: false,
                retried: false,
            },
            sets,
        )
    }

    fn lane(slot: u8, param: &str, point: Option<f32>) -> AutomationLane {
        let mut l = AutomationLane::new(AutoParam::Plugin { slot, param: param.into() });
        if let Some(v) = point {
            l.set_point(0, v);
        }
        l
    }

    #[test]
    fn first_lane_per_param_of_this_slot_drives_it() {
        let mut s = Session::default();
        let t = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, None);
        let tr = s.track_mut(t).unwrap();
        tr.automation = vec![
            lane(0, "c", None),
            lane(1, "a", Some(5.0)),
            lane(0, "b", Some(9.0)),
            lane(0, "c", Some(7.0)),
            lane(0, "zz", Some(1.0)),
            lane(0, "b", Some(8.0)),
        ];
        let mut ins = Insert::new("gain");
        for (k, v) in [("a", 1.0), ("b", 2.0), ("c", 3.0), ("d", 4.0)] {
            ins.params.insert(k.into(), v);
        }
        let (mut slot, sets) = recorder();
        apply_params(&mut slot, &ins, tr, 0, 0, &soundcraft_model::EditState::default());
        let got = sets.lock().unwrap().clone();
        let want: Vec<(String, f32)> = [("a", 1.0), ("b", 9.0), ("c", 3.0), ("d", 4.0)].iter().map(|(k, v)| (k.to_string(), *v)).collect();
        assert_eq!(got, want);
        // Unchanged values are not sent again.
        apply_params(&mut slot, &ins, tr, 0, 0, &soundcraft_model::EditState::default());
        assert_eq!(sets.lock().unwrap().len(), 4);
    }

    #[test]
    fn many_params_and_lanes_apply_without_a_quadratic_search() {
        let n = 40_000;
        let mut s = Session::default();
        let t = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, None);
        let tr = s.track_mut(t).unwrap();
        tr.automation = (0..n).rev().map(|i| lane(0, &format!("p{i:06}"), Some(i as f32))).collect();
        let mut ins = Insert::new("gain");
        for i in 0..n {
            ins.params.insert(format!("p{i:06}"), -1.0);
        }
        let (mut slot, sets) = recorder();
        let start = std::time::Instant::now();
        apply_params(&mut slot, &ins, tr, 0, 0, &soundcraft_model::EditState::default());
        assert!(start.elapsed() < std::time::Duration::from_secs(5), "{:?}", start.elapsed());
        let got = sets.lock().unwrap();
        assert_eq!(got.len(), n);
        assert!(got.iter().all(|(k, v)| k == &format!("p{:06}", *v as usize)));
    }
}
