//! Audio input capture for recording.
//!
//! A [`Recorder`] opens the default input device. While armed, the input callback copies each
//! block into a preallocated lock-free ring (it never locks or allocates), and a writer thread
//! streams the ring into WAV or AIFF take files, rewriting the header every second so a crash leaves
//! a playable file. A take that fills its file goes on in a new one ([`TakeFiles`]).

use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use soundcraft_model::recording::{RecordingFormat, TakeHeader};
use soundcraft_model::{BusId, TrackId};

/// What [`Recorder::finish`] returns: the files of the takes that hold audio, a take's files in
/// order, and the first problem met.
pub type Takes = (Vec<(TrackId, PathBuf)>, Option<String>);

/// How big a take's files get: each holds at most `samples` samples (frames × channels), so it can
/// be read back whole, and a take that fills one goes on in the file `part(first, n)` names, its
/// `n`-th (2, 3, …) after `first`.
#[derive(Debug, Clone, Copy)]
pub struct TakeFiles {
    /// The most samples (frames × channels, whole frames) a file holds; at least one frame is
    /// written to each file, whatever this says.
    pub samples: u64,
    /// The path of the take's `n`-th file (`n` = 2, 3, …) after `first`. It has to name a file
    /// that doesn't exist yet: one that does stops the take there, as any file it can't make.
    pub part: fn(&Path, usize) -> PathBuf,
}

/// Frames each block of a [`LiveTake`] sums up.
pub const LIVE_BLOCK: usize = 128;
/// Blocks a live take keeps per channel at most (three hours at 48 kHz); its file records on.
const LIVE_BLOCKS: usize = 1 << 22;

/// A take while it records, summed up for drawing: per channel, the (min, max) of each
/// [`LIVE_BLOCK`] frames so far.
pub type LiveTake = Vec<Vec<(f32, f32)>>;

const RING_SECONDS: usize = 4;
/// How long a recording input may go without a callback before it counts as gone.
const STALL: Duration = Duration::from_secs(2);
const GONE: u8 = 1;
const BROKEN: u8 = 2;

/// Why the input can't go on.
#[derive(Debug, Clone, PartialEq)]
pub enum Trouble {
    /// The device went away or stopped sending audio, or its callback hit a bug.
    Device(String),
    /// Writing a take failed (a full disk, say).
    Disk(String),
}

/// Single-producer single-consumer FIFO of samples (input callback → writer thread). The slots
/// are atomics, so it needs no lock and no `unsafe`.
struct CaptureRing {
    slots: Box<[AtomicU32]>,
    mask: usize,
    head: AtomicUsize,
    tail: AtomicUsize,
}

impl CaptureRing {
    fn new(capacity: usize) -> CaptureRing {
        let n = capacity.max(2).next_power_of_two();
        CaptureRing { slots: (0..n).map(|_| AtomicU32::new(0)).collect(), mask: n - 1, head: AtomicUsize::new(0), tail: AtomicUsize::new(0) }
    }

    /// Queue up to `n` samples (`sample(i)` is the i-th); returns how many fit.
    fn push(&self, n: usize, sample: impl Fn(usize) -> f32) -> usize {
        let head = self.head.load(Ordering::Relaxed);
        let n = n.min(self.slots.len().saturating_sub(head.wrapping_sub(self.tail.load(Ordering::Acquire))));
        for i in 0..n {
            if let Some(slot) = self.slots.get(head.wrapping_add(i) & self.mask) {
                slot.store(sample(i).to_bits(), Ordering::Relaxed);
            }
        }
        self.head.store(head.wrapping_add(n), Ordering::Release);
        n
    }

    fn pop_all(&self, out: &mut Vec<f32>) {
        let (tail, head) = (self.tail.load(Ordering::Relaxed), self.head.load(Ordering::Acquire));
        out.extend(
            (0..head.wrapping_sub(tail))
                .map(|i| self.slots.get(tail.wrapping_add(i) & self.mask).map_or(0.0, |s| f32::from_bits(s.load(Ordering::Relaxed)))),
        );
        self.tail.store(head, Ordering::Release);
    }
}

/// An input sample, or silence for NaN and infinities, which would poison the take and the mix.
fn finite(x: f32) -> f32 {
    if x.is_finite() { x } else { 0.0 }
}

struct Shared {
    armed: AtomicBool,
    routed_writing: AtomicBool,
    /// Timeline sample of the first block from the output callback in a routed take.
    capture_start: std::sync::atomic::AtomicI64,
    remaining: AtomicU64,
    ring: CaptureRing,
    ltc: crate::linear_timecode_input::Input,
    return_timing: Vec<ReturnTiming>,
    /// Samples lost while the ring was full.
    dropped: AtomicUsize,
    /// Input callbacks so far, to tell a device that stopped sending.
    beats: AtomicU64,
    /// Set from the input stream when it can't go on: `GONE` or `BROKEN`.
    fault: AtomicU8,
    /// The first failure writing a take, until it's reported.
    failed: Mutex<Option<String>>,
}

impl Shared {
    fn new(ring: CaptureRing) -> Shared {
        let (beats, fault, failed) = (AtomicU64::new(0), AtomicU8::new(0), Mutex::new(None));
        Shared {
            armed: AtomicBool::new(false),
            routed_writing: AtomicBool::new(false),
            capture_start: std::sync::atomic::AtomicI64::new(i64::MIN),
            remaining: AtomicU64::new(u64::MAX),
            ring,
            ltc: Default::default(),
            return_timing: Vec::new(),
            dropped: AtomicUsize::new(0),
            beats,
            fault,
            failed,
        }
    }

    /// Run the input callback's `work`. After a panic in it, the input is broken and does
    /// nothing more.
    fn guarded(&self, work: impl FnOnce()) {
        self.beats.fetch_add(1, Ordering::Relaxed);
        if self.fault.load(Ordering::Relaxed) != BROKEN && std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).is_err() {
            self.fault.store(BROKEN, Ordering::Relaxed);
        }
    }

    /// The input callback's work while armed. Samples that don't fit are owed (`owed`) and queued
    /// as silence before the next block, so the take keeps its timing.
    fn capture(&self, data: &[f32], owed: &mut usize) {
        let remaining = self.remaining.load(Ordering::Relaxed);
        let data = if remaining != u64::MAX {
            let length = remaining.min(data.len() as u64);
            self.remaining.store(remaining - length, Ordering::Relaxed);
            &data[..length as usize]
        } else {
            data
        };
        *owed -= self.ring.push(*owed, |_| 0.0);
        let kept = if *owed == 0 { self.ring.push(data.len(), |i| data.get(i).copied().map_or(0.0, finite)) } else { 0 };
        *owed = owed.saturating_add(data.len() - kept);
        self.dropped.fetch_add(data.len() - kept, Ordering::Relaxed);
    }
}

/// One channel in the routed recorder's output-clock capture stream.
#[derive(Clone, Copy)]
pub enum RoutedInput {
    Bus(BusId, usize),
    InstrumentReturn { track: TrackId, bus: BusId, channel: usize },
    Device(usize),
}

const NO_RETURN_DELAY: u64 = u64::MAX;
const VARIABLE_RETURN_DELAY: u64 = u64::MAX - 1;

struct ReturnTiming {
    track: TrackId,
    bus: BusId,
    delay: AtomicU64,
}

impl ReturnTiming {
    fn observe(&self, delay: Option<u64>) {
        let previous = self.delay.load(Ordering::Relaxed);
        let current = delay.unwrap_or(VARIABLE_RETURN_DELAY);
        if previous == NO_RETURN_DELAY {
            self.delay.store(current, Ordering::Relaxed);
        } else if previous != current {
            self.delay.store(VARIABLE_RETURN_DELAY, Ordering::Relaxed);
        }
    }
}

pub(crate) struct RoutedCapture {
    shared: Arc<Shared>,
    inputs: Vec<RoutedInput>,
    block: Vec<f32>,
    owed: usize,
}

