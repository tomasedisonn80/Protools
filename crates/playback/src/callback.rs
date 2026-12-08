use super::{
    Arc, AtomicBool, AtomicU32, BLOCK, BTreeMap, Cmd, HashMap, HashSet, MAX_CHANNELS, MeterSnapshot, MixEngine, OLD_SESSIONS, Ordering,
    OutputTrouble, PlaySpan, Plugin, PluginEditor, PluginStateReader, PluginStates, PreparedInstance, Range, Receiver, Samples, Sender, Session,
    Shared, SyncSender, TrackId, devices, itu_stereo_fold, main_channels, midi, record, sync_channel,
};
use soundcraft_mix::{AuditionEvent, LiveMidi, has_midi_thru, midi_port_bit};
use soundcraft_model::meter_timing::MeterTiming;
use soundcraft_model::{
    MidiInput, Speaker,
    audio_pull::AudioPull,
    clock_override::ClockOverride,
    renderer_monitor::{Downmix, Profile},
};

use crate::audition::Audition;
use crate::binaural::Binaural;
use crate::midi_output::Timing;

/// How the audio output is doing, for the UI.
#[derive(Default)]
pub(crate) struct Fault {
    /// A block panicked: output stays silent from then on.
    failed: AtomicBool,
    /// The device went away or the stream was invalidated: only a reconnect can restore audio.
    pub(crate) gone: AtomicBool,
    /// Blocks so far, to tell a device that stopped asking for audio.
    pub(crate) beats: std::sync::atomic::AtomicU64,
    /// The UI has been told.
    reported: AtomicBool,
    /// Underruns the device reported, callbacks that overran their buffer period, and the worst
    /// callback's share of its buffer time (‰), since the stream opened or the last
    /// [`Player::take_health`], and the device callbacks in that time.
    xruns: std::sync::atomic::AtomicU64,
    late_callbacks: std::sync::atomic::AtomicU64,
    worst_load: AtomicU32,
    callbacks: std::sync::atomic::AtomicU64,
}

/// How the realtime audio path keeps up, for the UI and for stress tests: since the output
/// opened, or since the last [`Player::take_health`].
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize)]
pub struct AudioHealth {
    /// Device callbacks (none for the silent clock).
    pub callbacks: u64,
    /// Underruns (dropouts) the device reported.
    pub xruns: u64,
    /// Callbacks that overran their buffer period. Not every one is an audible gap, and the
    /// device may report the same overrun as an xrun too (CoreAudio does).
    pub late_callbacks: u64,
    /// The slowest callback's render time as a share of its buffer period, to 0.001 (1.0 = it
    /// overran).
    pub worst_load: f64,
}

impl Fault {
    /// What stopped the output, once.
    pub(crate) fn trouble(&self, stalled: bool) -> Option<OutputTrouble> {
        let trouble = if self.failed.load(Ordering::Relaxed) {
            OutputTrouble::Bug
        } else if self.gone.load(Ordering::Relaxed) {
            OutputTrouble::Gone
        } else if stalled {
            OutputTrouble::Stalled
        } else {
            return None;
        };
        (!self.reported.swap(true, Ordering::Relaxed)).then_some(trouble)
    }

    /// A device callback rendered `frames` at `rate` in `took`. Lock-free and allocation-free.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn note_callback(&self, took: std::time::Duration, frames: usize, rate: f64) {
        self.callbacks.fetch_add(1, Ordering::Relaxed);
        if frames == 0 || rate <= 0.0 {
            return;
        }
        let load = took.as_secs_f64() * rate / frames as f64;
        if load > 1.0 {
            self.late_callbacks.fetch_add(1, Ordering::Relaxed);
        }
        self.worst_load.fetch_max((load * 1000.0).min(f64::from(u32::MAX)) as u32, Ordering::Relaxed);
    }

    /// The stream reported an error (on the audio thread or another). A lost stream is recorded
    /// as gone; a transient xrun is counted and the stream keeps playing.
    pub(crate) fn note_stream_error(&self, e: &cpal::Error) {
        if devices::stream_lost(e) {
            self.gone.store(true, Ordering::Relaxed);
        } else if e.kind() == cpal::ErrorKind::Xrun {
            self.xruns.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub(crate) fn health(&self) -> AudioHealth {
        AudioHealth {
            callbacks: self.callbacks.load(Ordering::Relaxed),
            xruns: self.xruns.load(Ordering::Relaxed),
            late_callbacks: self.late_callbacks.load(Ordering::Relaxed),
            worst_load: f64::from(self.worst_load.load(Ordering::Relaxed)) / 1000.0,
        }
    }

    /// The health so far, counting afresh from here: each counter is swapped for zero, so an
    /// event the callback records meanwhile lands in this reading or the next, never in neither.
    pub(crate) fn take_health(&self) -> AudioHealth {
        AudioHealth {
            callbacks: self.callbacks.swap(0, Ordering::Relaxed),
            xruns: self.xruns.swap(0, Ordering::Relaxed),
            late_callbacks: self.late_callbacks.swap(0, Ordering::Relaxed),
            worst_load: f64::from(self.worst_load.swap(0, Ordering::Relaxed)) / 1000.0,
        }
    }
}

/// How long a playing output may go without a block before it counts as stalled.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const STALL: std::time::Duration = std::time::Duration::from_secs(2);

/// True once the block count `beats` has stood still for `STALL` while playing; `seen` is the
/// count last seen and since when.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn stalled(seen: &mut Option<(u64, std::time::Instant)>, beats: u64, playing: bool) -> bool {
    match *seen {
        Some((b, since)) if playing && b == beats => since.elapsed() >= STALL,
        _ => {
            *seen = Some((beats, std::time::Instant::now()));
            false
        }
    }
}

/// Fill one block with `fill`. If it panics, the block and every later one are silent and the
/// transport stops, rather than the panic taking the app down.
pub(crate) fn guarded_block(fault: &Fault, shared: &Shared, out: &mut [f32], fill: impl FnOnce(&mut [f32])) {
    fault.beats.fetch_add(1, Ordering::Relaxed);
    if fault.failed.load(Ordering::Relaxed) || std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| fill(out))).is_err() {
        fault.failed.store(true, Ordering::Relaxed);
        shared.playing.store(false, Ordering::Relaxed);
        shared.waiting_for_midi_note.store(false, Ordering::Release);
        out.fill(0.0);
    }
}

#[derive(Default)]
struct NoteAudition {
    note: Option<AuditionEvent>,
    stopping: Option<AuditionEvent>,
    started: bool,
    remaining: usize,
}

impl NoteAudition {
    fn replace(&mut self, note: Option<AuditionEvent>, rate: u32) {
        if self.started {
            self.stopping = self.note.map(|event| AuditionEvent { velocity: 0, ..event });
        }
        self.note = note;
        self.started = false;
        self.remaining = (rate / 8).max(1) as usize;
    }

    fn active(&self) -> bool {
        self.note.is_some() || self.stopping.is_some()
    }

    fn block(&mut self, frames: usize, rate: u32) -> [Option<AuditionEvent>; 2] {
        if self.started && self.remaining == 0 {
            self.replace(None, rate);
        }
        let stop = self.stopping.take();
        let start = self.note.filter(|_| !self.started);
        self.started = self.note.is_some();
        self.remaining = self.remaining.saturating_sub(frames);
        [stop, start]
    }
}

#[cfg(test)]
#[test]
fn callback_releases_audition_before_retargeting_and_after_timeout() {
    let mut audition = NoteAudition::default();
    let first = AuditionEvent { track: TrackId(4), pitch: 64, velocity: 91 };
    let second = AuditionEvent { track: TrackId(4), pitch: 67, velocity: 91 };
    audition.replace(Some(first), 48_000);
    assert_eq!(audition.block(480, 48_000), [None, Some(first)]);
    audition.replace(Some(second), 48_000);
    assert_eq!(audition.block(480, 48_000), [Some(AuditionEvent { velocity: 0, ..first }), Some(second)]);
    for _ in 0..12 {
        assert_eq!(audition.block(480, 48_000), [None, None]);
    }
    assert_eq!(audition.block(480, 48_000), [Some(AuditionEvent { velocity: 0, ..second }), None]);
    for _ in 0..25 {
        audition.block(480, 48_000);
    }
    assert!(!audition.active());
}

