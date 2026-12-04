//! Subtractive Synth: 16-voice polyphonic, two PolyBLEP oscillators, resonant state-variable
//! filter (TPT form) with its own ADSR, amp ADSR, optional glide, noise, and a sub oscillator.

use crate::osc::{Osc, Waveform};
use crate::params::{Params, choice, lin, log, param_plumbing, toggle};
use crate::util::{Lfo, Rng, Smoother, frames_in, ms_to_samples, note_hz, sane_channels, sane_sr, sort_events};
use crate::{Category, ParamInfo, Plugin, PluginInfo, Transport, Unit, db_to_gain};

mod arpeggiator;
mod mod_lfo;
pub use arpeggiator::ARP_ORDERS;
mod mod_matrix;
pub use mod_lfo::{LFO_DIVISIONS, LFO_MODES, LFO_RESTART};
pub use mod_matrix::{MOD_DESTINATIONS, MOD_SLOTS, MOD_SOURCES};

pub(crate) const MAX_EVENTS: usize = 512;

#[derive(Debug, Clone, Copy)]
pub(crate) enum EventKind {
    On(u8, u8),
    DrumHit(u8, u8, i8, i8),
    Off(u8),
    AllOff,
    Sustain(bool),
    /// Pitch bend as a frequency ratio.
    Bend(f32),
    ResetControllers,
    Expression([u8; 3]),
}

/// Pitch bend range, semitones each way.
const BEND_RANGE: f32 = 2.0;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Event {
    pub(crate) offset: usize,
    pub(crate) kind: EventKind,
}

/// Fixed-capacity event queue (never reallocates on the audio thread).
#[derive(Debug)]
pub(crate) struct EventQueue {
    ev: Vec<Event>,
}

impl EventQueue {
    pub(crate) fn new() -> Self {
        Self { ev: Vec::with_capacity(MAX_EVENTS) }
    }

    /// Queue an event for the next block. A full queue drops it, unless it ends notes (a note
    /// off, all notes off, the sustain pedal going up): a release takes the place of the last
    /// queued event that is not one, because a dropped release leaves a voice on for good while
    /// a dropped note-on or controller is only missed. Should the queue hold nothing but
    /// releases, the last one becomes All Notes Off, which covers the new one too.
    pub(crate) fn push(&mut self, offset: usize, kind: EventKind) {
        if self.ev.len() < MAX_EVENTS {
            self.ev.push(Event { offset, kind });
            return;
        }
        let releases = |k: &EventKind| match k {
            EventKind::Off(_) | EventKind::AllOff | EventKind::Sustain(false) => true,
            EventKind::Expression([status, key, value]) => match status & 0xF0 {
                0x80 => true,
                0x90 => *value == 0,
                0xB0 => matches!(key, 120 | 121 | 123) || (*key == 64 && *value < 64),
                _ => false,
            },
            _ => false,
        };
        if !releases(&kind) {
            log::warn!("instrument event queue full; dropping event");
            return;
        }
        match self.ev.iter_mut().rev().find(|e| !releases(&e.kind)) {
            Some(e) => *e = Event { offset, kind },
            None => {
                if let Some(last) = self.ev.last_mut() {
                    last.kind = EventKind::AllOff;
                }
            }
        }
    }

    pub(crate) fn sorted(&mut self) -> &[Event] {
        sort_events(&mut self.ev, |e| e.offset);
        &self.ev
    }

    pub(crate) fn clear(&mut self) {
        self.ev.clear();
    }
}

const WAVES: &[&str] = &["Saw", "Square", "Sine", "Triangle"];

fn wave(i: usize) -> Waveform {
    match i {
        1 => Waveform::Square,
        2 => Waveform::Sine,
        3 => Waveform::Triangle,
        _ => Waveform::Saw,
    }
}

const FILTER_TYPE: usize = 8;
const FILTER_TYPES: &[&str] = &["Low Pass", "High Pass", "Band Pass"];

#[derive(Clone, Copy)]
enum FilterType {
    Low,
    High,
    Band,
}

impl FilterType {
    fn from_choice(choice: usize) -> Self {
        match choice {
            1 => Self::High,
            2 => Self::Band,
            _ => Self::Low,
        }
    }
}