impl RoutedCapture {
    pub(crate) fn write(&mut self, mix: &soundcraft_mix::MixEngine, at: i64, frames: usize, midi_buffer: i64) {
        self.shared.beats.fetch_add(1, Ordering::Relaxed);
        self.shared.routed_writing.store(true, Ordering::SeqCst);
        if !self.shared.armed.load(Ordering::SeqCst) {
            self.shared.routed_writing.store(false, Ordering::SeqCst);
            return;
        }
        if self.shared.capture_start.load(Ordering::Relaxed) == i64::MIN {
            self.shared.capture_start.store(at, Ordering::Release);
        }
        // The first render can install the MIDI feed after this callback already read input.
        // No live event could have been scheduled from that unset quantum.
        if let Ok(midi_buffer) = u64::try_from(midi_buffer)
            && midi_buffer > 0
        {
            for timing in &self.shared.return_timing {
                timing.observe(mix.bus_signal_delay(timing.bus).and_then(|delay| delay.checked_add(midi_buffer)));
            }
        }
        let width = self.inputs.len();
        let used = &mut self.block[..width * frames];
        for (out, source) in self.inputs.iter().enumerate() {
            let data = match *source {
                RoutedInput::Bus(bus, channel) | RoutedInput::InstrumentReturn { bus, channel, .. } => {
                    mix.bus_audio(bus).and_then(|channels| channels.get(channel))
                }
                RoutedInput::Device(channel) => mix.input.get(channel),
            };
            for (frame, sample) in used[out..].iter_mut().step_by(width).enumerate() {
                *sample = data.and_then(|values| values.get(frame)).copied().unwrap_or(0.0);
            }
        }
        self.shared.capture(used, &mut self.owed);
        self.shared.routed_writing.store(false, Ordering::SeqCst);
    }
}

pub struct Recorder {
    shared: Arc<Shared>,
    /// Live input for monitoring (always fed while the input stream runs).
    pub monitor: Arc<InputRing>,
    #[cfg(not(target_os = "freebsd"))]
    _stream: Option<cpal::Stream>,
    aux_input: crate::auxiliary::Optional,
    pub device_name: String,
    pub sample_rate: u32,
    take_rate: u32,
    pub channels: usize,
    /// The take writer, and what each track's take holds so far.
    writer: Option<(std::thread::JoinHandle<Takes>, Vec<(TrackId, Arc<Mutex<LiveTake>>)>)>,
    /// The callback count last seen, and since when.
    seen: (u64, Instant),
}

/// The input stream: device samples are converted to f32 in a scratch buffer allocated here (so
/// the callback never allocates), then feed the monitor ring and, while armed, the capture.
#[cfg(not(target_os = "freebsd"))]
fn build_input<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    shared: &Arc<Shared>,
    monitor: &Arc<InputRing>,
    aux: Option<Arc<crate::auxiliary::Queue>>,
    reserve_aux: bool,
) -> Result<cpal::Stream, cpal::Error>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    use cpal::Sample;
    use cpal::traits::DeviceTrait;
    let (sh, errors) = (Arc::clone(shared), Arc::clone(shared));
    let mon = Arc::clone(monitor);
    let channels = usize::from(config.channels).max(1);
    let logical = if aux.is_some() { usize::from(crate::AUX_WIDTH) } else { channels };
    let mut scratch = vec![0.0f32; 8192 * logical];
    let chunk = 8192 * channels;
    let mut owed = 0;
    let mut ltc = crate::linear_timecode_input::Receiver::default();
    let sample_rate = config.sample_rate;
    device.build_input_stream(
        config,
        move |data: &[T], _: &cpal::InputCallbackInfo| {
            crate::mark_audio_thread();
            sh.guarded(|| {
                for part in data.chunks(chunk) {
                    let frames = part.len() / channels;
                    let Some(s) = scratch.get_mut(..frames * logical) else { return };
                    for (mixed, physical) in s.chunks_exact_mut(logical).zip(part.chunks_exact(channels)) {
                        for (index, (out, value)) in mixed.iter_mut().zip(physical).enumerate() {
                            let reserved = usize::from(crate::AUX_FIRST)..usize::from(crate::AUX_WIDTH);
                            *out = if reserve_aux && reserved.contains(&index) { 0.0 } else { f32::from_sample(*value) };
                        }
                    }
                    if let Some(aux) = &aux {
                        let first = usize::from(crate::AUX_FIRST);
                        aux.read(
                            |index, pair| {
                                s[index * logical + first..index * logical + first + 2].copy_from_slice(&pair);
                            },
                            frames,
                        );
                    }
                    mon.push(s);
                    sh.ltc.observe(&mut ltc, s, logical, sample_rate);
                    if sh.armed.load(Ordering::Acquire) {
                        sh.capture(s, &mut owed);
                    } else {
                        owed = 0;
                    }
                }
            });
        },
        move |e: cpal::Error| {
            // Possibly the audio thread (see `crate::mark_audio_thread`).
            crate::mark_audio_thread();
            // cpal 0.18 reports every operation through one error type; a device that went away
            // or a stream that must be rebuilt (`StreamInvalidated`) stops capture.
            // `DeviceChanged` (a rerouted default device) and an xrun are not faults.
            if crate::devices::stream_lost(&e) {
                let _ = errors.fault.compare_exchange(0, GONE, Ordering::Relaxed, Ordering::Relaxed);
            }
            log::warn!("input stream error: {e}");
        },
        None,
    )
}

/// The input configuration at `rate` when the device offers one: the best sample format first,
/// then the most channels (so a stereo interface is preferred over a mono one). `None` lets the
/// caller use the device's default input configuration (the mix resamples when the rates differ).
fn pick_input_config(configs: &[cpal::SupportedStreamConfigRange], rate: u32) -> Option<cpal::SupportedStreamConfig> {
    configs
        .iter()
        .filter_map(|c| {
            let rank = crate::devices::format_rank(c.sample_format())?;
            if !c.contains_rate(rate) {
                return None;
            }
            c.try_with_sample_rate(rate).map(|config| (rank, std::cmp::Reverse(c.channels()), config))
        })
        .min_by_key(|(rank, channels, _)| (*rank, *channels))
        .map(|(_, _, config)| config)
}

#[cfg(not(target_os = "freebsd"))]
fn pick_input_config_for_width(configs: &[cpal::SupportedStreamConfigRange], rate: u32, minimum: u16) -> Option<cpal::SupportedStreamConfig> {
    configs
        .iter()
        .filter(|c| c.channels() >= minimum && c.contains_rate(rate))
        .filter_map(|c| {
            let rank = crate::devices::format_rank(c.sample_format())?;
            c.try_with_sample_rate(rate).map(|config| (rank, c.channels(), config))
        })
        .min_by_key(|(rank, width, _)| (*rank, *width))
        .map(|(_, _, config)| config)
}

impl Recorder {
    /// The first session sample actually captured by the output callback.
    pub fn routed_start(&self) -> Option<i64> {
        let sample = self.shared.capture_start.load(Ordering::Acquire);
        (sample != i64::MIN).then_some(sample)
    }

    /// A recorder driven by the output callback at the session rate. There is no input stream
    /// to open for a pass that only records mixer buses.
    pub(crate) fn routed(sample_rate: u32, inputs: Vec<RoutedInput>) -> (Self, RoutedCapture) {
        let channels = inputs.len();
        let capacity = (sample_rate as usize).saturating_mul(channels.saturating_mul(RING_SECONDS)).min(1 << 25);
        let mut shared = Shared::new(CaptureRing::new(capacity));
        shared.return_timing.extend(inputs.iter().filter_map(|input| match *input {
            RoutedInput::InstrumentReturn { track, bus, channel: 0 } => Some(ReturnTiming { track, bus, delay: AtomicU64::new(NO_RETURN_DELAY) }),
            _ => None,
        }));
        let shared = Arc::new(shared);
        let capture = RoutedCapture { shared: Arc::clone(&shared), inputs, block: vec![0.0; channels * super::BLOCK], owed: 0 };
        let recorder = Self {
            shared,
            monitor: InputRing::new(1, sample_rate),
            #[cfg(not(target_os = "freebsd"))]
            _stream: None,
            aux_input: None,
            device_name: "Internal mix recorder".into(),
            sample_rate,
            take_rate: sample_rate,
            channels,
            writer: None,
            seen: (0, Instant::now()),
        };
        (recorder, capture)
    }

    /// Open the default input device. Errors when there is none (the caller shows a message).
    pub fn open() -> Result<Recorder, String> {
        Recorder::open_with(&crate::AudioConfig::default())
    }

    /// Open the input device `audio` chooses (else the default) at its chosen rate and buffer
    /// size when the device offers them, else at the device's defaults. Integer devices (ASIO
    /// drivers usually are) are converted to f32.
    #[cfg(not(target_os = "freebsd"))]
    pub fn open_with(audio: &crate::AudioConfig) -> Result<Recorder, String> {
        Self::open_with_channels(audio, 0)
    }