/// State owned by the audio callback.
pub(crate) struct AudioState {
    rx: Receiver<Cmd>,
    pub(crate) shared: Arc<Shared>,
    pub(crate) session: Arc<Session>,
    pub(crate) mix: MixEngine,
    pos: Samples,
    local_playback: Option<AudioPull>,
    picture_pos: f64,
    playing: bool,
    end: Option<Samples>,
    looped: Option<Range>,
    audition: Option<Audition>,
    /// Rendered frames waiting to be consumed (planar, main channels) and the fractional read index.
    pending: Vec<Vec<f32>>,
    pending_hardware: bool,
    /// Trim and downmix of the project audio on this monitor.
    monitor: MonitorGains,
    binaural: Binaural,
    pub(crate) pending_len: usize,
    read: f64,
    pub(crate) device_rate: f64,
    input: Option<Arc<record::InputRing>>,
    routed_capture: Option<record::RoutedCapture>,
    track_punches: Vec<(TrackId, record::RoutedCapture)>,
    recording: bool,
    scrub: Option<Arc<super::scrub::ScrubOutput>>,
    note_audition: NoteAudition,
    midi: Option<Arc<midi::MidiFeed>>,
    programs: crate::program_output::Timeline,
    external_monitor: Option<crate::external_monitor::Route>,
    initial_programs: bool,
    /// A stopped record pass whose first accepted note will start playback.
    waiting_for_midi_note: Option<WaitingForMidi>,
    /// The head of the MIDI queue popped just as the first-note wait request was sent.
    midi_before_wait: Option<(i64, LiveMidi)>,
    /// Live MIDI events of this callback not played yet: frames (session rate) until each is due.
    midi_pending: Vec<(i64, LiveMidi)>,
    /// The delay every live event gets so that all keep their spacing: one callback (frames).
    midi_delay: i64,
    /// Ports ([`midi_port_bit`]) that lost events and still have to let go of their notes in
    /// the engine: it is told with the next block it renders.
    midi_lost: u64,
    /// For each port (by the place of its bit in `midi_lost`), the time up to which its losses
    /// were dealt with at their mark in the queue: the port's flag for the same loss, seen a
    /// callback later, is not a second loss.
    midi_loss_seen: [i64; 64],
    /// For each port, the time of the last loss that was dealt with from the port's flag (and
    /// written to the take from it): the mark of that same loss, which gets into the queue only
    /// with the next event, is not a second loss.
    midi_flag_seen: [i64; 64],
    /// The transport speed of the last callback: the playhead moved at it while the events the
    /// next callback takes were arriving.
    midi_speed: f64,
    clock_running: [Option<u64>; 4],
    timecode_output: crate::timecode_output::Schedule,
    linear_timecode: crate::linear_timecode::Encoder,
    pub(crate) clock_playback_delay: u64,
    pub(crate) primary_output_width: Option<usize>,
    /// Times loop recording went back to the start of the loop since the take was last written
    /// to. A short loop goes round several times in one callback.
    midi_wraps: u32,
    /// The record pass a command of this callback ended, to be confirmed once the MIDI that
    /// arrived up to that command is written down.
    midi_ended: Option<u64>,
    /// The transport stopped while a record pass ran. The pass goes on until the command that
    /// ends it (the UI sends the two one after the other, and they may reach two callbacks):
    /// what arrived before the stop is still written down. The value is the time up to which
    /// that holds, which is when the transport stopped (after playback ran to its end by itself
    /// the UI ends the pass only when it notices; for a Stop it gives the time itself, a little
    /// earlier). The ages of the pass's last events are counted up to then.
    midi_stopped: Option<i64>,
    /// A command of this callback started a pass that the UI had begun while the transport was
    /// running: should the pass also end in this callback, its last read of the queue still
    /// counts from when it began.
    midi_started: bool,
    /// Called between taking the MIDI in and reading the commands, for tests of what arrives
    /// right there.
    #[cfg(test)]
    pub(crate) before_commands: Option<Box<dyn FnMut() + Send>>,
    /// Called after the callback has looked at the state of the pass and before it takes the
    /// MIDI in, for tests of what happens right there.
    #[cfg(test)]
    pub(crate) before_capture: Option<Box<dyn FnMut() + Send>>,
    /// Retired plugin instances go back to the UI thread to be dropped there.
    garbage: Sender<Vec<Box<dyn Plugin>>>,
    old_sessions: Option<SyncSender<Arc<Session>>>,
    /// Meters of blocks rendered while the UI held the shared snapshot (`try_lock` failed), so
    /// their peaks reach it with the next block instead of being lost.
    pub(crate) unsent: MeterSnapshot,
    meter_timing: MeterTiming,
    reset_meter_timing: MeterTiming,
    loudness: super::loudness::Measurement,
    /// Session playback monitor ramp as remaining and total device frames.
    monitor_start_fade: (u32, u32),
    /// Deleted tracks still to drop from the shared snapshot (it was locked when they went).
    forget_shared: Vec<TrackId>,
}

struct WaitingForMidi {
    span: PlaySpan,
    /// The capture targets at arm time, even if a later edit changes routing before the note.
    session: Arc<Session>,
}

/// Live MIDI events one device callback can take in. More than that in one callback counts as
/// lost input for the ports concerned (see `take_midi`).
pub(crate) const MIDI_EVENTS: usize = 256;

fn new_engine(sr: f32) -> MixEngine {
    let mut m = MixEngine::new(sr, BLOCK);
    m.midi = Vec::with_capacity(MIDI_EVENTS);
    m.set_external_instances(true);
    m.metronome = true;
    m
}

impl AudioState {
    pub(crate) fn new(
        rx: Receiver<Cmd>,
        shared: Arc<Shared>,
        session: Arc<Session>,
        device_rate: f64,
        garbage: Sender<Vec<Box<dyn Plugin>>>,
    ) -> Self {
        let sr = session.sample_rate.as_f64() as f32;
        let nch = main_channels(&session);
        let monitor = MonitorGains::new(&session);
        let mut binaural = Binaural::new();
        if monitor.downmix == Downmix::Binaural {
            binaural.configure(monitor.format, device_rate, Default::default());
        }
        AudioState {
            garbage,
            old_sessions: None,
            monitor,
            binaural,
            rx,
            shared,
            mix: new_engine(sr),
            loudness: super::loudness::Measurement::new(sr, session.main_format()),
            session,
            pos: 0,
            local_playback: None,
            picture_pos: 0.0,
            playing: false,
            end: None,
            looped: None,
            audition: None,
            pending: vec![vec![0.0; BLOCK]; nch],
            pending_hardware: false,
            pending_len: 0,
            read: 0.0,
            device_rate,
            input: None,
            routed_capture: None,
            track_punches: Vec::with_capacity(crate::MAX_TRACK_PUNCHES),
            recording: false,
            scrub: None,
            note_audition: NoteAudition::default(),
            midi: None,
            programs: Default::default(),
            external_monitor: None,
            initial_programs: false,
            waiting_for_midi_note: None,
            midi_before_wait: None,
            midi_pending: Vec::with_capacity(MIDI_EVENTS),
            midi_delay: 0,
            midi_lost: 0,
            midi_loss_seen: [i64::MIN; 64],
            midi_flag_seen: [i64::MIN; 64],
            midi_speed: 1.0,
            clock_running: [None; 4],
            timecode_output: Default::default(),
            linear_timecode: Default::default(),
            clock_playback_delay: 0,
            primary_output_width: None,
            midi_wraps: 0,
            midi_ended: None,
            midi_stopped: None,
            midi_started: false,
            #[cfg(test)]
            before_commands: None,
            #[cfg(test)]
            before_capture: None,
            unsent: MeterSnapshot::default(),
            meter_timing: MeterTiming::default(),
            reset_meter_timing: MeterTiming::default(),
            monitor_start_fade: (0, 0),
            forget_shared: Vec::new(),
        }
    }

