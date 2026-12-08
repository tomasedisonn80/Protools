//! Realtime playback through the system audio device (cpal: CoreAudio, WASAPI, ALSA/Pulse/
//! PipeWire via ALSA, JACK, WebAudio).
//!
//! The UI thread owns a [`Player`]; the audio callback owns the [`MixEngine`] and a snapshot of
//! the session (`Arc<Session>`) that the UI swaps whenever the document changes. Commands go to
//! the callback through a channel; position and meters come back through atomics and a
//! `try_lock`ed snapshot, so the callback never blocks. When no device is available the player
//! falls back to a silent clock thread so the transport, meters and automation still run.
//!
//! Surround: the device is opened with as many output channels as it offers, up to the width of
//! the session's main format. Main channels (SMPTE/WAV order) go to device channels in order; when
//! the device has fewer channels than the main mix, surround is folded down to stereo (ITU-R
//! BS.775). A mono device receives the average of the stereo channels, before output clipping.
//!
//! Plugins and threads: hosted third-party plugins (CLAP/VST3) are created, given their stored
//! state and prepared on the thread that calls [`Player::update_session`] (the UI thread), and
//! travel to the audio thread together with the session snapshot that needs them; the mix
//! engine adopts them (see `soundcraft_mix`'s crate docs). Instances the engine retires, and the
//! session snapshots the callback replaces, come back on return channels and are dropped on the UI
//! thread ([`Player::idle`]). Plugin editors are driven, and plugin states for saving read
//! ([`Player::capture_states`]), on the UI thread
//! through handles taken from each instance before it leaves ([`Player::open_editor`]).
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

/// Whether playback goes round `range` as a loop: a range of 64 frames or less is too short,
/// and is played once.
pub fn loops(range: Range) -> bool {
    range.len() > 64
}

mod auxiliary;
pub mod beat_clock;
pub use auxiliary::{AUX_FIRST, AUX_WIDTH};
pub mod devices;
mod external_monitor;
pub mod linear_timecode_input;
pub mod midi;
mod midi_output;
mod program_output;
pub mod sample_clock_device;
pub use midi_output::{MachineControlPacket, SurfaceOutput};
mod linear_timecode;
pub mod record;
pub mod timecode_output;

pub use devices::AudioConfig;

use soundcraft_dsp::{Plugin, PluginEditor, PluginStateReader};
use soundcraft_mix::{MAX_CHANNELS, MixEngine, PreparedInstance, StripMeter, itu_stereo_fold, main_channels};
use soundcraft_model::audio_pull::AudioPull;
use soundcraft_model::{BusId, Session, SourceId, TrackId};
use soundcraft_time::{Range, Samples};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};

const BLOCK: usize = 512;
/// Upper bound on independently punched tracks in a single callback.
pub const MAX_TRACK_PUNCHES: usize = 32;

/// Room for replaced snapshots on their way back; `update_session` empties it before each send.
const OLD_SESSIONS: usize = 16;

pub use callback::AudioHealth;
/// The realtime audio thread marker lives in the mix engine, which renders every strip on the
/// marked thread itself; the cpal callbacks here set it.
pub use soundcraft_mix::{mark_audio_thread, on_audio_thread};

mod audition;
mod binaural;
mod callback;
mod loudness;
pub use loudness::{LoudnessHistory, LoudnessPoint, LoudnessReading};
mod file_preview;
mod scrub;
mod stream;

use callback::{AudioState, Fault, Side, take_meter_snapshot};
#[cfg(test)]
use callback::{STALL, copy_meter_snapshot};
#[cfg(not(target_arch = "wasm32"))]
use callback::{guarded_block, stalled};
#[cfg(test)]
use stream::pick_output_config;
use stream::{Opened, build_output, first_started, open_device, running_buffer, start_stream};

/// Meter values for the UI: the highest peak (and gain reduction) of every block rendered since
/// the UI last took them with [`Player::take_meters`]. The audio thread renders blocks faster than
/// the UI draws (about 94 blocks a second at 512 frames and 48 kHz against 20-60 polls), so
/// keeping only the latest block would miss most transients.
#[derive(Debug, Clone, Default)]
pub struct MeterSnapshot {
    pub tracks: HashMap<TrackId, StripMeter>,
    pub main: StripMeter,
    pub busses: HashMap<BusId, StripMeter>,
    /// Raw hardware input peaks in device channel order.
    pub inputs: Vec<f32>,
    /// Total compensated output delay of the latest render or stopped-path report.
    pub output_delay_samples: Option<usize>,
    /// Something was written since the UI last took the values.
    fresh: bool,
}

impl MeterSnapshot {
    /// Fold one rendered block's meters in (max). Allocation-free once the tracks are known.
    fn accumulate(&mut self, main: &StripMeter, tracks: &HashMap<TrackId, StripMeter>) {
        self.main.accumulate(main);
        for (k, v) in tracks {
            match self.tracks.get_mut(k) {
                Some(d) => d.accumulate(v),
                None => {
                    self.tracks.insert(*k, v.clone());
                }
            }
        }
        self.fresh = true;
    }

    fn accumulate_busses(&mut self, busses: &HashMap<BusId, StripMeter>) {
        self.busses.retain(|id, _| busses.contains_key(id));
        for (id, meter) in busses {
            self.busses.entry(*id).or_default().accumulate(meter);
        }
    }

    fn accumulate_inputs(&mut self, inputs: &[f32]) {
        self.inputs.resize(inputs.len(), 0.0);
        for (peak, &sample) in self.inputs.iter_mut().zip(inputs) {
            *peak = peak.max(sample);
        }
    }

    /// Start a new accumulation period, keeping every entry and its storage.
    fn reset_levels(&mut self) {
        self.main.reset_levels();
        self.tracks.values_mut().for_each(StripMeter::reset_levels);
        self.busses.values_mut().for_each(StripMeter::reset_levels);
        self.inputs.fill(0.0);
        self.fresh = false;
    }

    /// Nothing is playing or monitored: every meter reads silence. Levels are zeroed in place,
    /// so starting again does not allocate the tracks' entries anew.
    fn silence(&mut self) {
        self.reset_levels();
        self.fresh = true;
    }