    /// Request enough input channels for assigned external insert returns when available.
    #[cfg(not(target_os = "freebsd"))]
    pub fn open_with_channels(audio: &crate::AudioConfig, minimum: u16) -> Result<Recorder, String> {
        Self::open_primary_and_aux(audio, minimum, audio.aux_input.is_some())
    }

    #[cfg(not(target_os = "freebsd"))]
    pub fn open_for_session(audio: &crate::AudioConfig, minimum: u16, session: &soundcraft_model::Session) -> Result<Self, String> {
        let expected = soundcraft_model::io_paths::auxiliary_endpoint(&session.edit, false);
        let mut config = audio.clone();
        if config.aux_input.as_deref() != expected {
            config.aux_input = None;
        }
        Self::open_primary_and_aux(&config, minimum, expected.is_some())
    }

    #[cfg(target_os = "freebsd")]
    pub fn open_for_session(audio: &crate::AudioConfig, minimum: u16, _session: &soundcraft_model::Session) -> Result<Self, String> {
        Self::open_with_channels(audio, minimum)
    }

    pub fn auxiliary_input(&self) -> Result<Option<&str>, String> {
        crate::auxiliary::status(&self.aux_input)
    }

    #[cfg(not(target_os = "freebsd"))]
    fn open_primary_and_aux(audio: &crate::AudioConfig, minimum: u16, reserve_aux: bool) -> Result<Recorder, String> {
        use cpal::traits::{DeviceTrait, StreamTrait};
        let host = crate::devices::host(audio);
        let device = crate::devices::device(&host, audio.input.as_deref(), false).ok_or("no audio input device")?;
        let name = crate::devices::device_name(&device).unwrap_or_else(|| "Input".into());
        // At the chosen rate when the device offers it, so input and output run together: the
        // best format first, then the most channels.
        let configs: Vec<cpal::SupportedStreamConfigRange> = device.supported_input_configs().map(|configs| configs.collect()).unwrap_or_default();
        let minimum = if audio.aux_input.is_some() { minimum.clamp(2, crate::AUX_FIRST) } else { minimum };
        let rates = audio.sample_rate.into_iter().chain(device.default_input_config().ok().map(|c| c.sample_rate()));
        let with_paths = if minimum > 0 { rates.filter_map(|rate| pick_input_config_for_width(&configs, rate, minimum)).next() } else { None };
        let at_rate = with_paths.or_else(|| audio.sample_rate.and_then(|r| pick_input_config(&configs, r)));
        let cfg = match at_rate {
            Some(c) => c,
            None => {
                let d = device.default_input_config().map_err(|e| e.to_string())?;
                // cpal 0.18's default can name a format these callbacks do not decode (I24, F64);
                // open the same rate and channels in a format they do.
                if crate::devices::format_rank(d.sample_format()).is_some() {
                    d
                } else {
                    crate::devices::supported_format_config(&configs, d.sample_rate(), d.channels())
                        .ok_or_else(|| format!("unsupported input sample format {:?}", d.sample_format()))?
                }
            }
        };
        let format = cfg.sample_format();
        if crate::devices::format_rank(format).is_none() {
            return Err(format!("unsupported input sample format {format:?}"));
        }
        let mut config = cfg.config();
        config.buffer_size = crate::devices::buffer_size(audio.buffer_size, cfg.buffer_size());
        let primary_channels = usize::from(config.channels).max(1);
        let aux_input = crate::auxiliary::open(audio, config.sample_rate, &name, primary_channels, false);
        let aux_queue = aux_input.as_ref().and_then(|endpoint| endpoint.as_ref().ok()).map(|endpoint| endpoint.queue.clone());
        let channels = if aux_queue.is_some() { usize::from(crate::AUX_WIDTH) } else { primary_channels };
        let ring = CaptureRing::new((config.sample_rate as usize).saturating_mul(channels * RING_SECONDS).min(1 << 25));
        let shared = Arc::new(Shared::new(ring));
        let monitor = InputRing::new(channels, config.sample_rate);
        let build = |config: cpal::StreamConfig| match format {
            cpal::SampleFormat::I32 => build_input::<i32>(&device, config, &shared, &monitor, aux_queue.clone(), reserve_aux),
            cpal::SampleFormat::I16 => build_input::<i16>(&device, config, &shared, &monitor, aux_queue.clone(), reserve_aux),
            _ => build_input::<f32>(&device, config, &shared, &monitor, aux_queue.clone(), reserve_aux),
        };
        // The chosen buffer size first; if the device refuses it, its default.
        let stream = match build(config) {
            Ok(s) => s,
            Err(e) if config.buffer_size != cpal::BufferSize::Default => {
                log::warn!("cannot open the input with buffer {:?}: {e}; using the device default", config.buffer_size);
                config.buffer_size = cpal::BufferSize::Default;
                build(config).map_err(|e| e.to_string())?
            }
            Err(e) => return Err(e.to_string()),
        };
        stream.play().map_err(|e| e.to_string())?;
        let seen = (0, Instant::now());
        Ok(Recorder {
            monitor,
            shared,
            _stream: Some(stream),
            aux_input,
            device_name: name,
            sample_rate: config.sample_rate,
            take_rate: config.sample_rate,
            channels,
            writer: None,
            seen,
        })
    }

    #[cfg(target_os = "freebsd")]
    pub fn open_with(_audio: &crate::AudioConfig) -> Result<Recorder, String> {
        Err("recording is not supported on this platform yet".into())
    }

    #[cfg(target_os = "freebsd")]
    pub fn open_with_channels(audio: &crate::AudioConfig, _minimum: u16) -> Result<Recorder, String> {
        Self::open_with(audio)
    }

    /// Create each take's file and start recording into them: a track's take records the given
    /// input channels into a new file, and into further files as `files` says.
    pub fn arm(&mut self, takes: Vec<(TrackId, Vec<usize>, PathBuf)>, files: TakeFiles) -> Result<(), String> {
        self.arm_with_layout(takes, files, false)
    }

    pub fn arm_with_layout(&mut self, takes: Vec<(TrackId, Vec<usize>, PathBuf)>, files: TakeFiles, split_mono: bool) -> Result<(), String> {
        self.arm_impl(takes, files, split_mono, true, None, self.sample_rate)
    }

    /// The caller has prepared the default folder and verified allocated folders already exist.
    /// If a volume disappeared in the meantime, leave the missing folder untouched.
    pub fn arm_in_existing_folders(&mut self, takes: Vec<(TrackId, Vec<usize>, PathBuf)>, files: TakeFiles, split_mono: bool) -> Result<(), String> {
        self.arm_impl(takes, files, split_mono, false, None, self.sample_rate)
    }

    /// Keep the incoming samples intact with a different playback rate in the take file header.
    pub fn arm_at_rate_in_existing_folders(
        &mut self,
        takes: Vec<(TrackId, Vec<usize>, PathBuf)>,
        files: TakeFiles,
        split_mono: bool,
        take_rate: u32,
    ) -> Result<(), String> {
        self.arm_impl(takes, files, split_mono, false, None, take_rate)
    }

    /// The rate stamped in the active recording's audio files.
    pub fn take_rate(&self) -> u32 {
        self.take_rate
    }

    /// Cap a bounded take at an exact number of input frames, independent of UI stop latency.
    pub fn arm_bounded_in_existing_folders(
        &mut self,
        takes: Vec<(TrackId, Vec<usize>, PathBuf)>,
        files: TakeFiles,
        split_mono: bool,
        frames: u64,
    ) -> Result<(), String> {
        let limit = frames.checked_mul(self.channels as u64).filter(|&limit| limit < u64::MAX).ok_or("capture length exceeds the recorder limit")?;
        self.arm_impl(takes, files, split_mono, false, Some(limit), self.sample_rate)
    }