    fn drain(&mut self) {
        let mut changed = false;
        let mut reset_position_or_processing = false;
        while let Ok(c) = self.rx.try_recv() {
            match c {
                Cmd::Input(r) => self.input = r,
                Cmd::RoutedCapture(capture) => self.routed_capture = capture,
                Cmd::TrackPunch(track, capture) => {
                    if let Some(index) = self.track_punches.iter().position(|(id, _)| *id == track) {
                        self.track_punches.swap_remove(index);
                    }
                    if let Some(capture) = capture
                        && self.track_punches.len() < self.track_punches.capacity()
                    {
                        self.track_punches.push((track, capture));
                    }
                }
                Cmd::ScrubOutput(output) => self.scrub = Some(output),
                Cmd::Midi(f) => {
                    self.mix.midi_ports = Some(Arc::clone(f.ports()));
                    self.midi = Some(f);
                    // Another feed: releases of what is held now would never come.
                    self.midi_pending.clear();
                    self.midi_before_wait = None;
                    self.midi_lost = u64::MAX;
                    // Its times are on its own clock.
                    self.midi_loss_seen = [i64::MIN; 64];
                    self.midi_flag_seen = [i64::MIN; 64];
                }
                Cmd::NoteAudition(note) => {
                    let note = note.filter(|event| {
                        !self.playing
                            && !self.recording
                            && self.session.track(event.track).is_some_and(|track| track.instrument.is_some() && !track.inactive)
                    });
                    self.note_audition.replace(note, self.session.sample_rate.hz());
                }
                Cmd::Forget(gone) => {
                    self.unsent.forget(&gone);
                    if self.forget_shared.is_empty() {
                        self.forget_shared = gone;
                    } else {
                        self.forget_shared.extend_from_slice(&gone);
                    }
                    self.forget_meters();
                }
                Cmd::Recording(r, pass) => {
                    self.recording = r;
                    if r {
                        self.local_playback = None;
                    }
                    if !r {
                        self.cancel_midi_wait();
                    }
                    self.midi_wraps = 0;
                    self.midi_stopped = None;
                    // The pass has begun here: its start is no longer waited for.
                    if r && let Some(feed) = &self.midi {
                        self.midi_started = self.playing && feed.begin_pending();
                        feed.pass_begun();
                    }
                    // The UI thread waits for this pass before it builds the clips. It is told
                    // once the callback has also taken what arrived since it last looked at the
                    // MIDI queue (see `fill`).
                    if !r && pass != 0 {
                        self.midi_ended = Some(self.midi_ended.map_or(pass, |p| p.max(pass)));
                    }
                }
                Cmd::Session(s, instances, programs, monitor, tracking_dsp) => {
                    changed = true;
                    self.programs = programs;
                    self.replace_external_monitor(monitor);
                    self.loudness.configure(s.sample_rate.as_f64() as f32, s.main_format());
                    if self.audition.as_ref().is_some_and(|audition| !audition.survives(&self.session, &s)) {
                        self.audition = None;
                    }
                    if (s.sample_rate.as_f64() - self.session.sample_rate.as_f64()).abs() > 0.5 {
                        let mut old = std::mem::replace(&mut self.mix, new_engine(s.sample_rate.as_f64() as f32));
                        let _ = self.garbage.send(old.drain_plugins());
                        self.mix.midi_ports = self.midi.as_ref().map(|f| Arc::clone(f.ports()));
                        self.note_audition = NoteAudition::default();
                    } else if self.playing {
                        self.mix.refresh_midi_clip_rtp(&self.session, &s, self.pos);
                    }
                    self.mix.adopt(instances);
                    if let Some(prepared) = tracking_dsp {
                        self.mix.install_tracking_dsp(prepared);
                    }
                    // The main format changed (a document edit, not steady state): resize.
                    let nch = main_channels(&s);
                    if self.pending.len() != nch {
                        self.pending = vec![vec![0.0; BLOCK]; nch];
                        self.pending_len = 0;
                        self.read = 0.0;
                    }
                    let monitor = MonitorGains::new(&s);
                    if monitor.downmix == Downmix::Binaural
                        && (self.monitor.downmix != monitor.downmix || self.monitor.format != monitor.format || self.monitor.bus != monitor.bus)
                    {
                        self.binaural.configure(monitor.format, self.device_rate, self.binaural.profile);
                    }
                    self.monitor = monitor;
                    let old = std::mem::replace(&mut self.session, s);
                    if let Some(tx) = &self.old_sessions {
                        let _ = tx.try_send(old);
                    }
                }
                Cmd::OldSessions(tx) => self.old_sessions = Some(tx),
                Cmd::Play { from, end, looped } => {
                    self.start_play(PlaySpan { from, end, looped }, 0);
                    self.cancel_midi_wait();
                }
                Cmd::PlayWithMonitorFade(span, frames) => {
                    self.start_play(span, frames);
                    self.cancel_midi_wait();
                }
                Cmd::PlayLocal(span, pull, frames) => {
                    self.start_play(span, frames);
                    self.local_playback = Some(pull);
                    self.cancel_midi_wait();
                }
                Cmd::PlayOnMidi(span) => {
                    self.pos = span.from;
                    self.shared.position.store(span.from, Ordering::Relaxed);
                    self.recording = true;
                    self.cancel_midi_wait();
                    self.waiting_for_midi_note = Some(WaitingForMidi { span, session: Arc::clone(&self.session) });
                    self.shared.waiting_for_midi_note.store(true, Ordering::Release);
                    if let Some(feed) = &self.midi {
                        feed.pass_begun();
                    }
                }
                Cmd::Stop => {
                    self.programs.cancel();
                    self.programs.release();
                    reset_position_or_processing = true;
                    self.cancel_midi_wait();
                    self.midi_stopped = (self.playing && self.recording).then(|| self.midi.as_ref().map_or(i64::MAX, |f| f.clock()));
                    self.playing = false;
                    self.monitor_start_fade = (0, 0);
                    self.end = None;
                    self.looped = None;
                    self.audition = None;
                    self.mix.reset();
                    self.note_audition = NoteAudition::default();
                }
                Cmd::Audition(target) => self.audition = target.map(|(source, channel)| Audition::new(source, channel)),
                Cmd::Locate(at) => {
                    self.programs.cancel();
                    self.programs.release();
                    self.timecode_output = Default::default();
                    reset_position_or_processing = true;
                    self.midi_stopped = None;
                    self.pos = at;
                    self.picture_pos = at as f64;
                    self.pending_len = 0;
                    self.read = 0.0;
                    self.mix.reset();
                    self.note_audition = NoteAudition::default();
                }
            }
        }
        if reset_position_or_processing && self.monitor.downmix == Downmix::Binaural {
            self.binaural.clear();
        }
        if !self.playing && (changed || reset_position_or_processing || self.unsent.output_delay_samples.is_none()) {
            // With no playback block to meter, the configured processors can still report delay.
            self.unsent.output_delay_samples = Some(self.mix.reported_path_latency(&self.session, self.pos));
        } else if changed {
            // Place adopted instances now (not only once playback starts), so editors see them.
            self.mix.ensure_synced(&self.session);
        }
        self.send_garbage();
        self.shared.playing.store(self.playing, Ordering::Relaxed);
    }

    fn send_garbage(&mut self) {
        let g = self.mix.take_retired();
        if !g.is_empty() {
            let _ = self.garbage.send(g);
        }
    }

    fn cancel_midi_wait(&mut self) {
        if let Some(wait) = self.waiting_for_midi_note.take() {
            self.shared.waiting_for_midi_note.store(false, Ordering::Release);
            if let Some(tx) = &self.old_sessions {
                let _ = tx.try_send(wait.session);
            }
        }
    }

    fn start_play(&mut self, span: PlaySpan, monitor_fade_frames: u32) {
        self.programs.cancel();
        self.initial_programs = true;
        self.monitor_start_fade = (monitor_fade_frames, monitor_fade_frames);
        self.timecode_output = Default::default();
        self.pos = span.from;
        self.picture_pos = span.from as f64;
        self.local_playback = None;
        self.end = span.end;
        self.looped = span.looped.filter(|r| super::loops(*r));
        self.midi_wraps = 0;
        self.midi_stopped = None;
        self.playing = true;
        self.pending_len = 0;
        self.read = 0.0;
        self.mix.reset();
        if self.monitor.downmix == Downmix::Binaural {
            self.binaural.clear();
        }
        self.note_audition = NoteAudition::default();
    }

    fn replace_external_monitor(&mut self, route: Option<crate::external_monitor::Route>) {
        if let Some(current) = &mut self.external_monitor {
            if route.as_ref().is_some_and(|route| current.matches(route)) {
                return;
            }
            current.release();
        }
        self.external_monitor = route;
    }

    /// Events of the ports in `lost` ([`midi_port_bit`]) will not be played, and any of them may
    /// have been a note-off or a pedal release. What is still queued from those ports goes too,
    /// so that no note-on from before the loss is played after the release, and the engine lets
    /// go of what the ports hold at its next block.
    fn midi_lost(&mut self, lost: u64) {
        if lost == 0 {
            return;
        }
        if let Some(monitor) = &mut self.external_monitor {
            monitor.release();
        }
        self.midi_pending.retain(|(_, e)| lost & midi_port_bit(e.port) == 0);
        self.midi_lost |= lost;
    }

    /// The transport speed now, as a factor.
    fn speed(&self) -> f64 {
        (f64::from(self.shared.speed.load(Ordering::Relaxed)) / 1000.0).clamp(0.1, 4.0)
    }

    /// Session frames to a device frame at the transport speed `speed`.
    fn step(&self, speed: f64) -> f64 {
        self.session.sample_rate.as_f64() / self.device_rate.max(1.0) * speed
    }