    /// Zero every level, keeping the entries and their storage: for a reader whose readings went
    /// stale because no block has arrived for a while (the device stopped calling back).
    pub fn clear_levels(&mut self) {
        self.reset_levels();
    }

    /// Drop the entries of deleted tracks.
    fn forget(&mut self, gone: &[TrackId]) {
        for id in gone {
            self.tracks.remove(id);
        }
    }
}

/// Plugin states read from the live instances: `(track, slot or INSTRUMENT_SLOT, state)`.
pub type PluginStates = Vec<(TrackId, usize, Vec<u8>)>;

/// A parameter edit made in a plugin's own editor: `(track, slot, param id, value)`.
pub type EditorEdit = (TrackId, usize, String, f32);

enum Cmd {
    /// A new snapshot plus the third-party instances it needs (created on the UI thread).
    Session(
        Arc<Session>,
        Vec<PreparedInstance>,
        program_output::Timeline,
        Option<external_monitor::Route>,
        Option<soundcraft_mix::tracking_dsp::Prepared>,
    ),
    /// Where the callback sends the snapshots it replaces (freeing one takes thousands of frees).
    OldSessions(SyncSender<Arc<Session>>),
    ScrubOutput(Arc<scrub::ScrubOutput>),
    Input(Option<Arc<record::InputRing>>),
    RoutedCapture(Option<record::RoutedCapture>),
    TrackPunch(TrackId, Option<record::RoutedCapture>),
    Midi(Arc<midi::MidiFeed>),
    NoteAudition(Option<soundcraft_mix::AuditionEvent>),
    /// Recording on or off. Switching it off carries the number of the pass that ends
    /// (`MidiFeed::end_pass`; 0: nobody waits for it), which the callback acknowledges.
    Recording(bool, u64),
    Play {
        from: Samples,
        end: Option<Samples>,
        looped: Option<Range>,
    },
    PlayLocal(PlaySpan, AudioPull, u32),
    PlayWithMonitorFade(PlaySpan, u32),
    PlayOnMidi(PlaySpan),
    Stop,
    Audition(Option<(SourceId, usize)>),
    Locate(Samples),
    /// Tracks the latest session no longer has (worked out on the UI thread): their meters go.
    Forget(Vec<TrackId>),
}

#[cfg(test)]
impl Cmd {
    fn fixture_session(session: Arc<Session>, instances: Vec<PreparedInstance>) -> Self {
        Self::Session(session, instances, program_output::Timeline::default(), None, None)
    }
}

#[derive(Clone, Copy)]
struct PlaySpan {
    from: Samples,
    end: Option<Samples>,
    looped: Option<Range>,
}

struct Shared {
    position: AtomicI64,
    /// Nominal picture position during a pulled pass. The sentinel means the usual playhead.
    picture_position: AtomicI64,
    playing: AtomicBool,
    waiting_for_midi_note: AtomicBool,
    mute_armed_while_stopped: AtomicBool,
    noise_burst_protection: AtomicBool,
    headphone_profile: Mutex<soundcraft_model::renderer_monitor::HeadphoneProfile>,
    /// Inclusive-exclusive punch span in samples; `start` is `i64::MIN` when there is none.
    record_punch_start: AtomicI64,
    record_punch_end: AtomicI64,
    /// Speed × 1000.
    speed: AtomicU32,
    meters: Mutex<MeterSnapshot>,
    offline_preview: scrub::OfflineAudition,
    loudness: Mutex<loudness::Published>,
    loudness_reset: std::sync::atomic::AtomicU64,
    beat_clock: Arc<midi_output::Output>,
    beat_clock_extra: [Arc<midi_output::Output>; 3],
    timecode_output: Arc<midi_output::Output>,
    clip_midi_blocks: AtomicU32,
    file_preview: file_preview::FilePreview,
}

impl Shared {
    fn clock_outputs(&self) -> [&Arc<midi_output::Output>; 4] {
        [&self.beat_clock, &self.beat_clock_extra[0], &self.beat_clock_extra[1], &self.beat_clock_extra[2]]
    }
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            position: AtomicI64::new(0),
            picture_position: AtomicI64::new(i64::MIN),
            playing: AtomicBool::new(false),
            waiting_for_midi_note: AtomicBool::new(false),
            mute_armed_while_stopped: AtomicBool::new(false),
            noise_burst_protection: AtomicBool::new(false),
            headphone_profile: Mutex::default(),
            record_punch_start: AtomicI64::new(i64::MIN),
            record_punch_end: AtomicI64::new(i64::MIN),
            speed: AtomicU32::new(1000),
            meters: Mutex::new(MeterSnapshot::default()),
            offline_preview: scrub::OfflineAudition::default(),
            loudness: Mutex::default(),
            loudness_reset: std::sync::atomic::AtomicU64::new(0),
            beat_clock: Default::default(),
            beat_clock_extra: Default::default(),
            timecode_output: Default::default(),
            clip_midi_blocks: AtomicU32::new(0),
            file_preview: file_preview::FilePreview::default(),
        }
    }
}

/// What stopped the audio output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputTrouble {
    /// A block panicked; the output stays silent.
    Bug,
    /// The device went away, or the stream was invalidated and must be rebuilt.
    Gone,
    /// The device stopped asking for audio while playing.
    Stalled,
}

/// The transport and audio device.
pub struct Player {
    shared: Arc<Shared>,
    fault: Arc<Fault>,
    /// The block count last seen while playing, and since when.
    #[cfg(not(target_arch = "wasm32"))]
    watch: Mutex<Option<(u64, std::time::Instant)>>,
    tx: Sender<Cmd>,
    side: Mutex<Side>,
    scrub: Arc<scrub::ScrubOutput>,
    #[cfg(not(target_arch = "wasm32"))]
    _stream: Option<cpal::Stream>,
    #[cfg(target_arch = "wasm32")]
    _stream: Option<cpal::Stream>,
    aux_output: auxiliary::Optional,
    pub device_name: String,
    pub device_rate: u32,
    /// Output channels the device was opened with (0 for the silent clock).
    pub device_channels: u16,
    /// The device buffer in frames when one was chosen (`None`: the device default).
    pub device_buffer: Option<u32>,
    /// The buffer range the output device's driver reports, when it reports one.
    pub device_buffer_range: Option<(u32, u32)>,
    /// The buffer the open output stream reports it runs at (`None` when it reports none).
    pub device_buffer_running: Option<u32>,
    /// True when no audio device could be opened (silent clock).
    pub silent: bool,
}