const MOD_FIRST: usize = 20;
const LFO_RATE: usize = MOD_FIRST + MOD_SLOTS.len() * 3;
const LFO_MODE: usize = LFO_RATE + 1;
const LFO_DIVISION: usize = LFO_RATE + 2;
const LFO_RESTART_MODE: usize = LFO_RATE + 3;
const LFO_PHASE: usize = LFO_RATE + 4;
const ARP_ENABLE: usize = LFO_PHASE + 1;
const ARP_ORDER: usize = LFO_PHASE + 2;
const ARP_DIVISION: usize = LFO_PHASE + 3;
const ARP_GATE: usize = LFO_PHASE + 4;
const NOISE_LEVEL: usize = ARP_GATE + 1;
const SUB_LEVEL: usize = NOISE_LEVEL + 1;
const SAW_STACK: usize = SUB_LEVEL + 1;
const SAW_STACK_CHOICES: &[&str] = &["Single Saw", "3 Saws", "5 Saws", "7 Saws"];
// The widest pair is present in every stack. Larger stacks fill in 16- and 8-cent pairs.
const SAW_DETUNE: [f32; 6] = [0.9862327, 1.0139595, 0.9908006, 1.0092849, 0.9953897, 1.0046316];
const SAW_PHASES: [f32; 6] = [1.0 / 3.0, 2.0 / 3.0, 1.0 / 5.0, 4.0 / 5.0, 1.0 / 7.0, 6.0 / 7.0];

static SYNTH_PARAMS: [ParamInfo; SAW_STACK + 1] = [
    choice("osc1_wave", "Osc 1", WAVES, 0),
    choice("osc2_wave", "Osc 2", WAVES, 0),
    lin("osc2_semitones", "Osc 2 Pitch", -24.0, 24.0, 0.0, Unit::Semitones),
    lin("osc2_detune", "Osc 2 Detune", -100.0, 100.0, 7.0, Unit::Cents),
    lin("osc_mix", "Osc Mix", 0.0, 100.0, 50.0, Unit::Percent),
    log("cutoff", "Cutoff", 20.0, 20000.0, 2000.0, Unit::Hz),
    lin("resonance", "Resonance", 0.0, 100.0, 20.0, Unit::Percent),
    lin("filter_env_amount", "Filter Env", -100.0, 100.0, 30.0, Unit::Percent),
    choice("filter_type", "Filter Type", FILTER_TYPES, 0),
    log("amp_attack", "Amp Attack", 0.5, 5000.0, 5.0, Unit::Ms),
    log("amp_decay", "Amp Decay", 1.0, 5000.0, 200.0, Unit::Ms),
    lin("amp_sustain", "Amp Sustain", 0.0, 100.0, 70.0, Unit::Percent),
    log("amp_release", "Amp Release", 1.0, 10000.0, 300.0, Unit::Ms),
    log("filter_attack", "Filter Attack", 0.5, 5000.0, 5.0, Unit::Ms),
    log("filter_decay", "Filter Decay", 1.0, 5000.0, 300.0, Unit::Ms),
    lin("filter_sustain", "Filter Sustain", 0.0, 100.0, 30.0, Unit::Percent),
    log("filter_release", "Filter Release", 1.0, 10000.0, 300.0, Unit::Ms),
    lin("glide", "Glide", 0.0, 1000.0, 0.0, Unit::Ms),
    lin("velocity", "Velocity Sens", 0.0, 100.0, 70.0, Unit::Percent),
    lin("level", "Level", -48.0, 6.0, -6.0, Unit::Db),
    choice(MOD_SLOTS[0][0], "Modulation 1 Source", MOD_SOURCES, 0),
    choice(MOD_SLOTS[0][1], "Modulation 1 Destination", MOD_DESTINATIONS, 0),
    lin(MOD_SLOTS[0][2], "Modulation 1 Amount", -100.0, 100.0, 0.0, Unit::Percent),
    choice(MOD_SLOTS[1][0], "Modulation 2 Source", MOD_SOURCES, 0),
    choice(MOD_SLOTS[1][1], "Modulation 2 Destination", MOD_DESTINATIONS, 0),
    lin(MOD_SLOTS[1][2], "Modulation 2 Amount", -100.0, 100.0, 0.0, Unit::Percent),
    choice(MOD_SLOTS[2][0], "Modulation 3 Source", MOD_SOURCES, 0),
    choice(MOD_SLOTS[2][1], "Modulation 3 Destination", MOD_DESTINATIONS, 0),
    lin(MOD_SLOTS[2][2], "Modulation 3 Amount", -100.0, 100.0, 0.0, Unit::Percent),
    choice(MOD_SLOTS[3][0], "Modulation 4 Source", MOD_SOURCES, 0),
    choice(MOD_SLOTS[3][1], "Modulation 4 Destination", MOD_DESTINATIONS, 0),
    lin(MOD_SLOTS[3][2], "Modulation 4 Amount", -100.0, 100.0, 0.0, Unit::Percent),
    log("lfo_rate", "LFO Rate", 0.05, 20.0, 1.0, Unit::Hz),
    choice("lfo_mode", "LFO Mode", LFO_MODES, 0),
    choice("lfo_division", "LFO Subdivision", LFO_DIVISIONS, 2),
    choice("lfo_restart", "LFO Restart", LFO_RESTART, 0),
    lin("lfo_phase", "LFO Start Phase", 0.0, 360.0, 0.0, Unit::None),
    toggle("arp_enable", "Enable Arpeggiator", false),
    choice("arp_order", "Arpeggiator Order", ARP_ORDERS, 0),
    choice("arp_division", "Arpeggiator Subdivision", LFO_DIVISIONS, 3),
    lin("arp_gate", "Arpeggiator Gate", 1.0, 100.0, 50.0, Unit::Percent),
    lin("noise_level", "Noise Level", 0.0, 100.0, 0.0, Unit::Percent),
    lin("sub_level", "Sub Oscillator Level", 0.0, 100.0, 0.0, Unit::Percent),
    choice("saw_stack", "Osc 1 Saw Stack", SAW_STACK_CHOICES, 0),
];