    /// Take the MIDI events that arrived since the callback last looked. `fill` does that before
    /// this callback's commands are read, with the state of the pass as it was then (`pass`), so
    /// that what was played up to a Stop still belongs to the pass; and once more after a command
    /// that ended a pass, for what arrived in between. `callback` is the length of the callback
    /// in session frames, `speed` the transport speed the events' ages are counted at.
    ///
    /// Of a pass that was ended, only what arrived up to the Stop is written down
    /// ([`midi::MidiFeed::record_until`], asked for every entry); the rest is played like any
    /// live input. Of a pass the UI has begun during playback whose command has not been read
    /// yet, what arrived since it began is written down already
    /// ([`midi::MidiFeed::record_from`]).
    ///
    /// Recording and playing are separate from here on. While a pass runs, each event is written
    /// to the take now, at the position it arrived at (the position of this callback less the
    /// event's age). To be heard, each is due `callback` session frames after it arrived, so that
    /// events keep their spacing instead of bunching up at the start of a block; that countdown
    /// is only for playing and never moves the recorded position.
    ///
    /// An age is real time; the playhead covered it at the transport speed of the callback
    /// before this one (half speed: half as many session frames). That speed is kept from then:
    /// by now the UI may have set another (it puts the speed back before a Stop). A callback
    /// reads the speed once, and renders at the very speed it keeps for the next one.
    ///
    /// To be played, events stay in the order they arrived in: one is never due before an
    /// earlier one that is still waiting (a callback shorter than the one before would
    /// otherwise put a release ahead of its note-on).
    ///
    /// Lost input has its place in that order. The events of a lost port that arrived before
    /// the loss are written to the take but not played (their releases may be missing); the mark
    /// follows them in the take; what arrived after the loss comes after the mark and is played,
    /// after the engine let go of the port's notes at the start of its next block. Every port
    /// has its own time of loss, so one port's loss does not take along what another sent.
    ///
    /// A loss from a full queue also has a mark in the queue itself, ahead of the first event
    /// that fitted again. That is its exact place even when the port's flag was raised after
    /// this callback read the flags (the queue was drained meanwhile and a new note got in): the
    /// mark is dealt with where it stands, and the flag, seen by the next callback, is known to
    /// be the same loss (`midi_loss_seen`) instead of ending the new note. The other way round,
    /// a loss told by the flag whose mark gets into the queue later is in the take once
    /// (`midi_flag_seen`). A mark is stamped with the time of its loss: when the port's last loss
    /// is later than that (the port overflowed, played on and was then closed), that later loss
    /// keeps its own mark.
    fn capture_midi(&mut self, callback: i64, speed: f64, pass: Pass) {
        if let Some(monitor) = &mut self.external_monitor {
            monitor.flush_release();
        }
        let Some(feed) = &self.midi else { return };
        // The loss flags first, then the time they stand for: see `MidiFeed::take_lost`.
        let mut input_lost = feed.take_lost();
        let now = feed.clock();
        // A flag for a loss that was already met at its mark in the queue is not a new loss.
        // Losses are followed whenever a pass runs or may begin while the queue is read (the
        // transport is running): whether one is written to the take is decided for each, like
        // for an event, by when it happened (`TakeWriter::within`).
        let mut record = pass.record || pass.playing;
        // When each flagged port lost its input, by the place of its bit.
        let mut lost_time = [i64::MIN; 64];
        let flagged = input_lost;
        for bit in (0..64u8).filter(|b| flagged & (1u64 << b) != 0) {
            let seen = self.midi_loss_seen.get(usize::from(bit)).copied().unwrap_or(i64::MIN);
            let at = feed.lost_at(bit_port(bit));
            // Nor is one for a loss that was dealt with from an earlier flag: a port closed
            // while the callback was reading the queue is met there through the mark of its
            // overflow, and its own flag comes a callback later.
            let told = seen.max(self.midi_flag_seen.get(usize::from(bit)).copied().unwrap_or(i64::MIN));
            if at <= told {
                input_lost &= !(1u64 << bit);
                continue;
            }
            // The flag may stand for two losses: the queue overflowed, and the port was closed
            // later. The overflow comes first when nothing has told of it yet (not its mark in
            // the queue, not an earlier flag): it has its own time, and nothing of the port got
            // into the queue between the two.
            let overflow = feed.overflow_at(bit_port(bit));
            let at = if overflow > told { overflow.min(at) } else { at };
            if let Some(t) = lost_time.get_mut(usize::from(bit)) {
                *t = at;
            }
        }
        let per_us = self.session.sample_rate.as_f64() / 1e6 * speed;
        let frames = |since: i64| (now.saturating_sub(since).max(0) as f64 * per_us) as i64;
        // For the take, ages are counted up to when the transport stopped, if it has: the
        // playhead stands still since then, and the time gone by since is not part of an age.
        let take_now = now.min(pass.until);
        let take_frames = |since: i64| (take_now.saturating_sub(since).max(0) as f64 * per_us) as i64;
        self.midi_delay = callback;
        if input_lost != 0 {
            if let Some(monitor) = &mut self.external_monitor {
                monitor.release();
            }
            // What is already waiting from those ports came before the loss.
            self.midi_pending.retain(|(_, e)| input_lost & midi_port_bit(e.port) == 0);
            self.midi_lost |= input_lost;
        }
        let mut take = TakeWriter {
            feed,
            pos: pass.pos,
            from: i64::MIN,
            looped: pass.looped,
            wraps: std::mem::take(&mut self.midi_wraps),
            running: pass.running,
            playing: pass.playing,
            begun: pass.begun,
            until: pass.until,
            stopped: pass.stopped,
        };
        // The lost ports whose mark is not in the take yet. Each goes in where its loss was.
        let mut marks = if record { input_lost } else { 0 };
        let mut unplayed = 0u64;
        let mut trigger = None;
        while let Some((stamp, e)) = self.midi_before_wait.take().or_else(|| feed.next()) {
            if !record && self.waiting_for_midi_note.is_none() && self.shared.waiting_for_midi_note.load(Ordering::Acquire) {
                // The wait was requested on the UI thread. Keep the first input until the
                // command with its record position and routing snapshot has reached us.
                self.midi_before_wait = Some((stamp, e));
                break;
            }
            let age = frames(stamp);
            let take_age = take_frames(stamp);
            if e.status == midi::RecordedMidi::LOST {
                // The queue dropped events of this port here. What it sent before is above and
                // may lack its releases: it is not played, and the engine lets go of the port's
                // notes at its next block. What follows was sent after the loss and plays.
                let bit = midi_port_bit(e.port);
                let place = usize::from(e.port).min(63);
                // The port's flag told of this very loss before the mark got into the queue.
                let told = stamp <= self.midi_flag_seen.get(place).copied().unwrap_or(i64::MIN);
                // The port lost its input again later (it was closed after it played on): the
                // flag stands for that loss too, whose mark stays owed and goes in at its own
                // time.
                let again = feed.lost_at(e.port);
                if again <= stamp {
                    marks &= !bit;
                } else if input_lost & bit != 0
                    && let Some(t) = lost_time.get_mut(place)
                    && *t <= stamp
                {
                    // Dealt with in this callback (what the port sent up to it is not played,
                    // see below), at its own mark in the queue if it has one, else at the end.
                    // A loss the flag told of that is later than this mark keeps its own time:
                    // an overflow whose mark never got into the queue comes before the close.
                    *t = again;
                }
                if record && !told {
                    while let Some((other, at)) = next_mark(&lost_time, marks, stamp) {
                        take.lost(at, take_frames(at).min(callback).max(take_age), other);
                        flag_seen(&mut self.midi_flag_seen, other, at);
                        marks &= !other;
                    }
                    take.lost(stamp, take_age, bit);
                }
                if !told && let Some(monitor) = &mut self.external_monitor {
                    monitor.release();
                }
                self.midi_pending.retain(|(_, p)| bit & midi_port_bit(p.port) == 0);
                self.midi_lost |= bit;
                if let Some(seen) = self.midi_loss_seen.get_mut(place) {
                    *seen = (*seen).max(stamp);
                }
                continue;
            }
            if record {
                while let Some((bit, at)) = next_mark(&lost_time, marks, stamp) {
                    // Not older than this callback's own events, nor newer than this one.
                    take.lost(at, take_frames(at).min(callback).max(take_age), bit);
                    flag_seen(&mut self.midi_flag_seen, bit, at);
                    marks &= !bit;
                }
            }
            if !record
                && let Some(wait) = &self.waiting_for_midi_note
                && stamp >= feed.record_from()
                && stamp <= feed.record_until()
                && accepts_record_trigger(&wait.session, feed, &e)
                && stamp > feed.lost_at(e.port)
            {
                trigger = Some(wait.span);
                record = true;
                take.running = true;
                take.from = stamp;
                // Age zero is the beginning of the take at the triggering event. Subsequent
                // events from this block keep their spacing from that event.
                take.pos = wait.span.from.saturating_add(take_age);
            }
            // Asked for every event: a pass may begin while the queue is being read.
            take.event(stamp, take_age, &e);
            // From before its port's loss: its release may be among what was lost.
            if input_lost & midi_port_bit(e.port) != 0 && stamp <= feed.lost_at(e.port) {
                continue;
            }
            if let Some(monitor) = &mut self.external_monitor {
                monitor.forward(e);
            }
            if self.midi_pending.len() < self.midi_pending.capacity() {
                // Due a callback after it arrived, and not before what arrived ahead of it: the
                // list is in order of arrival, so its last entry is the latest due.
                let due = callback.saturating_sub(age).max(0);
                let due = self.midi_pending.last().map_or(due, |(last, _)| due.max(*last));
                self.midi_pending.push((due, e));
            } else {
                // More than one callback holds: this event is not played (it is recorded), and
                // its port lets go of its notes.
                unplayed |= midi_port_bit(e.port);
            }
        }
        if record {
            // Nothing arrived after these losses: their marks close the callback's events.
            while let Some((bit, at)) = next_mark(&lost_time, marks, i64::MAX) {
                take.lost(at, take_frames(at).min(callback), bit);
                flag_seen(&mut self.midi_flag_seen, bit, at);
                marks &= !bit;
            }
            take.flush();
        }
        // Every loss a flag told of was dealt with here, up to its time: the same loss told
        // again (by its mark in the queue, or by a flag raised while the queue was read) is
        // not news.
        for bit in (0..64u8).filter(|b| input_lost & (1u64 << b) != 0) {
            flag_seen(&mut self.midi_flag_seen, 1u64 << bit, lost_time.get(usize::from(bit)).copied().unwrap_or(i64::MIN));
        }
        self.midi_lost(unplayed);
        if let Some(span) = trigger {
            self.start_play(span, 0);
            self.shared.playing.store(true, Ordering::Relaxed);
            self.cancel_midi_wait();
        }
    }

    /// Nothing plays live MIDI: let the queued events go, so that they do not sound late. Their
    /// releases go with them, so every port lets go of its notes when the engine runs again.
    /// (A take already has them: `capture_midi` wrote them down.)
    fn drop_midi(&mut self) {
        self.midi_pending.clear();
        self.midi_lost = u64::MAX;
    }

    /// Hand the engine the live MIDI events due in the next `n` frames.
    fn due_midi(&mut self, n: usize) {
        self.mix.midi.clear();
        // Ports that lost events let go of their notes at the start of this block.
        self.mix.midi_lost = std::mem::take(&mut self.midi_lost);
        let frames = i64::try_from(n).unwrap_or(i64::MAX);
        let out = &mut self.mix.midi;
        let mut lost = 0u64;
        self.midi_pending.retain_mut(|(due, e)| {
            if *due >= frames {
                *due -= frames;
                return true;
            }
            if out.len() >= out.capacity() {
                // The engine's list is full (it holds as much as `midi_pending`, so this does
                // not happen): treated like any other event that is not played.
                lost |= midi_port_bit(e.port);
                return false;
            }
            out.push(LiveMidi { offset: u32::try_from(*due).unwrap_or(0), ..*e });
            false
        });
        self.midi_lost(lost);
    }