/// Physical stream width needed for the session's declared output paths.
pub fn required_output_channels(session: &Session) -> u16 {
    let main = u16::try_from(main_channels(session)).unwrap_or(2).max(soundcraft_model::hardware_insert::device_widths(session).1);
    session
        .outputs
        .iter()
        .fold(main, |width, output| width.max(output.first_channel.saturating_add(output.format.channels().clamp(1, MAX_CHANNELS) as u16)))
}

impl Player {
    /// A native test player whose callback is advanced by the caller without a sound device.
    #[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
    #[doc(hidden)]
    pub fn callback_fixture(session: Arc<Session>) -> (Self, impl FnMut(&mut [f32])) {
        Self::callback_fixture_with_channels(session, 2)
    }

    /// A manually stepped native callback using the given physical channel count.
    #[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
    #[doc(hidden)]
    pub fn callback_fixture_with_channels(session: Arc<Session>, channels: u16) -> (Self, impl FnMut(&mut [f32])) {
        let channels = channels.max(1);
        let rate = session.sample_rate.hz();
        let shared = Arc::new(Shared::default());
        let (tx, rx) = channel();
        let (garbage_tx, garbage_rx) = channel();
        let mut state = AudioState::new(rx, Arc::clone(&shared), session, f64::from(rate), garbage_tx);
        let player = Player {
            shared,
            fault: Arc::default(),
            watch: Mutex::new(None),
            tx,
            side: Mutex::new(Side::new(rate as f32, garbage_rx)),
            scrub: Arc::default(),
            _stream: None,
            aux_output: None,
            device_name: "Fixture output".into(),
            device_rate: rate,
            device_channels: channels,
            device_buffer: None,
            device_buffer_range: None,
            device_buffer_running: None,
            silent: false,
        };
        let _ = player.tx.send(Cmd::ScrubOutput(Arc::clone(&player.scrub)));
        (player, move |output| state.fill(output, usize::from(channels)))
    }

    /// Open the default output device. Never fails: without a device it runs a silent clock.
    pub fn new(session: Arc<Session>) -> Player {
        Player::with_config(session, &AudioConfig::default())
    }

    /// Open the output device `cfg` chooses (system, device, rate, buffer size), falling back to the
    /// defaults for whatever is unavailable. Never fails: without a device it runs a silent clock.
    pub fn with_config(session: Arc<Session>, cfg: &AudioConfig) -> Player {
        let p = Player::open(Arc::clone(&session), cfg);
        p.side().return_old_sessions(&p.tx);
        let _ = p.tx.send(Cmd::ScrubOutput(Arc::clone(&p.scrub)));
        // Hand over the plugins prepared for the initial session.
        p.update_session(session);
        p
    }

    /// What stopped the audio output, once: a bug in the engine, or the device went away or
    /// stopped asking for audio while playing.
    pub fn trouble(&self) -> Option<OutputTrouble> {
        #[cfg(not(target_arch = "wasm32"))]
        // A manually stepped callback fixture has no device driving its heartbeat.
        let stalled = self._stream.is_some() && {
            let playing = self.shared.playing.load(Ordering::Relaxed) && !self.silent;
            stalled(&mut self.watch.lock().unwrap_or_else(PoisonError::into_inner), self.fault.beats.load(Ordering::Relaxed), playing)
        };
        #[cfg(target_arch = "wasm32")]
        let stalled = false;
        self.fault.trouble(stalled)
    }

    /// How the realtime path has kept up since the output opened or the last
    /// [`Player::take_health`]: callbacks, device-reported underruns, late callbacks and the
    /// worst callback load.
    pub fn health(&self) -> AudioHealth {
        self.fault.health()
    }

    /// [`Player::health`] so far, then count afresh (a stress run measures from a take). No
    /// event is lost between the reading and the restart.
    pub fn take_health(&self) -> AudioHealth {
        self.fault.take_health()
    }