pub static SYNTH_INFO: PluginInfo = PluginInfo {
    id: "subtractive_synth",
    name: "Subtractive Synth",
    short_name: "SubSynth",
    category: Category::Instrument,
    params: &SYNTH_PARAMS,
    is_instrument: true,
    audiosuite: false,
};

const VOICES: usize = 16;
const SILENT: f32 = 1.0e-5;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Stage {
    Idle,
    Attack,
    Decay,
    Sustain,
    Release,
}

/// Linear-attack, exponential decay/release ADSR. Times are "to -60 dB" for decay/release.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Adsr {
    pub(crate) stage: Stage,
    pub(crate) level: f32,
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct AdsrRates {
    attack: f32,
    decay: f32,
    sustain: f32,
    release: f32,
}

impl AdsrRates {
    pub(crate) fn new(a_ms: f32, d_ms: f32, s: f32, r_ms: f32, sr: f32) -> Self {
        let exp60 = |ms: f32| (0.001f32.ln() / ms_to_samples(ms, sr).max(1.0)).exp();
        Self { attack: 1.0 / ms_to_samples(a_ms, sr).max(1.0), decay: exp60(d_ms), sustain: s.clamp(0.0, 1.0), release: exp60(r_ms) }
    }
}

impl Adsr {
    pub(crate) const fn new() -> Self {
        Self { stage: Stage::Idle, level: 0.0 }
    }

    pub(crate) fn gate_on(&mut self) {
        self.stage = Stage::Attack;
    }

    pub(crate) fn gate_off(&mut self) {
        if self.stage != Stage::Idle {
            self.stage = Stage::Release;
        }
    }

    #[inline]
    pub(crate) fn next(&mut self, r: &AdsrRates) -> f32 {
        match self.stage {
            Stage::Idle => self.level = 0.0,
            Stage::Attack => {
                self.level += r.attack;
                if self.level >= 1.0 {
                    self.level = 1.0;
                    self.stage = Stage::Decay;
                }
            }
            Stage::Decay => {
                self.level = r.sustain + (self.level - r.sustain) * r.decay;
                if (self.level - r.sustain).abs() < 1e-4 {
                    self.stage = Stage::Sustain;
                }
            }
            Stage::Sustain => self.level = r.sustain,
            Stage::Release => {
                self.level *= r.release;
                if self.level < SILENT {
                    self.level = 0.0;
                    self.stage = Stage::Idle;
                }
            }
        }
        self.level
    }
}