    /// Render the next block at the session rate into `pending`.
    fn render_next(&mut self, quantum: usize, (clocks, timecode): ([Option<Timing>; 4], Option<Timing>), delay: u64, micros_per_sample: f64) {
        let mut n = quantum.clamp(1, BLOCK);
        if let Some(l) = self.looped
            && self.pos >= l.end
        {
            self.pos = l.start;
            if self.playing && self.recording {
                self.midi_wraps = self.midi_wraps.saturating_add(1);
            }
        }
        if let Some(l) = self.looped {
            n = n.min(usize::try_from((l.end - self.pos).max(1)).unwrap_or(BLOCK));
        } else if let Some(e) = self.end {
            if self.pos >= e {
                // A record pass is not over yet: the UI ends it. What was played up to here
                // still belongs to it.
                if self.playing && self.recording {
                    self.midi_stopped = Some(self.midi.as_ref().map_or(i64::MAX, |f| f.clock()));
                }
                self.playing = false;
                self.end = None;
                self.shared.playing.store(false, Ordering::Relaxed);
                n = 0;
            } else {
                n = n.min(usize::try_from(e - self.pos).unwrap_or(BLOCK));
            }
        }
        for (index, (output, clock)) in self.shared.clock_outputs().into_iter().zip(clocks).enumerate() {
            if let Some(clock) = clock {
                if self.playing {
                    let segment = clock.segment(self.pos, n, micros_per_sample);
                    crate::beat_clock::schedule(output, &self.session, &mut self.clock_running[index], segment);
                } else {
                    crate::beat_clock::stop(output, &mut self.clock_running[index], self.pos, clock.due);
                }
            }
        }
        if let Some(timecode) = timecode {
            let output = &self.shared.timecode_output;
            if self.playing {
                let segment = timecode.segment(self.pos, n, micros_per_sample);
                self.timecode_output.play(output, &self.session, segment);
            } else {
                self.timecode_output.parked(output, &self.session, self.pos, timecode.generation, timecode.due);
            }
        }
        self.pending_hardware = n > 0;
        if n == 0 {
            for c in &mut self.pending {
                c.iter_mut().for_each(|x| *x = 0.0);
            }
            self.pending_len = BLOCK;
            return;
        }
        if self.playing {
            let initial = std::mem::take(&mut self.initial_programs);
            self.programs.schedule(self.pos, n, initial, self.clock_playback_delay.saturating_add(delay), micros_per_sample);
        }
        if let Some(ring) = &self.input {
            let ch = ring.channels.load(Ordering::Relaxed).max(1);
            if self.mix.input.len() != ch {
                self.mix.input = vec![vec![0.0; BLOCK]; ch];
            }
            ring.pop_into(&mut self.mix.input, n, self.session.sample_rate.hz());
        }
        self.due_midi(n);
        self.mix.monitor_only = !self.playing;
        self.mix.mute_armed_while_stopped = self.shared.mute_armed_while_stopped.load(Ordering::Relaxed);
        self.mix.audition = self.note_audition.block(n, self.session.sample_rate.hz());
        self.mix.recording = self.recording;
        let punch_start = self.shared.record_punch_start.load(Ordering::Relaxed);
        let punch_end = self.shared.record_punch_end.load(Ordering::Relaxed);
        self.mix.punch = (punch_start != i64::MIN && punch_end > punch_start).then(|| Range::new(punch_start, punch_end));
        self.mix.render(&self.session, self.pos, n, &mut self.pending);
        if self.mix.clip_midi_activity() {
            self.shared.clip_midi_blocks.fetch_add(1, Ordering::Relaxed);
        }
        self.loudness.process(&self.pending, n);
        if self.playing
            && self.recording
            && let Some(capture) = &mut self.routed_capture
        {
            capture.write(&self.mix, self.pos, n, self.midi_delay);
        }
        if self.playing {
            for (_, capture) in &mut self.track_punches {
                capture.write(&self.mix, self.pos, n, self.midi_delay);
            }
        }
        self.send_garbage();
        self.pending_len = n;
        self.publish_meters(n);
        if self.playing {
            self.pos += n as i64;
            self.shared.position.store(self.pos, Ordering::Relaxed);
        }
    }

    /// Drop deleted tracks' meters from the shared snapshot, unless the UI holds it right now.
    fn forget_meters(&mut self) {
        if !self.forget_shared.is_empty()
            && let Ok(mut m) = self.shared.meters.try_lock()
        {
            m.forget(&self.forget_shared);
            self.forget_shared.clear();
        }
    }

    /// Hand this block's meters to the UI without blocking: they are folded (max) into what the
    /// UI has not taken yet. If the UI holds the snapshot right now, they wait in `unsent`.
    fn publish_meters(&mut self, frames: usize) {
        let timing = MeterTiming::of(&self.session.edit);
        if timing.busses != self.meter_timing.busses {
            self.unsent.busses.clear();
            self.reset_meter_timing.busses = true;
        }
        if timing.inputs != self.meter_timing.inputs {
            self.unsent.inputs.fill(0.0);
            self.reset_meter_timing.inputs = true;
        }
        self.meter_timing = timing;
        self.unsent.accumulate(&self.mix.main_meter, &self.mix.meters);
        self.unsent.accumulate_busses(self.mix.measure_bus_peaks_for_output(frames, timing.busses));
        self.unsent.accumulate_inputs(self.mix.measure_input_peaks(frames, timing.inputs));
        self.unsent.output_delay_samples = Some(self.mix.latency);
        self.forget_meters();
        if let Ok(mut m) = self.shared.meters.try_lock() {
            let reset = std::mem::take(&mut self.reset_meter_timing);
            if reset.busses {
                m.busses.clear();
            }
            if reset.inputs {
                m.inputs.fill(0.0);
            }
            m.accumulate(&self.unsent.main, &self.unsent.tracks);
            m.accumulate_busses(&self.unsent.busses);
            m.accumulate_inputs(&self.unsent.inputs);
            m.output_delay_samples = self.unsent.output_delay_samples;
            self.unsent.reset_levels();
        }
    }

    /// Fill an interleaved device buffer.
    pub(crate) fn fill(&mut self, out: &mut [f32], channels: usize) {
        if let Ok(profile) = self.shared.headphone_profile.try_lock()
            && self.binaural.profile != *profile
        {
            self.binaural.configure(self.monitor.format, self.device_rate, *profile);
        }
        self.loudness.sync_reset(self.shared.loudness_reset.load(Ordering::Relaxed));
        let scheduled = self.shared.file_preview.scheduled_downbeat();
        let mut linear_timecode = None;
        let onset = self.fill_session(out, channels, scheduled, &mut linear_timecode);
        self.loudness.publish(&self.shared);
        if self.audition.as_mut().is_some_and(|audition| !audition.mix(&self.session, self.device_rate, out, channels)) {
            self.audition = None;
        }
        self.shared.file_preview.mix_into(out, channels, scheduled.zip(onset));
        self.shared.offline_preview.monitor(out, channels);
        if let Some(block) = linear_timecode {
            block.write(&mut self.linear_timecode, out, channels.max(1));
        }
    }