    fn side(&self) -> std::sync::MutexGuard<'_, Side> {
        self.side.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Open the output device for `session`, trying the requested buffer size before the device default, then build
    /// the shared player state. If no configuration starts or the device cannot open, fall back to a silent clock at
    /// the session rate.
    fn open(session: Arc<Session>, cfg: &AudioConfig) -> Player {
        let shared = Arc::new(Shared::default());
        let want = session.sample_rate.hz();
        let want_ch = u16::try_from(main_channels(&session)).unwrap_or(2);
        let reserved = soundcraft_model::io_paths::auxiliary_endpoint(&session.edit, true).is_some();
        let output_width = auxiliary::first_primary_width(&session, cfg.aux_output.is_some() || reserved, required_output_channels(&session));
        let side_rate = session.sample_rate.as_f64() as f32;
        let new_side = |garbage: Receiver<Vec<Box<dyn Plugin>>>| {
            let mut side = Side::new(side_rate, garbage);
            side.gone_tracks(&session);
            Mutex::new(side)
        };
        match open_device(want, want_ch, output_width, cfg) {
            Ok((device, config, format, name, buffer_range)) => {
                // The chosen buffer size first; if the device refuses it, its default.
                let mut attempts = vec![config];
                if config.buffer_size != cpal::BufferSize::Default {
                    attempts.push(cpal::StreamConfig { buffer_size: cpal::BufferSize::Default, ..config });
                }
                let opened = first_started(
                    attempts,
                    |config: &cpal::StreamConfig| -> Result<Opened, cpal::Error> {
                        let rate = config.sample_rate;
                        let channels = usize::from(config.channels);
                        let (tx, rx) = channel();
                        let (gtx, grx) = channel();
                        let state = AudioState::new(rx, Arc::clone(&shared), Arc::clone(&session), f64::from(rate), gtx);
                        let fault = Arc::new(Fault::default());
                        let aux_output = auxiliary::open(cfg, rate, &name, channels, true);
                        let aux_queue = aux_output
                            .as_ref()
                            .and_then(|endpoint| endpoint.as_ref().ok())
                            .map(|endpoint| (endpoint.queue.clone(), endpoint.name.clone()));
                        let stream = match format {
                            cpal::SampleFormat::I32 => build_output::<i32>(&device, *config, state, channels, &fault, &shared, aux_queue),
                            cpal::SampleFormat::I16 => build_output::<i16>(&device, *config, state, channels, &fault, &shared, aux_queue),
                            _ => build_output::<f32>(&device, *config, state, channels, &fault, &shared, aux_queue),
                        }?;
                        Ok(Opened { stream, tx, grx, fault, aux_output })
                    },
                    |opened| start_stream(&opened.stream),
                );
                match opened {
                    Some((config, Opened { stream, tx, grx, fault, aux_output })) => {
                        let rate = config.sample_rate;
                        let channels = usize::from(config.channels);
                        let buffer = match config.buffer_size {
                            cpal::BufferSize::Fixed(n) => Some(n),
                            cpal::BufferSize::Default => None,
                        };
                        let running = running_buffer(&stream);
                        log::info!(
                            "audio device: {name} @ {rate} Hz, {channels} ch, {format}, buffer {}{}",
                            buffer.map_or("default".to_string(), |n| n.to_string()),
                            running.map_or(String::new(), |n| format!(" (runs at {n})"))
                        );
                        Player {
                            shared,
                            fault,
                            #[cfg(not(target_arch = "wasm32"))]
                            watch: Mutex::new(None),
                            tx,
                            side: new_side(grx),
                            scrub: Arc::default(),
                            _stream: Some(stream),
                            aux_output,
                            device_name: name,
                            device_rate: rate,
                            device_channels: config.channels,
                            device_buffer: buffer,
                            device_buffer_range: buffer_range,
                            device_buffer_running: running,
                            silent: false,
                        }
                    }
                    None => {
                        log::warn!("no usable audio stream; using a silent clock");
                        let (tx, rx) = channel();
                        let (gtx, grx) = channel();
                        Player::silent_clock(shared, tx, rx, want, new_side(grx), gtx)
                    }
                }
            }
            Err(e) => {
                log::warn!("no audio output: {e}; using a silent clock");
                let (tx, rx) = channel();
                let (gtx, grx) = channel();
                Player::silent_clock_with(shared, tx, rx, Arc::clone(&session), new_side(grx), gtx)
            }
        }
    }