/// Topology-preserving-transform state-variable filter.
#[derive(Debug, Clone, Copy, Default)]
struct Svf {
    ic1: f32,
    ic2: f32,
}

impl Svf {
    #[inline]
    fn process(&mut self, x: f32, g: f32, k: f32, filter_type: FilterType) -> f32 {
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        let v3 = x - self.ic2;
        let v1 = a1 * self.ic1 + a2 * v3;
        let v2 = self.ic2 + a2 * self.ic1 + a3 * v3;
        self.ic1 = crate::util::flush(2.0 * v1 - self.ic1);
        self.ic2 = crate::util::flush(2.0 * v2 - self.ic2);
        let y = match filter_type {
            FilterType::Low => v2,
            FilterType::High => x - k * v1 - v2,
            FilterType::Band => v1,
        };
        if y.is_finite() {
            y
        } else {
            *self = Svf::default();
            0.0
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Voice {
    note: u8,
    channel: u8,
    vel: f32,
    velocity: f32,
    freq: f32,
    target: f32,
    osc1: Osc,
    saw_stack: [Osc; SAW_DETUNE.len()],
    osc2: Osc,
    sub: Osc,
    noise: Rng,
    mod_lfo: Lfo,
    amp: Adsr,
    filt: Adsr,
    svf: Svf,
    age: u64,
    held: bool,
    /// Released while the sustain pedal was down.
    sustained: bool,
}

impl Voice {
    fn new(seed: u32) -> Self {
        Self {
            note: 0,
            channel: 0,
            vel: 0.0,
            velocity: 0.0,
            freq: 440.0,
            target: 440.0,
            osc1: Osc::new(seed),
            saw_stack: [Osc::new(seed); SAW_DETUNE.len()],
            osc2: Osc::new(seed.wrapping_mul(7919)),
            sub: Osc::new(seed),
            noise: Rng::new(seed ^ 0xA3C5_9AC3),
            mod_lfo: Lfo::new(),
            amp: Adsr::new(),
            filt: Adsr::new(),
            svf: Svf::default(),
            age: 0,
            held: false,
            sustained: false,
        }
    }

    fn active(&self) -> bool {
        self.amp.stage != Stage::Idle
    }
}

/// Channel 1 is the lower-zone master. The other channels carry individual voices.
#[derive(Clone, Copy)]
struct Expression {
    bend: f32,
    pressure: f32,
    timbre: f32,
    sustain: bool,
}

impl Default for Expression {
    fn default() -> Self {
        Self { bend: 1.0, pressure: 1.0, timbre: 1.0, sustain: false }
    }
}

/// Polyphonic subtractive synthesizer.
pub struct SubtractiveSynth {
    p: Params,
    sr: f32,
    ch: usize,
    voices: [Voice; VOICES],
    events: EventQueue,
    amp_rates: AdsrRates,
    filt_rates: AdsrRates,
    glide_coef: f32,
    last_freq: Option<f32>,
    counter: u64,
    level: Smoother,
    cutoff: Smoother,
    noise_level: Smoother,
    sub_level: Smoother,
    saw_voices: usize,
    saw_gain: f32,
    sustain: bool,
    bend: f32,
    expression: [Expression; 16],
    matrix: mod_matrix::Matrix,
    arp: arpeggiator::Arpeggiator,
    mod_lfo: mod_lfo::ModLfo,
}

impl Default for SubtractiveSynth {
    fn default() -> Self {
        Self::new()
    }
}

impl SubtractiveSynth {
    pub fn new() -> Self {
        let mut voices = [Voice::new(1); VOICES];
        for (i, v) in voices.iter_mut().enumerate() {
            *v = Voice::new(0x1000 + i as u32 * 31);
        }
        let mut s = Self {
            p: Params::new(&SYNTH_PARAMS),
            sr: 48_000.0,
            ch: 0,
            voices,
            events: EventQueue::new(),
            amp_rates: AdsrRates::default(),
            filt_rates: AdsrRates::default(),
            glide_coef: 0.0,
            last_freq: None,
            counter: 0,
            level: Smoother::new(0.5),
            cutoff: Smoother::new(2000.0),
            noise_level: Smoother::new(0.0),
            sub_level: Smoother::new(0.0),
            saw_voices: 0,
            saw_gain: 1.0,
            sustain: false,
            bend: 1.0,
            expression: Default::default(),
            matrix: mod_matrix::Matrix::default(),
            arp: arpeggiator::Arpeggiator::new(),
            mod_lfo: mod_lfo::ModLfo::new(),
        };
        s.update();
        s
    }

    fn update(&mut self) {
        let sr = self.sr;
        let v = |i| self.p.v(i);
        self.amp_rates = AdsrRates::new(v(9), v(10), v(11) / 100.0, v(12), sr);
        self.filt_rates = AdsrRates::new(v(13), v(14), v(15) / 100.0, v(16), sr);
        let glide = v(17);
        self.glide_coef = if glide < 0.5 { 0.0 } else { crate::util::time_coef(glide / 3.0, sr) };
        self.level.set(db_to_gain(v(19)));
        self.cutoff.set(v(5));
        self.noise_level.set(v(NOISE_LEVEL) * 0.01);
        self.sub_level.set(v(SUB_LEVEL) * 0.01);
        self.saw_voices = if wave(self.p.choice(0)) == Waveform::Saw { self.p.choice(SAW_STACK) * 2 } else { 0 };
        self.saw_gain = ((1 + self.saw_voices) as f32).sqrt().recip();
        self.matrix.update(&self.p, MOD_FIRST);
        let division = (self.p.choice(LFO_MODE) == 1).then(|| self.p.choice(LFO_DIVISION));
        self.mod_lfo.configure(v(LFO_RATE), division, self.p.choice(LFO_RESTART_MODE) == 1, v(LFO_PHASE), sr);
        if self.arp.configure(self.p.on(ARP_ENABLE), self.p.choice(ARP_ORDER), self.p.choice(ARP_DIVISION), v(ARP_GATE), sr) {
            self.release_channel(0);
        }
    }

    fn start_note(&mut self, channel: u8, note: u8, vel: u8) {
        if vel == 0 {
            self.stop_note(channel, note);
            return;
        }
        self.counter += 1;
        let freq = note_hz(f32::from(note.min(127)));
        // Reuse a voice already playing this note, else a free one, else steal.
        let idx = self
            .voices
            .iter()
            .position(|v| v.active() && v.channel == channel && v.note == note)
            .or_else(|| self.voices.iter().position(|v| !v.active()))
            .or_else(|| {
                self.voices
                    .iter()
                    .enumerate()
                    .min_by(|(_, a), (_, b)| {
                        let ka = (a.held, a.amp.level);
                        let kb = (b.held, b.amp.level);
                        ka.partial_cmp(&kb).unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .map(|(i, _)| i)
            })
            .unwrap_or(0);
        let sens = self.p.v(18) / 100.0;
        let glide = self.glide_coef > 0.0;
        let start = if glide { self.last_freq.unwrap_or(freq) } else { freq };
        let counter = self.counter;
        if let Some(v) = self.voices.get_mut(idx) {
            let was_active = v.active();
            v.note = note;
            v.channel = channel;
            v.velocity = f32::from(vel.min(127)) / 127.0;
            v.vel = (1.0 - sens) + sens * f32::from(vel.min(127)) / 127.0;
            v.target = freq;
            v.freq = if was_active && glide { v.freq } else { start };
            if !was_active {
                v.osc1.reset();
                for (oscillator, phase) in v.saw_stack.iter_mut().zip(SAW_PHASES) {
                    oscillator.phase = phase;
                }
                v.osc2.phase = 0.37;
                v.sub.reset();
                v.svf = Svf::default();
            }
            v.mod_lfo.reset();
            v.amp.gate_on();
            v.filt.gate_on();
            v.age = counter;
            v.held = true;
            v.sustained = false;
        }
        self.last_freq = Some(freq);
    }

    fn stop_note(&mut self, channel: u8, note: u8) {
        let sustain = self.sustaining(channel);
        for v in self.voices.iter_mut().filter(|v| v.held && v.channel == channel && v.note == note) {
            v.held = false;
            if sustain {
                v.sustained = true;
            } else {
                v.amp.gate_off();
                v.filt.gate_off();
            }
        }
    }

    fn receive_note(&mut self, channel: u8, note: u8, velocity: u8) {
        if self.arp.enabled {
            self.arp.receive(channel, note.min(127), velocity.min(127));
        } else if velocity == 0 {
            self.stop_note(channel, note);
        } else {
            self.start_note(channel, note, velocity);
        }
    }

    fn release_channel(&mut self, channel: u8) {
        self.arp.release_channel(channel);
        for voice in self.voices.iter_mut().filter(|voice| channel == 0 || voice.channel == channel) {
            voice.held = false;
            voice.sustained = false;
            voice.amp.gate_off();
            voice.filt.gate_off();
        }
    }

    fn play_arpeggio(&mut self) {
        let step = self.arp.advance();
        if let Some(key) = step.off {
            for voice in self.voices.iter_mut().filter(|voice| voice.held && voice.channel == key.channel && voice.note == key.note) {
                // The generated gate is independent of the player’s sustain pedal.
                voice.held = false;
                voice.amp.gate_off();
                voice.filt.gate_off();
            }
        }
        if let Some(key) = step.on {
            self.start_note(key.channel, key.note, key.velocity);
        }
    }

    fn sustaining(&self, channel: u8) -> bool {
        self.sustain || self.expression[0].sustain || self.expression[usize::from(channel)].sustain
    }

    fn release_sustained(&mut self) {
        let global = self.sustain || self.expression[0].sustain;
        for v in self.voices.iter_mut().filter(|v| v.sustained) {
            if !global && !self.expression[usize::from(v.channel)].sustain {
                v.sustained = false;
                v.amp.gate_off();
                v.filt.gate_off();
            }
        }
    }

    fn set_sustain(&mut self, on: bool) {
        self.sustain = on;
        if !on {
            self.release_sustained();
        }
    }

    fn apply_expression(&mut self, [status, d1, d2]: [u8; 3]) {
        let channel = status & 0x0F;
        let expression = &mut self.expression[usize::from(channel)];
        match (status & 0xF0, d1) {
            (0x80, _) => self.receive_note(channel, d1, 0),
            (0x90, _) => self.receive_note(channel, d1, d2),
            (0xB0, 64) => {
                expression.sustain = d2 >= 64;
                self.release_sustained();
            }
            (0xB0, 74) => expression.timbre = 2f32.powf((f32::from(d2) - 64.0) / 32.0),
            (0xB0, 120 | 123) => self.release_channel(channel),
            (0xB0, 121) => {
                *expression = Expression::default();
                self.release_sustained();
            }
            (0xD0, _) => expression.pressure = 0.5 + f32::from(d1) / 254.0,
            (0xE0, _) => {
                let bend = (i32::from(d2) << 7 | i32::from(d1)) - 8192;
                let range = if channel == 0 { BEND_RANGE } else { 48.0 };
                expression.bend = 2f32.powf(bend as f32 / 8192.0 * range / 12.0);
            }
            _ => {}
        }
    }

    fn apply(&mut self, kind: EventKind) {
        match kind {
            EventKind::On(n, v) => self.receive_note(0, n, v),
            EventKind::DrumHit(..) => {}
            EventKind::Off(n) => self.receive_note(0, n, 0),
            EventKind::AllOff => self.release_channel(0),
            EventKind::Sustain(on) => self.set_sustain(on),
            EventKind::Bend(ratio) => self.bend = ratio,
            EventKind::Expression(message) => self.apply_expression(message),
            EventKind::ResetControllers => {
                self.set_sustain(false);
                self.bend = 1.0;
            }
        }
    }

    #[inline]
    fn render_sample(&mut self, filter_type: FilterType) -> f32 {
        let sr = self.sr;
        let w1 = wave(self.p.choice(0));
        let w2 = wave(self.p.choice(1));
        let ratio2 = 2f32.powf((self.p.v(2) + self.p.v(3) / 100.0) / 12.0);
        let mix = self.p.v(4) / 100.0;
        let k = 2.0 - 1.95 * (self.p.v(6) / 100.0);
        let env_oct = self.p.v(7) / 100.0 * 6.0;
        let cutoff = self.cutoff.next();
        let noise_level = self.noise_level.next();
        let sub_level = self.sub_level.next();
        let nyq = sr * 0.45;
        let master = self.expression[0];
        let audible = self.matrix.uses_lfo();
        let free_lfo = self.mod_lfo.free_sample(audible);
        let mut out = 0.0;
        for v in &mut self.voices {
            if !v.active() {
                continue;
            }
            if self.glide_coef > 0.0 {
                v.freq = v.target + (v.freq - v.target) * self.glide_coef;
            } else {
                v.freq = v.target;
            }
            let a = v.amp.next(&self.amp_rates);
            let fe = v.filt.next(&self.filt_rates);
            let member = if v.channel == 0 { Expression::default() } else { self.expression[usize::from(v.channel)] };
            let lfo = self.mod_lfo.voice_sample(&mut v.mod_lfo, free_lfo, audible);
            let [pitch, filter, oscillator_mix, amplitude] = self.matrix.amounts(a, fe, lfo, v.velocity);
            let bend = self.bend * master.bend * member.bend;
            // Full-scale modulation is one octave of pitch or four octaves of cutoff.
            let bend = if pitch == 0.0 { bend } else { bend * 2.0f32.powf(pitch.clamp(-4.0, 4.0)) };
            let increment = v.freq * bend / sr;
            let mut s1 = v.osc1.next(w1, increment);
            if self.saw_voices != 0 {
                for (oscillator, detune) in v.saw_stack.iter_mut().zip(SAW_DETUNE).take(self.saw_voices) {
                    s1 += oscillator.next(Waveform::Saw, increment * detune);
                }
                s1 *= self.saw_gain;
            }
            let s2 = v.osc2.next(w2, v.freq * bend * ratio2 / sr);
            let mix = (mix + oscillator_mix).clamp(0.0, 1.0);
            let mut raw = s1 * (1.0 - mix) + s2 * mix;
            if noise_level > 0.0 {
                raw += v.noise.bipolar() * noise_level;
            }
            if sub_level > 0.0 {
                raw += v.sub.next(Waveform::Sine, v.freq * bend * 0.5 / sr) * sub_level;
            }
            let fc = (cutoff * master.timbre * member.timbre * 2f32.powf(env_oct * fe + 4.0 * filter)).clamp(20.0, nyq);
            let g = (std::f32::consts::PI * fc / sr).tan();
            let y = v.svf.process(raw, g, k, filter_type);
            out += y * a * v.vel * master.pressure * member.pressure * (1.0 + amplitude).max(0.0);
        }
        out * 0.3
    }
}

impl Plugin for SubtractiveSynth {
    param_plumbing!(SYNTH_INFO);

    fn prepare(&mut self, sample_rate: f32, _max_block: usize, channels: usize) {
        self.sr = sane_sr(sample_rate);
        self.ch = sane_channels(channels);
        self.level.set_time(20.0, self.sr);
        self.cutoff.set_time(20.0, self.sr);
        self.noise_level.set_time(20.0, self.sr);
        self.sub_level.set_time(20.0, self.sr);
        self.update();
        self.reset();
    }

    fn reset(&mut self) {
        for (i, v) in self.voices.iter_mut().enumerate() {
            *v = Voice::new(0x1000 + i as u32 * 31);
        }
        self.events.clear();
        self.last_freq = None;
        self.level.snap();
        self.cutoff.snap();
        self.noise_level.snap();
        self.sub_level.snap();
        self.sustain = false;
        self.bend = 1.0;
        self.expression = Default::default();
        self.mod_lfo.reset();
        self.arp.reset();
    }

    fn set_transport(&mut self, transport: &Transport) {
        self.mod_lfo.transport(transport, self.sr);
        if self.arp.enabled {
            self.arp.transport(transport, self.sr);
        }
    }

    fn process(&mut self, io: &mut [Vec<f32>], frames: usize) {
        let ch = self.ch.min(io.len());
        let frames = frames_in(io, frames, ch);
        let mut evs = [Event { offset: 0, kind: EventKind::AllOff }; MAX_EVENTS];
        let count = {
            let sorted = self.events.sorted();
            for (d, s) in evs.iter_mut().zip(sorted) {
                *d = *s;
            }
            sorted.len().min(MAX_EVENTS)
        };
        self.events.clear();
        let mut next = 0;
        let filter_type = FilterType::from_choice(self.p.choice(FILTER_TYPE));
        for n in 0..frames {
            while let Some(e) = evs.get(next).filter(|_| next < count) {
                if e.offset > n && n + 1 < frames {
                    break;
                }
                let kind = e.kind;
                self.apply(kind);
                next += 1;
            }
            if self.arp.enabled {
                self.play_arpeggio();
            }
            let y = self.render_sample(filter_type) * self.level.next();
            for b in io.iter_mut().take(ch) {
                if let Some(x) = b.get_mut(n) {
                    *x = y;
                }
            }
        }
        // Events for an empty block take effect immediately.
        for e in evs.iter().take(count).skip(next) {
            self.apply(e.kind);
        }
    }

    fn tail_samples(&self) -> usize {
        ms_to_samples(self.p.v(12), self.sr) as usize
    }

    fn note_on(&mut self, offset: usize, note: u8, velocity: u8) {
        self.events.push(offset, EventKind::On(note, velocity));
    }

    fn note_off(&mut self, offset: usize, note: u8) {
        self.events.push(offset, EventKind::Off(note));
    }

    fn midi(&mut self, offset: usize, msg: [u8; 3]) {
        let [status, d1, d2] = msg;
        let kind = match (status & 0xF0, d1) {
            (0xB0, 64) => EventKind::Sustain(d2 >= 64),
            (0xB0, 120 | 123) => EventKind::AllOff,
            (0xB0, 121) => EventKind::ResetControllers,
            (0xE0, _) => {
                let v = (i32::from(d2 & 0x7F) << 7 | i32::from(d1 & 0x7F)) - 8192;
                EventKind::Bend(2f32.powf(v as f32 / 8192.0 * BEND_RANGE / 12.0))
            }
            _ => return,
        };
        self.events.push(offset, kind);
    }

    fn supports_mpe(&self) -> bool {
        true
    }

    fn mpe_midi(&mut self, offset: usize, [status, d1, d2]: [u8; 3]) {
        self.events.push(offset, EventKind::Expression([status, d1 & 0x7F, d2 & 0x7F]));
    }

    fn all_notes_off(&mut self) {
        self.events.push(0, EventKind::AllOff);
    }
}

#[cfg(test)]
mod queue_tests {
    use super::*;

    #[test]
    fn a_full_event_queue_still_takes_releases() {
        let mut q = EventQueue::new();
        for _ in 0..MAX_EVENTS {
            q.push(7, EventKind::Bend(1.0));
        }
        // Not a release: dropped. Releases: each takes the place of a queued bend.
        q.push(9, EventKind::On(60, 100));
        q.push(11, EventKind::Off(60));
        q.push(12, EventKind::Sustain(false));
        q.push(13, EventKind::AllOff);
        assert_eq!(q.ev.len(), MAX_EVENTS, "never grows on the audio thread");
        assert!(!q.ev.iter().any(|e| matches!(e.kind, EventKind::On(..))));
        let kept: Vec<usize> = q.ev.iter().filter(|e| !matches!(e.kind, EventKind::Bend(_))).map(|e| e.offset).collect();
        assert_eq!(kept.len(), 3);
        assert!([11, 12, 13].iter().all(|o| kept.contains(o)), "{kept:?}");
        // Nothing but releases queued: the new one is covered by an All Notes Off.
        let mut q = EventQueue::new();
        for n in 0..MAX_EVENTS {
            q.push(0, EventKind::Off((n % 100) as u8));
        }
        q.push(0, EventKind::Off(120));
        assert!(matches!(q.ev.last().map(|e| e.kind), Some(EventKind::AllOff)));
    }

    #[test]
    fn a_note_off_behind_a_flood_of_controllers_still_ends_the_note() {
        let mut synth = crate::create("subtractive_synth").unwrap();
        synth.prepare(48_000.0, 512, 2);
        let mut io = vec![vec![0.0f32; 512]; 2];
        synth.note_on(0, 60, 100);
        synth.process(&mut io, 512);
        assert!(io[0].iter().any(|x| x.abs() > 0.01));
        for _ in 0..MAX_EVENTS + 100 {
            synth.midi(0, [0xE0, 0, 64]);
        }
        synth.note_off(0, 60);
        for _ in 0..200 {
            io.iter_mut().for_each(|c| c.fill(0.0));
            synth.process(&mut io, 512);
        }
        assert!(io[0].iter().all(|x| x.abs() < 1e-4), "the voice was left on");
    }
}