    fn fill_session(
        &mut self,
        out: &mut [f32],
        channels: usize,
        scheduled: Option<Samples>,
        linear_timecode: &mut Option<crate::linear_timecode::Block>,
    ) -> Option<usize> {
        let channels = channels.max(1);
        let callback_frames = out.len() / channels;
        // The earliest MIDI events belong to the previous block, before changing the pass.
        let speed = self.speed();
        let age_speed = self.midi_speed;
        let step = self.step(age_speed);
        let callback = ((callback_frames as f64 * step).ceil() as i64).max(0);
        // A pass runs while playing and recording, and on through a transport stop until the
        // command that ends it. One the UI has begun during playback counts from when it began,
        // though the command that starts it is only read below.
        let running = self.recording && (self.playing || self.midi_stopped.is_some());
        let begun = self.midi.as_ref().is_some_and(|f| f.begin_pending());
        let pass = Pass {
            record: running || (self.playing && begun),
            running,
            playing: self.playing,
            begun,
            until: self.midi_stopped.unwrap_or(i64::MAX),
            stopped: self.midi_stopped.is_some(),
            pos: self.pos,
            looped: self.looped,
        };
        #[cfg(test)]
        if let Some(hook) = &mut self.before_capture {
            hook();
        }
        self.capture_midi(callback, age_speed, pass);
        #[cfg(test)]
        if let Some(hook) = &mut self.before_commands {
            hook();
        }
        self.drain();
        self.mix.set_hardware_output_channels(channels);
        if self.midi_before_wait.is_some() && self.waiting_for_midi_note.is_some() {
            self.capture_midi(callback, age_speed, pass);
        }
        if let Some(ended) = self.midi_ended.take() {
            // A command ended the pass. What arrived after the queue was read above and before
            // that command belongs to the pass too: take it in as well, with the pass as it was,
            // and only then say that everything up to the stop is written down.
            // The device threads are kept out of the queue meanwhile, so that a message one
            // of them stamped before the Stop is in the queue by now and not put in after the
            // answer. (When one is in there this very moment and does not come out at once,
            // the answer is given without that: the audio thread does not wait.)
            let feed = self.midi.clone();
            let quiet = feed.as_ref().and_then(|f| f.hold_writers());
            // A pass that was started by a command of this same callback (while the transport
            // was running) is still that pass here, though it no longer waits to be started.
            let pass = Pass { begun: pass.begun || std::mem::take(&mut self.midi_started), ..pass };
            self.capture_midi(callback, age_speed, pass);
            if let Some(feed) = &feed {
                feed.capture_done(ended, pass.pos);
            }
            drop(quiet);
        }
        self.midi_started = false;
        // Explicit half-speed or recording keeps the usual common transport clock.
        let local = self.local_playback.filter(|_| self.playing && !self.recording && speed == 1.0);
        let pull = local.unwrap_or_default();
        let clock_speed = local.map_or(speed, |_| ClockOverride::of(&self.session.edit).playback_ratio());
        let (num, den) = pull.ratio();
        let speed = clock_speed * f64::from(num) / f64::from(den);
        self.midi_speed = speed;
        let step = self.step(speed);
        let aux_bus = (channels >= usize::from(crate::AUX_WIDTH))
            .then(|| {
                let s = &self.session;
                let name = soundcraft_model::io_paths::auxiliary_endpoint(&s.edit, true)?;
                let _path = s.outputs.iter().find(|path| {
                    path.name == name
                        && path.first_channel == crate::AUX_FIRST
                        && path.format == soundcraft_model::ChannelFormat::Stereo
                        && soundcraft_model::io_paths::output_active(&s.edit, &path.name)
                })?;
                s.bus_by_name(name).map(|bus| bus.id)
            })
            .flatten();
        if pull == AudioPull::Nominal {
            self.shared.picture_position.store(i64::MIN, Ordering::Relaxed);
        }
        let timestamp = |output: &crate::midi_output::Output| {
            let generation = output.selected()?;
            Some(Timing { generation, due: output.now().saturating_add(self.clock_playback_delay) })
        };
        let clocks = self.shared.clock_outputs().map(|output| timestamp(output));
        let timecode = timestamp(&self.shared.timecode_output);
        for (index, (output, clock)) in self.shared.clock_outputs().into_iter().zip(clocks).enumerate() {
            if let Some(clock) = clock {
                if !self.playing {
                    crate::beat_clock::stop(output, &mut self.clock_running[index], self.pos, clock.due);
                }
            } else {
                self.clock_running[index] = None;
            }
        }
        if let Some(timecode) = timecode {
            if !self.playing {
                self.timecode_output.parked(&self.shared.timecode_output, &self.session, self.pos, timecode.generation, timecode.due);
            }
        } else {
            self.timecode_output = Default::default();
        }
        let midi_live = self.midi.as_ref().is_some_and(|f| f.connected() > 0) && has_midi_thru(&self.session);
        let monitoring = self.note_audition.active()
            || midi_live
            || (!self.playing && self.mix.has_pending_live_midi(&self.session))
            || (self.input.is_some() && self.session.tracks.iter().any(|t| t.mixer.input_monitor || t.mixer.record_arm));
        if !self.playing && !monitoring {
            self.drop_midi();
            out.iter_mut().for_each(|x| *x = 0.0);
            self.unsent.silence();
            self.forget_meters();
            if let Ok(mut m) = self.shared.meters.try_lock() {
                m.silence();
                m.output_delay_samples = self.unsent.output_delay_samples;
                for (id, meter) in &self.mix.meters {
                    m.tracks.entry(*id).or_default().delay = meter.delay;
                }
            }
            self.mix_scrub(out, channels);
            return scheduled.map(|_| 0);
        }
        if self.playing {
            *linear_timecode = crate::linear_timecode::Block::new(&self.session, channels, step, self.looped);
        }
        let quantum = ((callback_frames as f64 * step).ceil() as usize).clamp(1, BLOCK);
        if !midi_live {
            self.drop_midi();
        }
        let protect = self.shared.noise_burst_protection.load(Ordering::Relaxed);
        let mut pending_onset = scheduled;
        let mut onset = None;
        let mut picture_frames = 0;
        for (index, frame) in out.chunks_mut(channels).enumerate() {
            while self.read >= self.pending_len as f64 {
                self.read -= self.pending_len as f64;
                if !self.playing && !monitoring {
                    break;
                }
                let delay = (index as f64 * 1_000_000.0 / self.device_rate) as u64;
                let shifted = |timing: Option<Timing>| {
                    timing.map(|mut timing| {
                        timing.due = timing.due.saturating_add(delay);
                        timing
                    })
                };
                self.render_next(quantum, (clocks.map(shifted), shifted(timecode)), delay, 1_000_000.0 / (self.device_rate * step));
                if self.pending_len == 0 {
                    break;
                }
            }
            if let Some(sample) = pending_onset {
                // The project position published to the UI is the end of this rendered block.
                let playing_at = self.pos.saturating_sub(self.pending_len as i64) as f64 + self.read;
                if !self.playing || playing_at >= sample as f64 {
                    onset = Some(index);
                    pending_onset = None;
                }
            }
            let i0 = self.read.floor() as usize;
            let fr = (self.read - i0 as f64) as f32;
            let sounding = self.playing || monitoring;
            let (remaining, total) = &mut self.monitor_start_fade;
            let fade_gain = if self.playing && *remaining > 0 {
                let gain = (*total - *remaining) as f32 / *total as f32;
                *remaining -= 1;
                gain
            } else {
                1.0
            };
            let listen_output = self.mix.listen_audio();
            let monitor_output = listen_output.or_else(|| self.monitor.bus.and_then(|bus| self.mix.bus_audio(bus))).unwrap_or(&self.pending);
            let nch = monitor_output.len();
            let sample = |output: &[Vec<f32>], c: usize| {
                let ch = output.get(c);
                let a = ch.and_then(|v| v.get(i0)).copied().unwrap_or(0.0);
                // Only pending_len frames are valid. Hold the last one at the edge.
                let b = if i0 + 1 < self.pending_len { ch.and_then(|v| v.get(i0 + 1)).copied().unwrap_or(a) } else { a };
                a * (1.0 - fr) + b * fr
            };
            let hardware = if self.pending_hardware { self.mix.hardware_send_audio() } else { &[] };
            let aux_output = aux_bus.and_then(|id| self.mix.bus_audio(id));
            let binaural = (self.monitor.downmix == Downmix::Binaural && listen_output.is_none()).then_some(&mut self.binaural);
            write_frame(
                frame,
                nch,
                sounding,
                protect,
                (&self.monitor, binaural, self.primary_output_width.unwrap_or(channels)),
                |channel| sample(monitor_output, channel) * fade_gain,
                |channel| {
                    let aux =
                        aux_output.and_then(|buf| channel.checked_sub(usize::from(crate::AUX_FIRST)).map(|index| sample(buf, index))).unwrap_or(0.0);
                    sample(hardware, channel) + aux
                },
            );
            if self.playing
                && let Some(block) = linear_timecode
            {
                block.include(self.pos.saturating_sub(self.pending_len as i64) as f64 + self.read);
            }
            self.read += step;
            if pull != AudioPull::Nominal && self.playing {
                picture_frames += 1;
            }
        }
        if pull != AudioPull::Nominal {
            // Only physical device frames move picture. Audio resampling and the size of
            // the next prefetched audio block do not affect this clock.
            self.picture_pos += picture_frames as f64 * self.step(clock_speed);
            if let Some(range) = self.looped
                && self.picture_pos >= range.end as f64
            {
                self.picture_pos = range.start as f64 + (self.picture_pos - range.end as f64) % range.len() as f64;
            }
            self.shared.picture_position.store(self.picture_pos.round() as Samples, Ordering::Relaxed);
        }
        self.mix_scrub(out, channels);
        onset
    }

    fn mix_scrub(&self, out: &mut [f32], channels: usize) {
        if !self.playing
            && !self.recording
            && let Some(scrub) = &self.scrub
        {
            scrub.mix_into(out, channels);
        }
    }
}

/// A port that the bit at place `bit` of a lost-ports mask ([`midi_port_bit`]) stands for. The
/// last bit stands for the ports without an index, which share one time of loss.
fn bit_port(bit: u8) -> u8 {
    if bit >= 63 { u8::MAX } else { bit }
}

/// Of the lost ports in `marks` ([`midi_port_bit`]), the one that lost its input first
/// (`lost_time`, by the place of each port's bit), if that was before `before` (or at any time,
/// for `i64::MAX`): its bit and the time.
fn next_mark(lost_time: &[i64; 64], marks: u64, before: i64) -> Option<(u64, i64)> {
    (0..64u8)
        .filter(|b| marks & (1u64 << b) != 0)
        .map(|b| (1u64 << b, lost_time.get(usize::from(b)).copied().unwrap_or(i64::MIN)))
        .filter(|(_, at)| *at < before || before == i64::MAX)
        .min_by_key(|(_, at)| *at)
}

/// Note in `seen` (by the place of each port's bit) that the loss at `at` of the ports in `bits`
/// was dealt with from the ports' flags.
fn flag_seen(seen: &mut [i64; 64], bits: u64, at: i64) {
    for (bit, seen) in seen.iter_mut().enumerate() {
        if bits & (1u64 << bit) != 0 {
            *seen = (*seen).max(at);
        }
    }
}

/// The record pass as a callback finds it, before it reads its commands: what the MIDI that
/// arrived until then is written down with.
#[derive(Clone, Copy)]
struct Pass {
    /// A pass is running, or one was begun that the transport is running for.
    record: bool,
    /// A pass is running: recording, and playing or stopped with the pass still open.
    running: bool,
    /// The transport is running: a pass that is begun now (also while the queue is being read)
    /// records from when it began.
    playing: bool,
    /// A pass was begun for the running transport when the callback started, or by one of its
    /// commands.
    begun: bool,
    /// Entries stamped later than this are from after the transport stopped by itself.
    until: i64,
    /// The transport has stopped: the playhead stands where the pass ends.
    stopped: bool,
    /// The playhead at the start of the callback.
    pos: Samples,
    looped: Option<Range>,
}