    fn arm_impl(
        &mut self,
        takes: Vec<(TrackId, Vec<usize>, PathBuf)>,
        files: TakeFiles,
        split_mono: bool,
        create_parent: bool,
        sample_limit: Option<u64>,
        take_rate: u32,
    ) -> Result<(), String> {
        if self.writer.is_some() {
            return Err("already recording".into());
        }
        let setup = TakeWriterSetup { rate: take_rate, files, split_mono, create_parent };
        let mut writers = Vec::<TakeWriter>::with_capacity(takes.len());
        for (id, inputs, path) in takes {
            if let Err(error) = create_take_writers(&mut writers, id, inputs, path, setup) {
                for TakeWriter { file, path, .. } in writers {
                    drop(file);
                    let _ = std::fs::remove_file(path);
                }
                return Err(error);
            }
        }
        let takes = writers;
        let claimed: Vec<_> = takes.iter().map(|take| take.path.clone()).collect();
        let live = takes.iter().map(|t| (t.id, Arc::clone(&t.live))).collect();
        let ring = &self.shared.ring;
        ring.tail.store(ring.head.load(Ordering::Acquire), Ordering::Release);
        *self.shared.failed.lock().unwrap_or_else(PoisonError::into_inner) = None;
        self.shared.remaining.store(sample_limit.unwrap_or(u64::MAX), Ordering::Relaxed);
        self.shared.armed.store(true, Ordering::Release);
        let (shared, channels) = (Arc::clone(&self.shared), self.channels);
        match std::thread::Builder::new().name("take writer".into()).spawn(move || write_takes(&shared, takes, channels)) {
            Ok(w) => {
                self.take_rate = take_rate;
                self.writer = Some((w, live));
            }
            Err(e) => {
                self.shared.armed.store(false, Ordering::Release);
                for path in claimed {
                    let _ = std::fs::remove_file(path);
                }
                return Err(e.to_string());
            }
        }
        Ok(())
    }

    /// A native test recorder whose input callback is advanced by the caller without a device.
    #[cfg(all(any(test, feature = "test-support"), not(target_arch = "wasm32")))]
    #[doc(hidden)]
    pub fn callback_fixture(sample_rate: u32, channels: usize) -> (Self, impl FnMut(&[f32])) {
        let shared = Arc::new(Shared::new(CaptureRing::new(65_536)));
        let recorder = Self {
            shared: Arc::clone(&shared),
            monitor: InputRing::new(channels, sample_rate),
            #[cfg(not(target_os = "freebsd"))]
            _stream: None,
            aux_input: None,
            device_name: "Fixture audio input".into(),
            sample_rate,
            take_rate: sample_rate,
            channels,
            writer: None,
            seen: (0, Instant::now()),
        };
        let monitor = Arc::clone(&recorder.monitor);
        let mut owed = 0;
        let mut ltc = crate::linear_timecode_input::Receiver::default();
        (recorder, move |samples| {
            shared.guarded(|| {
                shared.ltc.observe(&mut ltc, samples, channels, sample_rate);
                monitor.push(samples);
                if shared.armed.load(Ordering::Acquire) {
                    shared.capture(samples, &mut owed);
                } else {
                    owed = 0;
                }
            });
        })
    }

    /// Select the physical audio channel and project frame rate used for LTC decoding.
    pub fn configure_linear_timecode(&self, channel: Option<u16>, rate: soundcraft_time::FrameRate) {
        self.shared.ltc.configure(channel.filter(|&channel| usize::from(channel) <= self.channels), rate);
    }

    /// Take the most recent decoded address or discontinuity from the input callback.
    pub fn take_linear_timecode(&self) -> Option<crate::linear_timecode_input::Report> {
        self.shared.ltc.take()
    }

    /// Per-return delay measured across the pass, in session samples. A mixed-age or changed
    /// route does not yield a single offset that could safely move the take.
    pub fn instrument_return_alignment(&self) -> impl Iterator<Item = (TrackId, Option<i64>)> + '_ {
        self.shared.return_timing.iter().map(|timing| (timing.track, i64::try_from(timing.delay.load(Ordering::Relaxed)).ok()))
    }

    /// What the take recording onto `track` holds so far.
    pub fn live_take(&self, track: TrackId) -> Option<MutexGuard<'_, LiveTake>> {
        let (_, take) = self.writer.as_ref()?.1.iter().find(|(id, _)| *id == track)?;
        Some(take.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Why the input can't go on, if it can't: the device went away or, while recording, stopped
    /// sending audio; its callback hit a bug; or writing a take failed (reported once).
    pub fn trouble(&mut self) -> Option<Trouble> {
        if let Some(e) = self.shared.failed.lock().unwrap_or_else(PoisonError::into_inner).take() {
            return Some(Trouble::Disk(e));
        }
        let name = &self.device_name;
        match self.shared.fault.load(Ordering::Relaxed) {
            GONE => return Some(Trouble::Device(format!("“{name}” is unavailable"))),
            BROKEN => return Some(Trouble::Device("the audio input hit an internal error (see the log)".into())),
            _ => {}
        }
        let beats = self.shared.beats.load(Ordering::Relaxed);
        if beats != self.seen.0 || !self.shared.armed.load(Ordering::Relaxed) {
            self.seen = (beats, Instant::now());
        }
        (self.seen.1.elapsed() >= STALL).then(|| Trouble::Device(format!("“{name}” stopped sending audio")))
    }

    /// Input the current take has lost to a slow disk so far, in milliseconds.
    pub fn lost_ms(&self) -> u64 {
        let frames = self.shared.dropped.load(Ordering::Relaxed) / self.channels.max(1);
        (frames as u64).saturating_mul(1000) / u64::from(self.sample_rate.max(1))
    }

    pub fn finish(&mut self) -> Takes {
        self.shared.armed.store(false, Ordering::SeqCst);
        let (takes, problem) = self.writer.take().and_then(|(w, _)| w.join().ok()).unwrap_or_default();
        let lost = self.shared.dropped.swap(0, Ordering::Relaxed) / self.channels.max(1);
        let slow =
            (lost > 0).then(|| format!("{} ms of input lost: the disk was too slow", lost.saturating_mul(1000) / self.sample_rate.max(1) as usize));
        (takes, problem.or(slow))
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.finish();
    }
}

fn write_takes(shared: &Shared, mut takes: Vec<TakeWriter>, channels: usize) -> Takes {
    let (mut block, mut header_written, mut reported) = (Vec::new(), Instant::now(), false);
    loop {
        let stopping = !shared.armed.load(Ordering::SeqCst) && !shared.routed_writing.load(Ordering::SeqCst);
        // The ring holds interleaved samples and a pop can end mid-frame: write whole frames and
        // keep the remainder for the next pop, so channels never shift.
        shared.ring.pop_all(&mut block);
        let whole = block.len() - block.len() % channels.max(1);
        takes.iter_mut().for_each(|t| t.write(&block[..whole], channels));
        block.drain(..whole);
        if !reported && let Some(e) = takes.iter().find_map(|t| t.error.clone()) {
            *shared.failed.lock().unwrap_or_else(PoisonError::into_inner) = Some(e);
            reported = true;
        }
        if stopping {
            break;
        }
        if header_written.elapsed() >= Duration::from_secs(1) {
            header_written = Instant::now();
            takes.iter_mut().for_each(TakeWriter::write_header);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let (mut done, mut problem) = (Vec::new(), None);
    for mut t in takes {
        t.write_header();
        done.extend(t.full.drain(..).map(|path| (t.id, path)));
        drop(t.file);
        if t.frames == 0 {
            let _ = std::fs::remove_file(&t.path);
        } else {
            done.push((t.id, t.path));
        }
        problem = problem.or(t.error);
    }
    (done, problem)
}

/// One take's files. After an error it stops writing; the header of its file keeps covering what
/// was written.
struct TakeWriter {
    id: TrackId,
    inputs: Vec<usize>,
    /// The file it writes now.
    path: PathBuf,
    file: File,
    /// The take's files before `path`, full, in order.
    full: Vec<PathBuf>,
    format: RecordingFormat,
    header: TakeHeader,
    /// Frames in `path`.
    frames: u64,
    /// Frames in the files in `full`.
    before: u64,
    /// Frames a file holds at most.
    limit: u64,
    /// Names the take's next file ([`TakeFiles::part`]).
    part: fn(&Path, usize) -> PathBuf,
    error: Option<String>,
    live: Arc<Mutex<LiveTake>>,
    live_offset: usize,
}

#[derive(Clone, Copy)]
struct TakeWriterSetup {
    rate: u32,
    files: TakeFiles,
    split_mono: bool,
    create_parent: bool,
}

fn create_take_writers(writers: &mut Vec<TakeWriter>, id: TrackId, inputs: Vec<usize>, path: PathBuf, setup: TakeWriterSetup) -> Result<(), String> {
    let TakeWriterSetup { rate, files, split_mono, create_parent } = setup;
    let channels = inputs.len();
    if !split_mono || channels < 2 {
        writers.push(TakeWriter::create_in(id, inputs, path, rate, files, create_parent)?);
        return Ok(());
    }
    let live = Arc::new(Mutex::new(vec![Vec::new(); channels]));
    // One part for all channels occupies no more than the original interleaved budget.
    let files = TakeFiles { samples: (files.samples / channels as u64).max(1), ..files };
    for (channel, input) in inputs.into_iter().enumerate() {
        let file = soundcraft_model::recording::split_channel_path(&path, channel, channels);
        let mut take = TakeWriter::create_in(id, vec![input], file, rate, files, create_parent)?;
        take.live = Arc::clone(&live);
        take.live_offset = channel;
        writers.push(take);
    }
    Ok(())
}

/// A new take file at `path`; never one that's there already.
fn create_take_file(path: &Path, header: &TakeHeader, create_parent: bool) -> Result<File, String> {
    let error = |e: std::io::Error| format!("{}: {e}", path.display());
    let empty = header.bytes(0).map_err(error)?;
    if create_parent && let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(error)?;
    }
    let mut file = File::create_new(path).map_err(error)?;
    if let Err(err) = file.write_all(&empty) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(error(err));
    }
    Ok(file)
}