    fn silent_clock(
        shared: Arc<Shared>,
        tx: Sender<Cmd>,
        rx: Receiver<Cmd>,
        rate: u32,
        side: Mutex<Side>,
        gtx: Sender<Vec<Box<dyn Plugin>>>,
    ) -> Player {
        let s = Arc::new(Session::new("Untitled", soundcraft_time::SampleRate::new(rate).unwrap_or_default()));
        Player::silent_clock_with(shared, tx, rx, s, side, gtx)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn silent_clock_with(
        shared: Arc<Shared>,
        tx: Sender<Cmd>,
        rx: Receiver<Cmd>,
        session: Arc<Session>,
        side: Mutex<Side>,
        gtx: Sender<Vec<Box<dyn Plugin>>>,
    ) -> Player {
        let rate = session.sample_rate.hz();
        let mut state = AudioState::new(rx, Arc::clone(&shared), session, f64::from(rate), gtx);
        let fault = Arc::new(Fault::default());
        let failed = Arc::clone(&fault);
        let spawn = std::thread::Builder::new().name("soundcraft-clock".into()).spawn(move || {
            let mut buf = vec![0.0f32; 4096];
            let mut last = std::time::Instant::now();
            loop {
                std::thread::sleep(std::time::Duration::from_millis(10));
                let now = std::time::Instant::now();
                let frames = ((now - last).as_secs_f64() * state.device_rate) as usize;
                last = now;
                let n = (frames * 2).min(buf.len());
                if let Some(b) = buf.get_mut(..n) {
                    let shared = Arc::clone(&state.shared);
                    guarded_block(&failed, &shared, b, |b| state.fill(b, 2));
                }
                if Arc::strong_count(&state.shared) <= 1 {
                    break;
                }
            }
        });
        if let Err(e) = spawn {
            log::warn!("clock thread failed: {e}");
        }
        Player {
            shared,
            fault,
            watch: Mutex::new(None),
            tx,
            side,
            scrub: Arc::default(),
            _stream: None,
            aux_output: None,
            device_name: "No audio device (silent)".into(),
            device_rate: rate,
            device_channels: 0,
            device_buffer: None,
            device_buffer_range: None,
            device_buffer_running: None,
            silent: true,
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn silent_clock_with(
        shared: Arc<Shared>,
        tx: Sender<Cmd>,
        _rx: Receiver<Cmd>,
        session: Arc<Session>,
        side: Mutex<Side>,
        _gtx: Sender<Vec<Box<dyn Plugin>>>,
    ) -> Player {
        Player {
            shared,
            fault: Arc::default(),
            tx,
            side,
            scrub: Arc::default(),
            _stream: None,
            aux_output: None,
            device_name: "No audio device".into(),
            device_rate: session.sample_rate.hz(),
            device_channels: 0,
            device_buffer: None,
            device_buffer_range: None,
            device_buffer_running: None,
            silent: true,
        }
    }

    pub fn auxiliary_output(&self) -> Result<Option<&str>, String> {
        auxiliary::status(&self.aux_output)
    }

    /// The available logical width including an open auxiliary pair.
    pub fn output_route_channels(&self) -> u16 {
        if self.auxiliary_output().ok().flatten().is_some() { AUX_WIDTH } else { self.device_channels }
    }

    /// Sends a new session snapshot to the audio thread, with freshly created (state-restored,
    /// prepared) instances of plugins that require off-thread setup. Call on the UI thread.
    pub fn update_session(&self, s: Arc<Session>) {
        let (instances, gone, programs, monitor, tracking_dsp) = {
            let mut side = self.side();
            let destinations = beat_clock::clock_destinations(&s);
            // An active output owns its queue, worker and transport generation. Reordering
            // the UI list or removing the first destination must not restart another port.
            let slots = beat_clock::output_slots(&side.beat_clock, &destinations);
            for (index, (output, target)) in self.shared.clock_outputs().into_iter().zip(slots).enumerate() {
                if let Err(error) = side.beat_clock[index].set(
                    output,
                    target.map(|target| target.destination.as_str()),
                    target.map_or(0, |target| target.offset),
                    Some(midi_output::Message::single(0xFC)),
                ) {
                    log::warn!("MIDI Beat Clock output {}: {error}", index + 1);
                }
            }
            let output = timecode_output::destination(&s).filter(|_| timecode_output::supported(s.frame_rate));
            if let Err(error) = side.timecode_output.set(&self.shared.timecode_output, output, 0, None) {
                log::warn!("MIDI Timecode output: {error}");
            }
            let programs = side.program_output.prepare(&s);
            let monitor = side.external_monitor.prepare(&soundcraft_model::midi_external_monitor(&s));
            let tracking_dsp = side.prepare_tracking_dsp(&s);
            (side.prepare(&s), side.gone_tracks(&s), programs, monitor, tracking_dsp)
        };
        let _ = self.tx.send(Cmd::Session(s, instances, programs, monitor, tracking_dsp));
        if !gone.is_empty() {
            let _ = self.tx.send(Cmd::Forget(gone));
        }
    }

    /// Install or remove the selected tracking processor adapter. The caller runs on the
    /// control thread and supplies the current project, including any armed tracks.
    pub fn set_tracking_dsp_backend(&self, backend: Option<Box<dyn soundcraft_mix::tracking_dsp::Backend>>, session: Arc<Session>) {
        {
            let mut side = self.side();
            side.tracking_dsp = backend;
            side.tracking_signature = None;
        }
        self.update_session(session);
    }

    /// Whether the selected adapter is available, independent of whether a track is armed.
    pub fn tracking_dsp_available(&self) -> bool {
        self.side().tracking_dsp.as_ref().is_some_and(|backend| backend.available())
    }

    /// Query the selected adapter without constructing or allocating an insert processor.
    pub fn tracking_dsp_supports_insert(&self, session: &Session, track: TrackId, slot: usize, plugin: &str) -> bool {
        let Some(spec) = soundcraft_mix::tracking_dsp::prospective_insert(session, track, slot, plugin) else { return false };
        self.side().tracking_dsp.as_ref().is_some_and(|backend| backend.available() && backend.supports(&spec))
    }

    /// Reads the state of every live third-party plugin, for saving the session.
    pub fn capture_states(&self) -> PluginStates {
        self.side().capture_states()
    }

    /// The plugins that said their state changed since the last call, so the session can keep
    /// changes made only in plugin editors.
    pub fn changed_states(&self) -> Vec<(TrackId, usize)> {
        self.side().changed_states()
    }

    /// Reads the state of the plugins in `slots`.
    pub fn capture_states_of(&self, slots: &[(TrackId, usize)]) -> PluginStates {
        self.side().capture_states_of(slots)
    }

    /// Per-UI-frame housekeeping: drops retired instances and services plugin editors. Returns
    /// the parameter edits made in open editors since the last call.
    pub fn idle(&self) -> Vec<EditorEdit> {
        let mut side = self.side();
        side.collect_garbage();
        let mut out = Vec::new();
        for (&(t, slot), e) in side.editors.iter_mut() {
            for (id, v) in e.idle() {
                out.push((t, slot, id, v));
            }
        }
        out
    }

    /// True when the plugin in this slot has its own editor.
    pub fn has_editor(&self, track: TrackId, slot: usize) -> bool {
        self.side().editors.contains_key(&(track, slot))
    }

    /// Opens the plugin's own editor window. Main thread only.
    pub fn open_editor(&self, track: TrackId, slot: usize) -> Result<(), String> {
        self.side().open_editor((track, slot))
    }

    pub fn close_editor(&self, track: TrackId, slot: usize) {
        if let Some(e) = self.side().editors.get_mut(&(track, slot)) {
            e.close();
        }
    }

    /// Closes every plugin editor window (main thread). Call before replacing the player: its
    /// instances may be dropped on the audio thread, where editor windows cannot be closed.
    pub fn close_editors(&self) {
        for e in self.side().editors.values_mut() {
            e.close();
        }
    }

    pub fn editor_open(&self, track: TrackId, slot: usize) -> bool {
        self.side().editors.get(&(track, slot)).is_some_and(|e| e.is_open())
    }

    pub fn any_editor_open(&self) -> bool {
        self.side().editors.values().any(|e| e.is_open())
    }

    /// Shows a parameter change made elsewhere in the plugin's open editor.
    pub fn editor_set_param(&self, track: TrackId, slot: usize, id: &str, value: f32) {
        if let Some(e) = self.side().editors.get_mut(&(track, slot)) {
            e.set_param(id, value);
        }
    }

    /// The plugin's own text for a parameter value when SoundCraft's format would be wrong for it
    /// (see `PluginEditor::value_text`). Main thread only.
    pub fn editor_value_text(&self, track: TrackId, slot: usize, id: &str, value: f32) -> Option<String> {
        self.side().editors.get_mut(&(track, slot))?.value_text(id, value)
    }

    /// Report a failure to open the first selected MIDI Beat Clock output.
    pub fn midi_beat_clock_error(&self) -> Option<String> {
        self.side().beat_clock.iter().find_map(|device| device.error.clone())
    }

    /// Report a failure to open the selected MIDI Timecode output.
    pub fn midi_timecode_output_error(&self) -> Option<String> {
        self.side().timecode_output.error.clone()
    }

    /// A failure to open the current external MIDI monitor destination.
    pub fn external_midi_monitor_error(&self) -> Option<String> {
        self.side().external_monitor.error()
    }

    /// Attach a virtual receiver through the same registration and callback queue as the native port.
    #[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
    #[doc(hidden)]
    pub fn external_midi_monitor_fixture(&self, destination: &str) -> impl FnMut() -> Vec<Vec<u8>> + use<> {
        let output = self.side().external_monitor.fixture(destination);
        move || {
            std::iter::from_fn(|| output.next())
                .filter(|packet| output.selected() == Some(packet.generation))
                .map(|packet| packet.message.bytes().to_vec())
                .collect()
        }
    }

    /// A failure to open the track's selected MIDI program destination, if any.
    pub fn midi_program_output_error(&self, destination: &str) -> Option<String> {
        self.side().program_output.error(destination)
    }

    /// Register a manually drained destination on the normal callback path in desktop tests.
    #[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
    #[doc(hidden)]
    pub fn program_receiver_fixture(&self, destination: &str) -> impl FnMut() -> Vec<Vec<u8>> + use<> {
        let output = self.side().program_output.fixture(destination);
        move || {
            std::iter::from_fn(|| output.next())
                .filter(|packet| output.selected() == Some(packet.generation) && output.scheduled(packet))
                .map(|packet| packet.message.bytes().to_vec())
                .collect()
        }
    }

    /// Start playback at `from`, stopping at `end`, or looping `looped`.
    pub fn play(&self, from: Samples, end: Option<Samples>, looped: Option<Range>) {
        self.start_play(from, end, looped, None, 0);
    }

    /// Start a local monitoring pass with the session clock override and supplied audio-only pull.
    pub fn play_with_audio_pull(&self, from: Samples, end: Option<Samples>, looped: Option<Range>, pull: AudioPull) {
        self.play_local_with_monitor_fade(from, end, looped, pull, 0);
    }

    /// Start the local clock and optionally ramp up the device monitor output.
    pub fn play_local_with_monitor_fade(&self, from: Samples, end: Option<Samples>, looped: Option<Range>, pull: AudioPull, milliseconds: u32) {
        self.start_play(from, end, looped, Some(pull), milliseconds);
    }

    /// Start playback at its nominal clock rate with a device monitor fade.
    pub fn play_with_monitor_fade(&self, from: Samples, end: Option<Samples>, looped: Option<Range>, milliseconds: u32) {
        self.start_play(from, end, looped, None, milliseconds);
    }

    fn start_play(&self, from: Samples, end: Option<Samples>, looped: Option<Range>, local: Option<AudioPull>, milliseconds: u32) {
        let frames = u32::try_from(u64::from(self.device_rate) * u64::from(milliseconds) / 1_000).unwrap_or(u32::MAX);
        self.stop_scrub();
        self.shared.position.store(from, Ordering::Relaxed);
        let picture_position = if local.is_some_and(|pull| pull != AudioPull::Nominal) { from } else { i64::MIN };
        self.shared.picture_position.store(picture_position, Ordering::Relaxed);
        self.shared.playing.store(true, Ordering::Relaxed);
        let span = PlaySpan { from, end, looped };
        let command = match local {
            Some(pull) => Cmd::PlayLocal(span, pull, frames),
            None if frames > 0 => Cmd::PlayWithMonitorFade(span, frames),
            None => Cmd::Play { from, end, looped },
        };
        let _ = self.tx.send(command);
    }

    /// Arm a stopped MIDI record pass at `from` and start it on the first accepted note.
    pub fn record_on_first_midi_note(&self, feed: &midi::MidiFeed, from: Samples, end: Option<Samples>, looped: Option<Range>) {
        self.stop_scrub();
        self.shared.position.store(from, Ordering::Relaxed);
        self.shared.waiting_for_midi_note.store(true, Ordering::Release);
        feed.begin_pass();
        let _ = self.tx.send(Cmd::PlayOnMidi(PlaySpan { from, end, looped }));
    }

    /// Audition one source channel (zero-based) independently of the session transport.
    pub fn audition_channel(&self, source: SourceId, channel: usize) {
        let _ = self.tx.send(Cmd::Audition(Some((source, channel))));
    }

    /// Stop the current source audition without changing the transport.
    pub fn stop_audition(&self) {
        let _ = self.tx.send(Cmd::Audition(None));
    }

    /// Prepare device-rate stereo for a Workspace preview on a non-realtime thread.
    pub fn prepare_file_preview(audio: &craft_audio::AudioBuffer, device_rate: u32) -> Vec<[f32; 2]> {
        scrub::file_preview_frames(audio, device_rate)
    }

    /// Prepare a complete file for looped audition, rejecting input beyond the device-rate preview budget.
    pub fn prepare_file_preview_loop(audio: &craft_audio::AudioBuffer, device_rate: u32) -> Option<Vec<[f32; 2]>> {
        scrub::file_preview_loop_frames(audio, device_rate)
    }

    /// Play prepared Workspace audio without moving or starting the project transport.
    pub fn play_file_preview(&self, frames: Vec<[f32; 2]>) -> bool {
        self.start_file_preview(frames, None, None)
    }

    /// Repeat the complete prepared file, beginning the first pass at the waveform cue.
    pub fn loop_file_preview(&self, frames: Vec<[f32; 2]>, start: usize) -> bool {
        self.start_file_preview(frames, Some(start), None)
    }

    /// Start a tempo-matched audition from its downbeat at the specified project sample.
    pub fn play_file_preview_on_downbeat(&self, frames: Vec<[f32; 2]>, repeat: bool, downbeat: Samples) -> bool {
        self.start_file_preview(frames, repeat.then_some(0), Some(downbeat.max(0)))
    }

    fn start_file_preview(&self, frames: Vec<[f32; 2]>, loop_start: Option<usize>, downbeat: Option<Samples>) -> bool {
        if self.silent || frames.is_empty() {
            return false;
        }
        self.shared.file_preview.replace(frames, loop_start, downbeat);
        true
    }

    /// Audition on the file-preview bus with a token so this tool cannot stop another tool's audio.
    pub fn play_owned_file_preview(&self, frames: Vec<[f32; 2]>, start: usize) -> Option<u64> {
        if self.silent {
            return None;
        }
        self.shared.file_preview.play_owned(frames, start)
    }

    pub fn owned_file_preview_cursor(&self, owner: u64) -> Option<(usize, bool)> {
        self.shared.file_preview.owned_cursor(owner)
    }

    pub fn stop_owned_file_preview(&self, owner: u64) {
        self.shared.file_preview.clear_owned(owner);
    }

    /// Stop Workspace audio without affecting playback, scrubbing or Clip List audition.
    pub fn stop_file_preview(&self) {
        self.shared.file_preview.clear();
    }

    pub fn file_preview_active(&self) -> bool {
        self.shared.file_preview.active()
    }

    pub fn file_preview_waiting_for_downbeat(&self) -> bool {
        self.shared.file_preview.scheduled_downbeat().is_some()
    }

    /// Monitor an offline render without changing the project transport.
    pub fn play_offline_preview(&self, processed: &craft_audio::AudioBuffer, dry: &craft_audio::AudioBuffer, bypass: bool) -> bool {
        self.play_offline_preview_on(processed, dry, bypass, None)
    }

    /// Audition through the main output, or through a dedicated mono/stereo physical path.
    pub fn play_offline_preview_on(
        &self,
        processed: &craft_audio::AudioBuffer,
        dry: &craft_audio::AudioBuffer,
        bypass: bool,
        audition: Option<(u16, u16)>,
    ) -> bool {
        if self.silent {
            return false;
        }
        let processed = scrub::file_preview_frames(processed, self.device_rate);
        if processed.is_empty() {
            return false;
        }
        let dry = scrub::file_preview_frames(dry, self.device_rate);
        self.shared.offline_preview.replace(processed, dry, bypass, audition.map(|(first, channels)| (usize::from(first), usize::from(channels))));
        true
    }

    pub fn set_offline_preview_bypass(&self, bypass: bool) {
        self.shared.offline_preview.set_bypass(bypass);
    }

    pub fn stop_offline_preview(&self) {
        self.shared.offline_preview.clear();
    }

    pub fn offline_preview_active(&self) -> bool {
        self.shared.offline_preview.active()
    }

    /// Set the independent Workspace level in dB. The device callback applies it to queued audio.
    pub fn set_file_preview_gain_db(&self, db: f32) {
        self.shared.file_preview.set_gain_db(db);
    }

    /// Take left and right post-gain peaks since the last Workspace poll, excluding project audio.
    pub fn take_file_preview_peaks(&self) -> Option<[f32; 2]> {
        self.shared.file_preview.take_peaks()
    }

    /// Feed live input (from a `record::Recorder`) into the mix for input monitoring.
    pub fn set_input(&self, ring: Arc<record::InputRing>) {
        let _ = self.tx.send(Cmd::Input(Some(ring)));
    }

    /// Release the prior document's capture source before applying a new input binding.
    pub fn clear_input(&self) {
        let _ = self.tx.send(Cmd::Input(None));
    }

    /// Prepare a take recorder fed by the completed mix block. The same callback can capture
    /// device channels and internal buses on one clock when both are armed.
    pub fn routed_recorder(&self, sample_rate: u32, inputs: Vec<record::RoutedInput>) -> record::Recorder {
        let (recorder, capture) = record::Recorder::routed(sample_rate, inputs);
        let _ = self.tx.send(Cmd::RoutedCapture(Some(capture)));
        recorder
    }

    pub fn clear_routed_recorder(&self) {
        let _ = self.tx.send(Cmd::RoutedCapture(None));
    }

    /// Prepare a separate, session-clock recorder on one track.
    pub fn track_punch_recorder(&self, track: TrackId, sample_rate: u32, inputs: Vec<record::RoutedInput>) -> record::Recorder {
        let (recorder, capture) = record::Recorder::routed(sample_rate, inputs);
        let _ = self.tx.send(Cmd::TrackPunch(track, Some(capture)));
        recorder
    }

    pub fn clear_track_punch(&self, track: TrackId) {
        let _ = self.tx.send(Cmd::TrackPunch(track, None));
    }

    /// Play MIDI devices through record-enabled and input-monitored MIDI and instrument tracks.
    pub fn set_midi(&self, feed: Arc<midi::MidiFeed>) {
        let _ = self.tx.send(Cmd::Midi(feed));
    }

    /// Play a short editor preview through one track's instrument while stopped.
    pub fn audition_note(&self, track: TrackId, pitch: u8, velocity: u8) {
        let event = soundcraft_mix::AuditionEvent { track, pitch: pitch.min(127), velocity: velocity.clamp(1, 127) };
        let _ = self.tx.send(Cmd::NoteAudition(Some(event)));
    }

    /// Release the editor preview, leaving monitored MIDI devices alone.
    pub fn stop_note_audition(&self) {
        let _ = self.tx.send(Cmd::NoteAudition(None));
    }

    pub fn set_recording(&self, on: bool) {
        self.stop_scrub();
        let _ = self.tx.send(Cmd::Recording(on, 0));
    }

    /// The punch span Auto Input follows, or `None` for an ordinary record pass.
    pub fn set_record_punch(&self, punch: Option<Range>) {
        let range = punch.filter(|range| !range.is_empty()).map_or((i64::MIN, i64::MIN), |range| (range.start, range.end));
        self.shared.record_punch_start.store(range.0, Ordering::Relaxed);
        self.shared.record_punch_end.store(range.1, Ordering::Relaxed);
    }

    /// Switch recording off at the end of record pass `pass` ([`midi::MidiFeed::end_pass`]). The
    /// audio thread answers on the feed once the MIDI played up to here is written down
    /// ([`midi::MidiFeed::captured`]).
    pub fn end_recording(&self, pass: u64) {
        self.stop_scrub();
        let _ = self.tx.send(Cmd::Recording(false, pass));
    }

    /// Change local headphone calibration without updating the session sent to the mixer.
    pub fn set_headphone_profile(&self, profile: Option<soundcraft_model::renderer_monitor::HeadphoneProfile>) {
        let profile = profile.filter(|profile| profile.is_valid()).unwrap_or_default();
        if let Ok(mut current) = self.shared.headphone_profile.lock() {
            *current = profile;
        }
    }

    /// Silence device frames whose rendered signal exceeds +20 dBFS before output clipping.
    pub fn protect_against_noise_bursts(&self, enabled: bool) {
        self.shared.noise_burst_protection.store(enabled, Ordering::Relaxed);
    }

    /// Suppress automatic stopped audio input while keeping explicit input monitoring available.
    pub fn mute_armed_while_stopped(&self, enabled: bool) {
        self.shared.mute_armed_while_stopped.store(enabled, Ordering::Relaxed);
    }

    pub fn stop(&self) {
        self.stop_offline_preview();
        self.stop_scrub();
        self.shared.playing.store(false, Ordering::Relaxed);
        let _ = self.tx.send(Cmd::Stop);
    }

    pub fn locate(&self, at: Samples) {
        self.stop_scrub();
        self.shared.position.store(at, Ordering::Relaxed);
        if self.picture_position().is_some() {
            self.shared.picture_position.store(at, Ordering::Relaxed);
        }
        let _ = self.tx.send(Cmd::Locate(at));
    }

    /// Audition a stopped pointer traversal without advancing the transport. Main-thread only.
    pub fn scrub(&self, session: &Session, track: TrackId, from: Samples, to: Samples) {
        self.scrub_span(session, track, None, from, to);
    }

    /// Audition a trim traversal using only the addressed clip, including available source handles.
    pub fn scrub_clip(&self, session: &Session, track: TrackId, clip: &soundcraft_model::Clip, from: Samples, to: Samples) {
        self.scrub_span(session, track, Some(clip), from, to);
    }

    fn scrub_span(&self, session: &Session, track: TrackId, clip: Option<&soundcraft_model::Clip>, from: Samples, to: Samples) {
        if !self.is_playing() && !self.silent && from != to {
            self.scrub.push(&scrub::render(session, track, clip, from, to, self.device_rate));
        }
    }

    /// Play a full-speed preview of one track while stopped, independently of the transport.
    pub fn audition_track_range(&self, session: &Session, track: TrackId, range: Range) -> bool {
        if self.is_playing() || self.silent {
            return false;
        }
        let frames = scrub::render_audition(session, track, range, self.device_rate);
        if frames.is_empty() {
            return false;
        }
        self.scrub.replace(frames);
        true
    }

    /// Discard any preview audio the device has not yet requested.
    pub fn stop_scrub(&self) {
        self.scrub.clear();
    }

    pub fn set_speed(&self, speed: f32) {
        let v = if speed.is_finite() { (speed.clamp(0.1, 4.0) * 1000.0) as u32 } else { 1000 };
        self.shared.speed.store(v, Ordering::Relaxed);
    }

    /// Playback rate last requested, 1.0 at full speed.
    pub fn speed(&self) -> f32 {
        self.shared.speed.load(Ordering::Relaxed) as f32 / 1000.0
    }

    /// The change counter for rendered blocks with MIDI clip activity.
    pub fn clip_midi_blocks(&self) -> u32 {
        self.shared.clip_midi_blocks.load(Ordering::Relaxed)
    }

    pub fn position(&self) -> Samples {
        self.shared.position.load(Ordering::Relaxed)
    }

    /// Picture position carried by the nominal device clock during audio pull.
    pub fn picture_position(&self) -> Option<Samples> {
        let position = self.shared.picture_position.load(Ordering::Relaxed);
        (position != i64::MIN).then_some(position)
    }

    pub fn is_playing(&self) -> bool {
        self.shared.playing.load(Ordering::Relaxed)
    }

    pub fn waiting_for_midi_note(&self) -> bool {
        self.shared.waiting_for_midi_note.load(Ordering::Acquire)
    }

    /// A copy of the meters accumulated since the last [`Player::take_meters`], leaving them in
    /// place (for inspection; the UI takes them instead).
    pub fn meters(&self) -> MeterSnapshot {
        self.shared.meters.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Latest main-output loudness. Polling never clears the measurement.
    pub fn loudness(&self) -> LoudnessReading {
        let reading = self.shared.loudness.lock().unwrap_or_else(PoisonError::into_inner);
        if reading.generation == self.shared.loudness_reset.load(Ordering::Relaxed) { reading.reading } else { LoudnessReading::default() }
    }

    /// Rolling loudness and true-peak history, ordered from oldest to newest.
    pub fn loudness_history(&self) -> LoudnessHistory {
        let reading = self.shared.loudness.lock().unwrap_or_else(PoisonError::into_inner);
        if reading.generation == self.shared.loudness_reset.load(Ordering::Relaxed) { reading.history.snapshot() } else { LoudnessHistory::default() }
    }

    /// Start a new measurement without moving the transport.
    pub fn reset_loudness(&self) {
        self.shared.loudness_reset.fetch_add(1, Ordering::Relaxed);
    }

    /// Take the meters accumulated since the last call into reusable UI storage and start a new
    /// period: `out` gets the highest peak of every block rendered in between. If no block was
    /// rendered since (a large device buffer renders several blocks per callback), `out` keeps
    /// the previous values rather than dropping to silence, and the call returns `false`: when
    /// that goes on for longer than any device buffer lasts, the device has stopped calling back
    /// and the reader should clear the readings ([`MeterSnapshot::clear_levels`]). Call it from
    /// one place only (two readers would split the peaks between them). Once track/channel
    /// counts are stable this performs no allocation. The audio thread only ever `try_lock`s, so
    /// holding the lock here never blocks it; blocks rendered meanwhile reach the next call.
    pub fn take_meters(&self, out: &mut MeterSnapshot) -> bool {
        let mut source = self.shared.meters.lock().unwrap_or_else(PoisonError::into_inner);
        take_meter_snapshot(&mut source, out)
    }
}

#[cfg(test)]
mod tests;

#[cfg(all(test, feature = "test-support", not(target_arch = "wasm32")))]
#[path = "callback/tracking_dsp_tests.rs"]
mod tracking_dsp_tests;

#[cfg(all(test, target_os = "linux", feature = "test-support"))]
mod midi_loopback_tests;