/// Only a note-on eligible for an active recording track can start the pass.
fn accepts_record_trigger(session: &Session, feed: &midi::MidiFeed, event: &LiveMidi) -> bool {
    if event.status & 0xF0 != 0x90 || event.data2 == 0 || session.edit.flag("midi.filter.notes") {
        return false;
    }
    let device = feed.ports().name(event.port);
    session.tracks.iter().any(|track| {
        track.kind.is_midi() && track.mixer.record_arm && !track.inactive && MidiInput::of(&track.mixer.input).accepts(device, event.channel())
    })
}

/// Writes one callback's MIDI into the take: gives each entry its timeline position and says
/// where loop recording went round.
struct TakeWriter<'a> {
    feed: &'a midi::MidiFeed,
    /// The playhead at the start of this callback.
    pos: Samples,
    /// The first note's timestamp for recording that waited for it.
    from: i64,
    looped: Option<Range>,
    /// Times the loop went round since the last callback, not yet written to the take.
    wraps: u32,
    /// A pass is running.
    running: bool,
    /// The transport is running: a pass begun meanwhile records from when it began.
    playing: bool,
    /// A pass was begun for the running transport, as far as the callback saw.
    begun: bool,
    /// Entries stamped later than this are not part of it either (the transport stopped then).
    until: i64,
    /// The playhead stands where the pass ends.
    stopped: bool,
}

impl TakeWriter<'_> {
    /// Whether an entry stamped `stamp` is part of the take: not from before the pass began, nor
    /// from after it was ended. The end is asked for every entry: a Stop may come while the
    /// queue is being read.
    fn within(&self, stamp: i64) -> bool {
        // Whether a pass was begun first, then when: the time is stored before the pass counts
        // as begun, so a pass seen as begun here has its own start time.
        let on = self.running || (self.playing && (self.begun || self.feed.begin_pending()));
        on && stamp >= self.from.max(self.feed.record_from()) && stamp <= self.until.min(self.feed.record_until())
    }

    /// Write down the event `e`, stamped `stamp`, that arrived `age` session frames ago.
    fn event(&mut self, stamp: i64, age: i64, e: &LiveMidi) {
        if self.within(stamp) {
            let at = self.at(age);
            self.feed.record(at, e);
        }
    }

    /// Write down that the ports in `bits` lost input at the time `stamp`, `age` session frames
    /// ago.
    fn lost(&mut self, stamp: i64, age: i64, bits: u64) {
        if self.within(stamp) {
            let at = self.at(age);
            self.feed.record_lost(at, bits);
        }
    }

    /// The timeline position of what happened `age` session frames ago. Ages only get smaller
    /// from one call to the next.
    ///
    /// When the loop went round since the last callback (a short loop: perhaps several times),
    /// the entry belongs to the round it arrived in: as many rounds back as its age reaches
    /// behind the start of the loop. The rounds before that one are said to the take ahead of
    /// the entry, the rest after it, so that two entries a round apart have one mark between
    /// them however often the loop went round in this callback.
    fn at(&mut self, age: i64) -> Samples {
        let at = self.pos.saturating_sub(age.max(0));
        let Some(l) = self.looped else {
            // A pass that is being ended stops at the playhead, and its range ends there: what
            // was played just before the Stop is the last thing inside it, not the first thing
            // outside.
            let ending = self.stopped || self.feed.record_until() != i64::MAX;
            return if ending { at.min(self.pos.saturating_sub(1)) } else { at };
        };
        let len = l.len().max(1);
        let back = if self.wraps == 0 || at >= l.start {
            0
        } else {
            // Rounds between this entry and now. One from before every round counted here
            // stays at the start of the oldest of them.
            let rounds = l.start.saturating_sub(at).saturating_add(len - 1) / len;
            u32::try_from(rounds).unwrap_or(u32::MAX).min(self.wraps)
        };
        self.wrapped(self.wraps - back);
        self.wraps = back;
        let at = if back > 0 { at.saturating_add(i64::from(back).saturating_mul(len)).max(l.start) } else { at };
        // The playhead stands at the end of the loop until the next block takes it round (and
        // stays there if the pass is stopped first): what is played now is the last thing of
        // this round, not the first of a round that may never start.
        if at >= l.end { l.end.saturating_sub(1).max(l.start) } else { at }
    }

    /// Say that the loop went round `rounds` times, one mark per selectable take.
    fn wrapped(&mut self, rounds: u32) {
        for _ in 0..rounds {
            self.feed.record_wrap(self.looped.map_or(self.pos, |l| l.end));
        }
    }

    /// Say that the loop went round, for the rounds no entry was written in.
    fn flush(&mut self) {
        let rounds = std::mem::take(&mut self.wraps);
        self.wrapped(rounds);
    }
}

/// Write one device frame from `nch` rendered channels: fold surround to stereo (a mono device
/// averages the two sides), or copy the channels straight through. `sample(c)` is channel `c`.
fn write_frame(
    frame: &mut [f32],
    nch: usize,
    sounding: bool,
    protect: bool,
    (monitor, binaural, primary_width): (&MonitorGains, Option<&mut Binaural>, usize),
    sample: impl Fn(usize) -> f32,
    hardware: impl Fn(usize) -> f32,
) {
    let destination = monitor.output.as_ref().filter(|path| path.first + path.width <= frame.len());
    let channels = destination.map_or(primary_width.min(frame.len()), |path| path.width);
    const BURST_THRESHOLD: f32 = 10.0; // +20 dBFS in floating-point audio.
    if !sounding || (protect && (0..nch).any(|channel| sample(channel).abs() > BURST_THRESHOLD)) {
        frame.fill(0.0);
        return;
    }
    let sample = |channel: usize| sample(channel) * monitor.trim[channel];
    let fold = if let Some(binaural) = binaural
        && channels == 2
        && binaural.uses(nch)
    {
        Some(binaural.render(sample))
    } else if channels < nch {
        // Fold surround to stereo first; a mono device averages the two sides.
        Some(monitor.fold(nch, sample))
    } else {
        None
    };
    for (c, out) in frame.iter_mut().enumerate() {
        let logical = if let Some(path) = destination {
            c.checked_sub(path.first).filter(|&index| index < path.width).map(|index| path.logical[index])
        } else if monitor.output.is_none() && c < channels {
            Some(c)
        } else {
            None // Do not send a designated monitor feed to an unrelated physical pair.
        };
        let main = logical.map_or(0.0, |c| match fold {
            Some([l, r]) if channels == 1 => 0.5 * l + 0.5 * r,
            Some(folded) => folded.get(c).copied().unwrap_or_default(),
            None if c < nch.max(1) => sample(c),
            None => 0.0,
        });
        let send = hardware(c);
        let combined = main + if send.is_finite() { send } else { 0.0 };
        *out = if protect && send != 0.0 && (send.abs() > BURST_THRESHOLD || combined.abs() > BURST_THRESHOLD) { 0.0 } else { out_sample(combined) };
    }
}

/// Clamp to the device range, mapping NaN and infinities to silence.
pub(crate) fn out_sample(v: f32) -> f32 {
    if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 }
}

/// UI-thread bookkeeping of the instances prepared outside the audio thread.
pub(crate) struct Side {
    /// Plugin id, channel count, response identity and creation status for each slot.
    pub(crate) shadow: HashMap<(TrackId, usize), (String, usize, Option<usize>, bool)>,
    /// Session sample rate the instances were prepared for.
    rate: f32,
    /// Editor handles of the live instances.
    pub(crate) editors: HashMap<(TrackId, usize), Box<dyn PluginEditor>>,
    /// State readers of the live instances.
    pub(crate) states: BTreeMap<(TrackId, usize), Box<dyn PluginStateReader>>,
    /// Instances that refused their stored state: saves keep that state until the plugin's editor
    /// is opened.
    pub(crate) refused: HashSet<(TrackId, usize)>,
    garbage: Receiver<Vec<Box<dyn Plugin>>>,
    old_sessions: Option<Receiver<Arc<Session>>>,
    /// The tracks of the session last sent, to tell the audio thread which ones went.
    tracks: HashSet<TrackId>,
    pub(crate) beat_clock: [crate::midi_output::Device; 4],
    pub(crate) timecode_output: crate::midi_output::Device,
    pub(crate) program_output: crate::program_output::Connections,
    pub(crate) external_monitor: crate::external_monitor::Connection,
    pub(crate) tracking_dsp: Option<Box<dyn soundcraft_mix::tracking_dsp::Backend>>,
    pub(crate) tracking_signature: Option<TrackingSignature>,
}

type TrackingSignature = (bool, u32, Option<(Option<usize>, soundcraft_mix::tracking_dsp::RouteCapacity)>, soundcraft_mix::tracking_dsp::Plan);

impl Side {
    pub(crate) fn new(rate: f32, garbage: Receiver<Vec<Box<dyn Plugin>>>) -> Side {
        Side {
            shadow: HashMap::new(),
            rate,
            editors: HashMap::new(),
            states: BTreeMap::new(),
            refused: HashSet::new(),
            garbage,
            old_sessions: None,
            tracks: HashSet::new(),
            beat_clock: Default::default(),
            timecode_output: Default::default(),
            program_output: Default::default(),
            external_monitor: Default::default(),
            tracking_dsp: None,
            tracking_signature: None,
        }
    }

    pub(crate) fn prepare_tracking_dsp(&mut self, session: &Session) -> Option<soundcraft_mix::tracking_dsp::Prepared> {
        use soundcraft_mix::tracking_dsp as dsp;
        let available = self.tracking_dsp.as_ref().is_some_and(|backend| backend.available());
        let plan = if available { dsp::plan(session) } else { dsp::Plan::default() };
        let capacity = self.tracking_dsp.as_ref().map(|backend| (backend.insert_capacity(), backend.route_capacity()));
        let signature = (available, session.sample_rate.hz(), capacity, plan);
        if self.tracking_signature.as_ref() == Some(&signature) {
            return None;
        }
        let prepared = self
            .tracking_dsp
            .as_mut()
            .map_or_else(dsp::Prepared::default, |backend| dsp::prepare(backend.as_mut(), &signature.3, signature.1 as f32, BLOCK));
        self.tracking_signature = Some(signature);
        Some(prepared)
    }