impl TakeWriter {
    #[cfg(test)]
    fn create(id: TrackId, inputs: Vec<usize>, path: PathBuf, rate: u32, files: TakeFiles) -> Result<TakeWriter, String> {
        Self::create_in(id, inputs, path, rate, files, true)
    }

    fn create_in(id: TrackId, inputs: Vec<usize>, path: PathBuf, rate: u32, files: TakeFiles, create_parent: bool) -> Result<TakeWriter, String> {
        let format = RecordingFormat::from_path(&path);
        let header = TakeHeader::new(format, rate, inputs.len()).map_err(|error| format!("{}: {error}", path.display()))?;
        let file = create_take_file(&path, &header, create_parent)?;
        let live = Arc::new(Mutex::new(vec![Vec::new(); inputs.len()]));
        let limit = (files.samples / inputs.len().max(1) as u64).max(1).min(header.frame_limit());
        let (full, part) = (Vec::new(), files.part);
        Ok(TakeWriter { id, inputs, path, file, full, format, header, frames: 0, before: 0, limit, part, error: None, live, live_offset: 0 })
    }

    /// Append this take's channels of `block` (interleaved, `channels` wide), going on in a new
    /// file whenever this one is full.
    fn write(&mut self, mut block: &[f32], channels: usize) {
        let channels = channels.max(1);
        while !block.is_empty() && self.error.is_none() {
            if self.frames >= self.limit {
                self.next_file();
                continue;
            }
            let room = usize::try_from(self.limit - self.frames).unwrap_or(usize::MAX).saturating_mul(channels);
            let (now, rest) = block.split_at(room.min(block.len()));
            let format = self.format;
            let bytes: Vec<u8> = now
                .chunks_exact(channels)
                .flat_map(|samples| self.inputs.iter().flat_map(move |&i| format.sample_bytes(samples.get(i).copied().unwrap_or(0.0))))
                .collect();
            match self.file.write_all(&bytes) {
                Ok(()) => {
                    self.summarize(now, channels);
                    self.frames += (now.len() / channels) as u64;
                }
                Err(e) => self.fail(e),
            }
            block = rest;
        }
    }

    /// Close the full file with its final header and go on in the take's next one.
    fn next_file(&mut self) {
        self.write_header();
        if self.error.is_some() {
            return;
        }
        let first = self.full.first().unwrap_or(&self.path);
        let next = (self.part)(first, self.full.len() + 2);
        match create_take_file(&next, &self.header, false) {
            Ok(file) => {
                self.file = file;
                self.full.push(std::mem::replace(&mut self.path, next));
                self.before += std::mem::take(&mut self.frames);
            }
            Err(e) => {
                self.error.get_or_insert(e);
            }
        }
    }

    /// Add this take's channels of `block` to its live take.
    fn summarize(&self, block: &[f32], channels: usize) {
        let mut live = self.live.lock().unwrap_or_else(PoisonError::into_inner);
        for (f, n) in block.chunks_exact(channels).zip(self.before + self.frames..) {
            let at = (n / LIVE_BLOCK as u64) as usize;
            for (blocks, &i) in live.iter_mut().skip(self.live_offset).zip(&self.inputs) {
                let v = f.get(i).copied().unwrap_or(0.0);
                match blocks.get_mut(at) {
                    Some(b) => *b = (b.0.min(v), b.1.max(v)),
                    None if at < LIVE_BLOCKS => blocks.push((v, v)),
                    None => {}
                }
            }
        }
    }

    fn write_header(&mut self) {
        let header = match self.header.bytes(self.frames) {
            Ok(h) => h,
            Err(e) => return self.fail(e),
        };
        let f = &mut self.file;
        if let Err(e) = f.seek(SeekFrom::Start(0)).and_then(|_| f.write_all(&header)).and_then(|()| f.seek(SeekFrom::End(0))) {
            self.fail(e);
        }
    }