    /// Note `s`'s tracks; the ones the previous session had and `s` doesn't.
    pub(crate) fn gone_tracks(&mut self, s: &Session) -> Vec<TrackId> {
        let now: HashSet<TrackId> = s.tracks.iter().map(|t| t.id).collect();
        let gone = self.tracks.difference(&now).copied().collect();
        self.tracks = now;
        gone
    }

    /// Drops retired instances (closing their editors first, inside the plugin's drop) and
    /// replaced session snapshots.
    pub(crate) fn collect_garbage(&mut self) {
        while let Ok(g) = self.garbage.try_recv() {
            for p in g {
                log::debug!("plugin instance released: {}", p.info().name);
                drop(p);
            }
        }
        if let Some(rx) = &self.old_sessions {
            rx.try_iter().for_each(drop);
        }
    }

    pub(crate) fn return_old_sessions(&mut self, tx: &Sender<Cmd>) {
        let (otx, orx) = sync_channel(OLD_SESSIONS);
        self.old_sessions = Some(orx);
        let _ = tx.send(Cmd::OldSessions(otx));
    }

    pub(crate) fn forget(&mut self, key: (TrackId, usize)) {
        self.shadow.remove(&key);
        self.states.remove(&key);
        self.refused.remove(&key);
        if let Some(mut e) = self.editors.remove(&key) {
            e.close();
        }
    }
}

/// `false` when no block was rendered since the last take (`out` keeps its readings).
pub(crate) fn take_meter_snapshot(source: &mut MeterSnapshot, out: &mut MeterSnapshot) -> bool {
    if !source.fresh {
        // No block since the last take: keep readings for destinations still in the snapshot.
        out.tracks.retain(|id, _| source.tracks.contains_key(id));
        out.busses.retain(|id, _| source.busses.contains_key(id));
        out.inputs.truncate(source.inputs.len());
        return false;
    }
    copy_meter_snapshot(source, out);
    source.reset_levels();
    true
}

pub(crate) fn copy_meter_snapshot(source: &MeterSnapshot, out: &mut MeterSnapshot) {
    out.tracks.retain(|id, _| source.tracks.contains_key(id));
    for (id, meter) in &source.tracks {
        out.tracks.entry(*id).or_default().copy_from(meter);
    }
    out.inputs.clone_from(&source.inputs);
    out.main.copy_from(&source.main);
    out.output_delay_samples = source.output_delay_samples;
    out.busses.retain(|id, _| source.busses.contains_key(id));
    for (id, meter) in &source.busses {
        out.busses.entry(*id).or_default().copy_from(meter);
    }
}

impl Side {
    pub(crate) fn capture_states(&mut self) -> PluginStates {
        self.states.iter_mut().filter(|(k, _)| !self.refused.contains(*k)).filter_map(|(&(t, slot), r)| Some((t, slot, r.save_state()?))).collect()
    }

    pub(crate) fn changed_states(&mut self) -> Vec<(TrackId, usize)> {
        self.editors.iter_mut().filter_map(|(k, e)| e.state_changed().then_some(*k)).collect()
    }

    pub(crate) fn capture_states_of(&mut self, slots: &[(TrackId, usize)]) -> PluginStates {
        self.states
            .iter_mut()
            .filter(|(k, _)| !self.refused.contains(*k) && slots.contains(k))
            .filter_map(|(&(t, slot), r)| Some((t, slot, r.save_state()?)))
            .collect()
    }

    /// A plugin that marks its state changed while it loads or restores it hasn't changed.
    pub(crate) fn add_editor(&mut self, key: (TrackId, usize), mut e: Box<dyn PluginEditor>) {
        let _ = e.state_changed();
        self.editors.insert(key, e);
    }

    pub(crate) fn open_editor(&mut self, key: (TrackId, usize)) -> Result<(), String> {
        let e = self.editors.get_mut(&key).ok_or_else(|| "this plugin has no editor (or it is not loaded)".to_string())?;
        e.open()?;
        self.refused.remove(&key);
        Ok(())
    }

    /// Prepares the instances `s` needs that the audio thread does not have yet.
    pub(crate) fn prepare(&mut self, s: &Session) -> Vec<PreparedInstance> {
        self.collect_garbage();
        let sr = s.sample_rate.as_f64() as f32;
        if (sr - self.rate).abs() > 0.5 {
            // The audio thread rebuilds its engine: everything is created anew.
            let keys: Vec<(TrackId, usize)> = self.shadow.keys().copied().collect();
            for k in keys {
                self.forget(k);
            }
            self.rate = sr;
        }
        let specs = soundcraft_mix::instance_specs(s);
        let stale: Vec<(TrackId, usize)> = self.shadow.keys().filter(|k| !specs.iter().any(|x| (x.track, x.slot) == **k)).copied().collect();
        for k in stale {
            self.forget(k);
        }
        let mut out = Vec::new();
        for spec in specs {
            let key = (spec.track, spec.slot);
            let media = spec.media_key(s);
            if self.shadow.get(&key).is_some_and(|(id, ch, previous, _)| *id == spec.id && *ch == spec.ch && *previous == media) {
                continue;
            }
            self.forget(key);
            let made = spec.create(s, sr, BLOCK);
            log::debug!("plugin instance for {:?} slot {}: {} ({} ch, created: {})", spec.track, spec.slot, spec.id, spec.ch, made.is_some());
            self.shadow.insert(key, (spec.id.clone(), spec.ch, media, made.is_some()));
            if let Some(soundcraft_mix::NewInstance { mut plugin, refused_state }) = made {
                if let Some(e) = plugin.editor() {
                    self.add_editor(key, e);
                }
                if let Some(r) = plugin.state_reader() {
                    self.states.insert(key, r);
                }
                if refused_state {
                    self.refused.insert(key);
                }
                out.push(PreparedInstance { track: spec.track, slot: spec.slot, id: spec.id, ch: spec.ch, plugin });
            }
        }
        out
    }
}

#[derive(Clone, Copy)]
struct MonitorOutput {
    first: usize,
    width: usize,
    logical: [usize; MAX_CHANNELS],
}

impl MonitorOutput {
    fn from_session(session: &Session) -> Option<Self> {
        use soundcraft_model::io_paths::{monitor_output_name, output_order};
        let name = monitor_output_name(&session.edit)?;
        let path = session.outputs.iter().find(|path| path.name.eq_ignore_ascii_case(name))?;
        let width = path.format.channels().clamp(1, MAX_CHANNELS);
        let mut logical = std::array::from_fn(|index| index);
        if let Some(order) = output_order(&session.edit, &path.name, width) {
            for (channel, physical) in order.into_iter().enumerate() {
                logical[physical] = channel;
            }
        }
        Some(Self { first: usize::from(path.first_channel), width, logical })
    }
}

struct MonitorGains {
    output: Option<MonitorOutput>,
    format: soundcraft_model::ChannelFormat,
    downmix: Downmix,
    bus: Option<soundcraft_model::BusId>,
    trim: [f32; MAX_CHANNELS],
    stereo: [(f32, f32); MAX_CHANNELS],
}

impl MonitorGains {
    fn fold(&self, nch: usize, sample: impl Fn(usize) -> f32) -> [f32; 2] {
        if nch == 2 {
            return [sample(0), sample(1)];
        }
        let mut stereo = [0.0; 2];
        for (c, (left, right)) in self.stereo.iter().enumerate().take(nch) {
            let value = sample(c);
            stereo[0] += value * left;
            stereo[1] += value * right;
        }
        stereo
    }

    fn new(session: &Session) -> Self {
        use soundcraft_dsp::db_to_gain;

        let profile = Profile::read(&session.edit);
        let bus = soundcraft_model::renderer_monitor::bus(session);
        let format = bus.map_or_else(|| session.main_format(), |bus| bus.format);
        let mut gains = Self {
            output: MonitorOutput::from_session(session),
            format,
            downmix: profile.downmix,
            bus: bus.map(|bus| bus.id),
            trim: [db_to_gain(profile.trim_db[0]); MAX_CHANNELS],
            stereo: [(0.0, 0.0); MAX_CHANNELS],
        };
        let speakers = format.speakers();
        if speakers.len() == format.channels() {
            for ((trim, fold), &speaker) in gains.trim.iter_mut().zip(&mut gains.stereo).zip(speakers) {
                *trim = db_to_gain(profile.speaker_trim(speaker));
                *fold = match (profile.downmix, speaker) {
                    (Downmix::Itu | Downmix::Binaural, _) => itu_stereo_fold(speaker),
                    (Downmix::FrontPair, Speaker::L) => (1.0, 0.0),
                    (Downmix::FrontPair, Speaker::R) => (0.0, 1.0),
                    (Downmix::FrontPair, _) => (0.0, 0.0),
                };
            }
        } else {
            // Ambisonics has no discrete front channels. Its monitor decodes W to an equal pair.
            let omni = std::f32::consts::FRAC_1_SQRT_2;
            gains.stereo[0] = (omni, omni);
        }
        gains
    }
}

#[cfg(test)]
#[path = "callback/renderer_return_tests.rs"]
mod renderer_return_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "callback/hardware_insert_tests.rs"]
mod hardware_insert_tests;