    fn fail(&mut self, e: impl std::fmt::Display) {
        self.error.get_or_insert_with(|| format!("{}: {e}", self.path.display()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(path: &PathBuf) -> Vec<Vec<f32>> {
        craft_audio::decode(&std::fs::read(path).unwrap(), None).unwrap().1.channels
    }

    /// The `n`-th file of the take whose first file is `first`, in these tests.
    fn part(first: &Path, n: usize) -> PathBuf {
        let stem = first.file_stem().unwrap().to_string_lossy();
        let extension = first.extension().unwrap().to_string_lossy();
        first.with_file_name(format!("{stem}-{n}.{extension}"))
    }

    /// Files no take in these tests fills.
    const ONE_FILE: TakeFiles = TakeFiles { samples: u64::MAX, part };

    #[test]
    fn a_full_ring_owes_the_lost_samples_as_silence() {
        let shared = Shared::new(CaptureRing::new(8));
        let (mut owed, mut out) = (0, Vec::new());
        shared.capture(&[1.0; 6], &mut owed);
        shared.capture(&[2.0; 4], &mut owed);
        shared.ring.pop_all(&mut out);
        shared.capture(&[3.0; 2], &mut owed);
        shared.ring.pop_all(&mut out);
        assert_eq!(out, [vec![1.0; 6], vec![2.0; 2], vec![0.0; 2], vec![3.0; 2]].concat());
        assert_eq!((owed, shared.dropped.load(Ordering::Relaxed)), (0, 2));
    }

    #[test]
    fn nan_and_infinite_input_records_as_silence() {
        let shared = Shared::new(CaptureRing::new(8));
        let (mut owed, mut out) = (0, Vec::new());
        shared.capture(&[0.5, f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.5], &mut owed);
        shared.ring.pop_all(&mut out);
        assert_eq!(out, [0.5, 0.0, 0.0, 0.0, -0.5]);
    }

    /// Build a cpal configuration range for tests with a 64..1024-frame buffer.
    fn range(channels: u16, min: u32, max: u32, format: cpal::SampleFormat) -> cpal::SupportedStreamConfigRange {
        cpal::SupportedStreamConfigRange::new(channels, min, max, cpal::SupportedBufferSize::Range { min: 64, max: 1024 }, format)
    }

    /// At the chosen rate, input selection prefers the best supported format, then more channels; a rate the device
    /// does not offer returns `None` so the caller can fall back.
    #[test]
    fn input_config_prefers_the_best_format_then_more_channels_at_the_chosen_rate() {
        let configs = [
            range(1, 44_100, 192_000, cpal::SampleFormat::I32),
            range(2, 44_100, 96_000, cpal::SampleFormat::I16),
            range(2, 48_000, 96_000, cpal::SampleFormat::F32),
            range(8, 44_100, 48_000, cpal::SampleFormat::F32),
        ];
        let c = pick_input_config(&configs, 96_000).unwrap();
        assert_eq!((c.sample_rate(), c.channels(), c.sample_format()), (96_000, 2, cpal::SampleFormat::F32));
        let c = pick_input_config(&configs, 48_000).unwrap();
        assert_eq!((c.sample_rate(), c.channels(), c.sample_format()), (48_000, 8, cpal::SampleFormat::F32), "more channels win in the same format");
        assert!(pick_input_config(&configs, 192_001).is_none(), "an unsupported rate falls back to the device default");
    }

    fn recorder(shared: &Arc<Shared>) -> Recorder {
        Recorder {
            shared: Arc::clone(shared),
            monitor: InputRing::new(1, 48_000),
            #[cfg(not(target_os = "freebsd"))]
            _stream: None,
            aux_input: None,
            device_name: "Mic In".into(),
            sample_rate: 48_000,
            take_rate: 48_000,
            channels: 1,
            writer: None,
            seen: (0, Instant::now()),
        }
    }

    #[test]
    fn a_missing_prepared_folder_rolls_back_other_takes_without_recreating_it() {
        let root = std::env::temp_dir().join(format!("soundcraft-missing-prepared-volume-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir(&root).unwrap();
        let healthy = root.join("Vox.wav");
        let gone = root.join("Gone").join("Room.wav");
        let shared = Arc::new(Shared::new(CaptureRing::new(64)));
        let err = recorder(&shared)
            .arm_in_existing_folders(vec![(TrackId(1), vec![0], healthy.clone()), (TrackId(2), vec![0], gone.clone())], ONE_FILE, false)
            .unwrap_err();
        assert!(err.contains("Room.wav"), "{err}");
        assert!(!healthy.exists());
        assert!(!gone.parent().unwrap().exists());
        std::fs::remove_dir(root).unwrap();
    }

    /// A stalled armed input, a panicking callback and a lost device all surface as `Trouble`; a quiet input that is
    /// not recording does not.
    #[test]
    fn a_bug_a_stall_or_a_lost_device_is_trouble() {
        let shared = Arc::new(Shared::new(CaptureRing::new(64)));
        let mut r = recorder(&shared);
        shared.armed.store(true, Ordering::Release);
        assert_eq!(r.trouble(), None);
        r.seen.1 = Instant::now().checked_sub(STALL).unwrap();
        assert_eq!(r.trouble(), Some(Trouble::Device("“Mic In” stopped sending audio".into())));
        shared.guarded(|| {});
        assert_eq!(r.trouble(), None, "it sent again");
        shared.armed.store(false, Ordering::Release);
        r.seen.1 = Instant::now().checked_sub(STALL).unwrap();
        assert_eq!(r.trouble(), None, "a quiet input that isn't recording is fine");
        shared.guarded(|| std::panic::panic_any("a bug in the input"));
        let mut ran = false;
        shared.guarded(|| ran = true);
        assert!(!ran);
        assert_eq!(r.trouble(), Some(Trouble::Device("the audio input hit an internal error (see the log)".into())));
        let gone = Arc::new(Shared::new(CaptureRing::new(64)));
        gone.fault.store(GONE, Ordering::Relaxed);
        assert_eq!(recorder(&gone).trouble(), Some(Trouble::Device("“Mic In” is unavailable".into())));
    }

    #[test]
    fn a_failed_write_is_trouble_while_still_recording() {
        let dir = std::env::temp_dir().join(format!("soundcraft-failed-take-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut take = TakeWriter::create(TrackId(1), vec![0], dir.join("Vox_01.wav"), 48_000, ONE_FILE).unwrap();
        take.file = File::open(&take.path).unwrap();
        let shared = Arc::new(Shared::new(CaptureRing::new(1 << 12)));
        shared.armed.store(true, Ordering::Release);
        let mut r = recorder(&shared);
        let sh = Arc::clone(&shared);
        let writer = std::thread::spawn(move || write_takes(&sh, vec![take], 1));
        shared.capture(&[0.5; 480], &mut 0);
        let trouble = (0..300).find_map(|_| {
            std::thread::sleep(Duration::from_millis(10));
            r.trouble()
        });
        assert!(matches!(&trouble, Some(Trouble::Disk(e)) if e.contains("Vox_01.wav")), "{trouble:?}");
        assert_eq!(r.trouble(), None, "reported once");
        shared.armed.store(false, Ordering::Release);
        assert!(writer.join().unwrap().1.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn takes_stream_into_their_files() {
        let dir = std::env::temp_dir().join(format!("soundcraft-takes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let gtr = TakeWriter::create(TrackId(1), vec![1, 2], dir.join("Gtr_01.wav"), 48_000, ONE_FILE).unwrap();
        let mut vox = TakeWriter::create(TrackId(2), vec![0], dir.join("Vox_01.wav"), 48_000, ONE_FILE).unwrap();
        assert!(TakeWriter::create(TrackId(3), vec![0], dir.join("Vox_01.wav"), 48_000, ONE_FILE).is_err(), "never overwrites a file");
        vox.write(&[0.5; 300], 3);
        vox.write_header();
        vox.write(&[0.25; 150], 3);
        assert_eq!(decode(&dir.join("Vox_01.wav"))[0].len(), 100, "the header covers what it has seen");

        let shared = Arc::new(Shared::new(CaptureRing::new(1 << 16)));
        shared.armed.store(true, Ordering::Release);
        let sh = Arc::clone(&shared);
        let writer = std::thread::spawn(move || write_takes(&sh, vec![gtr, vox], 3));
        let input: Vec<f32> = (0..3 * 4_800).map(|i| i as f32 / 20_000.0).collect();
        let mut owed = 0;
        input.chunks(3 * 480).for_each(|block| shared.capture(block, &mut owed));
        shared.armed.store(false, Ordering::Release);
        let (done, problem) = writer.join().unwrap();
        let channel = |c: usize| input.iter().skip(c).step_by(3).copied().collect::<Vec<f32>>();
        assert_eq!((done.len(), problem), (2, None));
        assert_eq!(decode(&done[0].1), vec![channel(1), channel(2)]);
        assert_eq!(decode(&done[1].1), vec![[vec![0.5; 100], vec![0.25; 50], channel(0)].concat()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stopped_monitoring_policy_leaves_the_saved_recording_equal_to_generated_input() {
        use soundcraft_model::{ChannelFormat, Route, Session, TrackKind};

        const FRAMES: usize = 480;
        let input: Vec<f32> = (0..FRAMES).map(|frame| (frame as f32 * 0.05).sin() * 0.3).collect();
        let folder = std::env::temp_dir().join(format!("soundcraft-monitor-policy-take-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let mut session = Session::default();
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Generated In"));
        let mixer = &mut session.track_mut(track).unwrap().mixer;
        mixer.input = Route::Hardware("In 1".into());
        mixer.record_arm = true;
        let mut mixer = soundcraft_mix::MixEngine::new(48_000.0, FRAMES);
        mixer.input = vec![input.clone()];
        let mut output = vec![vec![0.0; FRAMES]; 2];

        let shared = Arc::new(Shared::new(CaptureRing::new(1024)));
        let mut recorder = recorder(&shared);
        for enabled in [false, true] {
            mixer.monitor_only = true;
            mixer.recording = false;
            mixer.mute_armed_while_stopped = enabled;
            mixer.render(&session, 0, FRAMES, &mut output);
            let audible = output.iter().flatten().any(|sample| sample.abs() > 0.01);
            assert_eq!(audible, !enabled);
            session.track_mut(track).unwrap().mixer.input_monitor = true;
            mixer.render(&session, 0, FRAMES, &mut output);
            assert!(output.iter().flatten().any(|sample| sample.abs() > 0.01));
            session.track_mut(track).unwrap().mixer.input_monitor = false;

            let file = folder.join(format!("Test {enabled}.wav"));
            recorder.arm(vec![(track, vec![0], file.clone())], ONE_FILE).unwrap();
            mixer.monitor_only = false;
            mixer.recording = true;
            shared.capture(&input, &mut 0);
            mixer.render(&session, 0, FRAMES, &mut output);
            assert!(output.iter().flatten().any(|sample| sample.abs() > 0.01));
            assert_eq!(recorder.finish(), (vec![(track, file.clone())], None));
            assert_eq!(decode(&file), std::slice::from_ref(&input));
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn direct_monitoring_suppresses_only_the_monitor_copy_and_still_records_the_input() {
        use soundcraft_model::{ChannelFormat, Route, Session, TrackKind};

        const FRAMES: usize = 480;
        let input: Vec<f32> = (0..FRAMES).map(|frame| (frame as f32 * 0.05).sin() * 0.3).collect();
        let folder = std::env::temp_dir().join(format!("soundcraft-direct-monitor-take-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let mut session = Session::default();
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Direct In"));
        let mixer = &mut session.track_mut(track).unwrap().mixer;
        mixer.input = Route::Hardware("In 1".into());
        mixer.record_arm = true;
        session.edit.set_flag("options.low_latency_monitoring", true);
        let mut mix = soundcraft_mix::MixEngine::new(48_000.0, FRAMES);
        mix.input = vec![input.clone()];
        mix.recording = true;
        let mut output = vec![vec![0.0; FRAMES]; 2];

        let (mut recorder, mut callback) = Recorder::callback_fixture(48_000, 1);
        let file = folder.join("Direct_01.wav");
        recorder.arm(vec![(track, vec![0], file.clone())], ONE_FILE).unwrap();
        callback(&input);
        mix.render(&session, 0, FRAMES, &mut output);
        let peak = output.iter().flatten().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
        assert!(peak < 1e-6, "hardware-direct monitoring leaves the software mix silent");
        assert_eq!(recorder.finish(), (vec![(track, file.clone())], None));
        assert_eq!(decode(&file), std::slice::from_ref(&input), "the input callback still wrote the take");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn independent_monitor_levels_leave_callback_captured_pcm_unchanged() {
        use soundcraft_model::{ChannelFormat, Route, Session, TrackKind};

        const FRAMES: usize = 480;
        let input: Vec<f32> = (0..FRAMES).map(|frame| (frame as f32 * 0.05).sin() * 0.3).collect();
        let folder = std::env::temp_dir().join(format!("soundcraft-monitor-levels-take-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let mut session = Session::default();
        let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Generated In"));
        session.track_mut(track).unwrap().mixer.input = Route::Hardware("In 1".into());
        session.track_mut(track).unwrap().mixer.record_arm = true;
        session.edit.values.insert(format!("monitor.playback.{}", track.0), -6.0);
        session.edit.values.insert(format!("monitor.record.{}", track.0), -24.0);
        let mut mixer = soundcraft_mix::MixEngine::new(48_000.0, FRAMES);
        mixer.input = vec![input.clone()];
        mixer.recording = true;
        let mut output = vec![vec![0.0; FRAMES]; 2];

        let (mut recorder, mut callback) = Recorder::callback_fixture(48_000, 1);
        let file = folder.join("Vox_01.wav");
        recorder.arm(vec![(track, vec![0], file.clone())], ONE_FILE).unwrap();
        callback(&input);
        mixer.render(&session, 0, FRAMES, &mut output);
        let peak = output.iter().flatten().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
        assert!(
            peak > 0.0 && peak < input.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs())) * 0.1,
            "the record monitor level trims the mix"
        );

        assert_eq!(recorder.finish(), (vec![(track, file.clone())], None));
        assert_eq!(decode(&file), std::slice::from_ref(&input), "the callback capture keeps the input PCM");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn float_aiff_and_wav_take_files_checkpoint_and_split_on_whole_frames() {
        let dir = std::env::temp_dir().join(format!("soundcraft-take-container-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let input = [0.25, -0.5, 1.5, -0.75, 0.0, 0.5, -1.25, 0.75];
        for (format, magic, container) in
            [(RecordingFormat::Wav, b"RIFF", craft_audio::Container::Wav), (RecordingFormat::Aiff, b"FORM", craft_audio::Container::Aiff)]
        {
            let path = dir.join(format!("Keys.01.{}", format.extension()));
            let files = TakeFiles { samples: 6, part };
            let mut take = TakeWriter::create(TrackId(1), vec![1, 0], path.clone(), 48_000, files).unwrap();
            take.write(&input[..4], 2);
            take.write_header();
            let checkpoint = std::fs::read(&path).unwrap();
            assert_eq!(&checkpoint[..4], magic);
            let (info, audio) = craft_audio::decode(&checkpoint, None).unwrap();
            assert_eq!((info.container, info.sample_format, info.frames), (container, craft_audio::SampleFormat::Float32, 2));
            assert_eq!(audio.channels, [vec![-0.5, -0.75], vec![0.25, 1.5]]);

            let shared = Shared::new(CaptureRing::new(16));
            shared.capture(&input[4..], &mut 0);
            let (done, problem) = write_takes(&shared, vec![take], 2);
            assert_eq!(problem, None);
            assert_eq!(done, [(TrackId(1), path.clone()), (TrackId(1), part(&path, 2))]);
            assert_eq!(decode(&done[0].1), [vec![-0.5, -0.75, 0.5], vec![0.25, 1.5, 0.0]]);
            assert_eq!(decode(&done[1].1), [vec![0.75], vec![-1.25]]);
        }
        let header = TakeHeader::new(RecordingFormat::Aiff, 48_000, 2).unwrap();
        assert!(header.bytes(header.frame_limit()).is_ok());
        assert!(header.bytes(header.frame_limit() + 1).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn split_take_streams_distinct_channels_and_preserves_a_completed_part_on_failure() {
        let dir = std::env::temp_dir().join(format!("soundcraft-split-capture-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let base = dir.join("Stereo_01.wav");
        let files = TakeFiles { samples: 4, part };
        let setup = TakeWriterSetup { rate: 48_000, files, split_mono: true, create_parent: true };
        let mut writers = Vec::new();
        create_take_writers(&mut writers, TrackId(1), vec![0, 1], base, setup).unwrap();
        let left = writers[0].path.clone();
        let right = writers[1].path.clone();
        let occupied = part(&right, 2);
        std::fs::write(&occupied, b"unrelated file").unwrap();
        let shared = Shared::new(CaptureRing::new(16));
        shared.capture(&[0.25, -0.75, 0.5, -0.25, 0.125, -0.375], &mut 0);
        let (done, problem) = write_takes(&shared, writers, 2);
        assert!(problem.is_some_and(|error| error.contains("Stereo_01.R-2.wav")));
        assert!(done.iter().any(|(_, path)| path == &left));
        assert!(done.iter().any(|(_, path)| path == &right));
        assert_eq!(decode(&left), [vec![0.25, 0.5]]);
        assert_eq!(decode(&right), [vec![-0.75, -0.25]]);
        assert_eq!(std::fs::read(occupied).unwrap(), b"unrelated file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_channel_the_device_does_not_have_is_recorded_as_digital_silence() {
        // A track with no input records `usize::MAX`, a channel no device has.
        let dir = std::env::temp_dir().join(format!("soundcraft-silent-take-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut take = TakeWriter::create(TrackId(1), vec![usize::MAX, 0], dir.join("Vox_01.wav"), 48_000, ONE_FILE).unwrap();
        take.write(&[0.25; 200], 2);
        take.write_header();
        assert_eq!(decode(&dir.join("Vox_01.wav")), vec![vec![0.0; 100], vec![0.25; 100]]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Files of 100 stereo or 200 mono frames: blocks that straddle a file's end are split there.
    #[test]
    fn a_take_that_fills_its_file_goes_on_in_the_next() {
        let dir = std::env::temp_dir().join(format!("soundcraft-take-parts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let files = TakeFiles { samples: 200, part };
        let gtr = TakeWriter::create(TrackId(1), vec![1, 2], dir.join("Gtr_01.wav"), 48_000, files).unwrap();
        let vox = TakeWriter::create(TrackId(2), vec![0], dir.join("Vox_01.wav"), 48_000, files).unwrap();
        let live = Arc::clone(&gtr.live);
        let shared = Arc::new(Shared::new(CaptureRing::new(1 << 12)));
        shared.armed.store(true, Ordering::Release);
        let sh = Arc::clone(&shared);
        let writer = std::thread::spawn(move || write_takes(&sh, vec![gtr, vox], 3));
        let input: Vec<f32> = (0..3 * 250).map(|i| i as f32).collect();
        input.chunks(3 * 45).for_each(|block| shared.capture(block, &mut 0));
        shared.armed.store(false, Ordering::Release);
        let (done, problem) = writer.join().unwrap();
        assert_eq!(problem, None);
        let names: Vec<_> = done.iter().map(|(id, p)| (id.0, p.file_name().unwrap().to_string_lossy().into_owned())).collect();
        assert_eq!(
            names,
            [(1, "Gtr_01.wav"), (1, "Gtr_01-2.wav"), (1, "Gtr_01-3.wav"), (2, "Vox_01.wav"), (2, "Vox_01-2.wav")].map(|(i, n)| (i, n.into()))
        );
        let decoded: Vec<_> = done.iter().map(|(_, p)| decode(p)).collect();
        assert_eq!(decoded.iter().map(|d| d[0].len()).collect::<Vec<_>>(), [100, 100, 50, 200, 50]);
        let channel = |c: usize| input.iter().skip(c).step_by(3).copied().collect::<Vec<f32>>();
        let joined = |files: &[Vec<Vec<f32>>], c: usize| files.iter().flat_map(|d| d[c].clone()).collect::<Vec<f32>>();
        assert_eq!((joined(&decoded[..3], 0), joined(&decoded[..3], 1)), (channel(1), channel(2)), "every frame, in order");
        assert_eq!(joined(&decoded[3..], 0), channel(0));
        let live = live.lock().unwrap().clone();
        assert_eq!(live[0], [(1.0, 382.0), (385.0, 748.0)], "the live take runs on across the files");

        // A take that ends just as its file fills makes no empty file after it.
        let mut bass = TakeWriter::create(TrackId(3), vec![0], dir.join("Bass_01.wav"), 48_000, TakeFiles { samples: 100, part }).unwrap();
        bass.write(&[0.5; 300], 3);
        assert!(bass.full.is_empty() && !part(&bass.path, 2).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A take whose next file can't be made (one is there by that name) stops with the error and
    /// keeps the full file as it was, header included; the file in the way is left alone.
    #[test]
    fn a_take_whose_next_file_cannot_be_made_stops_there() {
        let dir = std::env::temp_dir().join(format!("soundcraft-take-part-taken-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let vox = TakeWriter::create(TrackId(1), vec![0], dir.join("Vox_01.wav"), 48_000, TakeFiles { samples: 100, part }).unwrap();
        std::fs::write(dir.join("Vox_01-2.wav"), b"someone else's").unwrap();
        let shared = Arc::new(Shared::new(CaptureRing::new(1 << 12)));
        shared.armed.store(true, Ordering::Release);
        let sh = Arc::clone(&shared);
        let writer = std::thread::spawn(move || write_takes(&sh, vec![vox], 1));
        [[0.25; 150].as_slice(), &[0.5; 10]].into_iter().for_each(|block| shared.capture(block, &mut 0));
        shared.armed.store(false, Ordering::Release);
        let (done, problem) = writer.join().unwrap();
        // the full first file is placed, the problem names the file that couldn't be made
        assert_eq!(done, [(TrackId(1), dir.join("Vox_01.wav"))]);
        assert!(problem.as_deref().is_some_and(|e| e.contains("Vox_01-2.wav")), "{problem:?}");
        assert!(shared.failed.lock().unwrap().as_deref().is_some_and(|e| e.contains("Vox_01-2.wav")), "reported while recording");
        assert_eq!(decode(&dir.join("Vox_01.wav")), [vec![0.25; 100]]);
        assert_eq!(std::fs::read(dir.join("Vox_01-2.wav")).unwrap(), b"someone else's");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_take_sums_itself_up_for_drawing_while_it_records() {
        let dir = std::env::temp_dir().join(format!("soundcraft-live-take-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut take = TakeWriter::create(TrackId(4), vec![2, 0], dir.join("Gtr_01.wav"), 48_000, ONE_FILE).unwrap();
        let input: Vec<f32> = (0..300).flat_map(|f| [f as f32, -1.0, -(f as f32)]).collect();
        take.write(&input[..3 * 100], 3);
        take.write(&input[3 * 100..], 3);
        let live = take.live.lock().unwrap().clone();
        assert_eq!(live, [[(-127.0, 0.0), (-255.0, -128.0), (-299.0, -256.0)], [(0.0, 127.0), (128.0, 255.0), (256.0, 299.0)]]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Ring state behind the lock: interleaved input frames at the input device's rate, plus the
/// fractional read position (in input frames) of the next output sample.
struct RingState {
    data: std::collections::VecDeque<f32>,
    phase: f64,
}

/// A small interleaved FIFO from the input callback to the output callback, for input
/// monitoring. Both sides only `try_lock`; it holds at most ~0.5 s and drops the oldest frames.
/// The input device may run at a different rate than the session, so the reader converts
/// rates with linear interpolation (cheap, allocation-free, fine for monitoring).
pub struct InputRing {
    state: Mutex<RingState>,
    pub channels: std::sync::atomic::AtomicUsize,
    /// Input device sample rate in Hz (0 when unknown, which reads as "same as the session").
    rate: u32,
    /// Most samples kept: half a second of input, or 24 000 frames when the rate is unknown.
    cap: usize,
}

impl InputRing {
    pub fn new(channels: usize, rate: u32) -> Arc<InputRing> {
        let ch = channels.max(1);
        let frames = if rate == 0 { 24_000 } else { rate as usize / 2 };
        Arc::new(InputRing {
            state: Mutex::new(RingState { data: std::collections::VecDeque::with_capacity(rate.max(48_000) as usize * ch), phase: 0.0 }),
            channels: std::sync::atomic::AtomicUsize::new(ch),
            rate,
            cap: frames * ch,
        })
    }

    pub fn push(&self, samples: &[f32]) {
        if let Ok(mut s) = self.state.try_lock() {
            s.data.extend(samples.iter().copied().map(finite));
            while s.data.len() > self.cap {
                s.data.pop_front();
            }
        }
    }

    /// Fill `out` (planar, at `session_rate`) with up to `frames` frames, converting from the
    /// input rate. Missing frames are silence.
    pub fn pop_into(&self, out: &mut [Vec<f32>], frames: usize, session_rate: u32) {
        let ch = self.channels.load(Ordering::Relaxed).max(1);
        for c in out.iter_mut() {
            c.iter_mut().take(frames).for_each(|x| *x = 0.0);
        }
        let Ok(mut s) = self.state.try_lock() else { return };
        // Input frames consumed per output frame.
        let step = if self.rate == 0 || session_rate == 0 { 1.0 } else { f64::from(self.rate) / f64::from(session_rate) };
        for f in 0..frames {
            // Drop input frames we have moved past; keep the one at `phase` and the next one.
            while s.phase >= 1.0 && s.data.len() >= 2 * ch {
                s.data.drain(..ch);
                s.phase -= 1.0;
            }
            if s.phase >= 1.0 || s.data.len() < 2 * ch {
                break;
            }
            let fr = s.phase as f32;
            for c in 0..ch {
                let a = s.data.get(c).copied().unwrap_or(0.0);
                let b = s.data.get(ch + c).copied().unwrap_or(a);
                if let Some(x) = out.get_mut(c).and_then(|o| o.get_mut(f)) {
                    *x = a + (b - a) * fr;
                }
            }
            s.phase += step;
        }
    }
}

#[cfg(test)]
mod ring_tests {
    use super::InputRing;

    /// A 1 kHz sine recorded at 16 kHz must come out as a 1 kHz sine at 48 kHz, across calls.
    #[test]
    fn monitor_converts_input_rate_to_session_rate() {
        let ring = InputRing::new(1, 16_000);
        let input: Vec<f32> = (0..4_000).map(|i| (2.0 * std::f64::consts::PI * 1_000.0 * f64::from(i) / 16_000.0).sin() as f32).collect();
        ring.push(&input);
        let mut out = vec![vec![0.0f32; 48]];
        let mut k = 0usize;
        for _ in 0..10 {
            ring.pop_into(&mut out, 48, 48_000);
            for v in &out[0] {
                let want = (2.0 * std::f64::consts::PI * 1_000.0 * k as f64 / 48_000.0).sin() as f32;
                assert!((v - want).abs() < 0.05, "sample {k}: got {v}, want {want}");
                k += 1;
            }
        }
    }

    /// Input faster than the session (96 kHz into 48 kHz): every other frame is read, in order.
    #[test]
    fn monitor_decimates_when_input_is_faster() {
        let ring = InputRing::new(1, 96_000);
        let input: Vec<f32> = (0..1_000).map(|i| i as f32).collect();
        ring.push(&input);
        let mut out = vec![vec![0.0f32; 100]];
        ring.pop_into(&mut out, 100, 48_000);
        for (k, v) in out[0].iter().enumerate() {
            assert_eq!(*v, (2 * k) as f32, "output {k}");
        }
    }

    /// Same rate: samples pass through unchanged.
    #[test]
    fn monitor_passes_through_at_equal_rates() {
        let ring = InputRing::new(2, 48_000);
        let input: Vec<f32> = (0..200).map(|i| i as f32).collect();
        ring.push(&input);
        let mut out = vec![vec![0.0f32; 50], vec![0.0f32; 50]];
        ring.pop_into(&mut out, 50, 48_000);
        assert_eq!(out[0][0], 0.0);
        assert_eq!(out[1][0], 1.0);
        assert_eq!(out[0][49], 98.0);
    }

    /// Nothing buffered: silence, not stale data.
    #[test]
    fn monitor_underrun_is_silence() {
        let ring = InputRing::new(1, 16_000);
        let mut out = vec![vec![1.0f32; 16]];
        ring.pop_into(&mut out, 16, 48_000);
        assert!(out[0].iter().all(|v| *v == 0.0));
    }

    /// NaN and infinities from the device monitor as silence.
    #[test]
    fn monitor_silences_nan_and_infinite_input() {
        let ring = InputRing::new(1, 48_000);
        ring.push(&[0.5, f32::NAN, f32::INFINITY, -0.5, 0.0, 0.0, 0.0, 0.0]);
        let mut out = vec![vec![1.0f32; 4]];
        ring.pop_into(&mut out, 4, 48_000);
        assert_eq!(out[0], [0.5, 0.0, 0.0, -0.5]);
    }
}
