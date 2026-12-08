use super::{MeterDisplay, OutputTrouble, Player, SoundApp, Trouble};
use soundcraft_model::metering::{ClearMode, HoldMode, MeterProfile};

impl SoundApp {
    /// Whether the meters are live: during playback or while input monitoring is active.
    pub(crate) fn meters_live(&self) -> bool {
        let session = self.engine.session();
        self.engine.transport.playing
            || (self.recorder.is_some() && session.tracks.iter().any(|t| t.mixer.input_monitor || t.mixer.record_arm))
            || (self.midi_connected() && soundcraft_mix::has_midi_thru(session))
    }

    /// Reopens the audio devices with `cfg` (Setup › Playback Engine › Apply), keeping the
    /// transport position, and keeps it as `ui.audio`. Plugin instances and their editors are
    /// recreated with the new player. Refused while recording, which would lose the take; `ui.audio`
    /// then stays the configuration of the open device.
    pub fn apply_audio_config(&mut self, cfg: soundcraft_playback::AudioConfig) -> Result<(), String> {
        if self.engine.transport.recording {
            return Err(crate::localization::text("stop recording before changing the audio device").into());
        }
        self.ui.audio = cfg;
        let at = self.position();
        if let Some(p) = &self.player {
            p.stop();
            // The old player's plugin instances go away with it; their editor windows must be
            // closed here, on the main thread, or they would stay on screen orphaned.
            p.close_editors();
        }
        // The input reopens on the next record or monitor with the new choice.
        self.recorder = None;
        self.recorder_failed = false;
        let player = reopen(&mut self.player, &self.ui.audio, || soundcraft_playback::Player::with_config(self.engine.session_arc(), &self.ui.audio));
        self.attach_midi(&player);
        player.locate(at);
        self.player = Some(player);
        Ok(())
    }

    /// Open the input device once (for recording and input monitoring) and feed the player.
    pub(super) fn ensure_input(&mut self) {
        if self.recorder.is_some() || self.recorder_failed || self.player.is_none() {
            return;
        }
        let required = soundcraft_model::hardware_insert::device_widths(self.engine.session()).0;
        match soundcraft_playback::record::Recorder::open_for_session(&self.ui.audio, required, self.engine.session()) {
            Ok(r) => {
                if let Some(p) = &self.player {
                    p.set_input(std::sync::Arc::clone(&r.monitor));
                }
                self.recorder = Some(r);
            }
            Err(e) => {
                self.recorder_failed = true;
                self.ui.status = crate::localized_format!("No audio input: {e}", e = e);
            }
        }
    }

    pub(crate) fn reset_audio_input(&mut self) {
        self.recorder = None;
        self.recorder_failed = false;
        if let Some(player) = &self.player {
            player.clear_input();
        }
    }

    /// Stop the transport, keeping a take in progress, when the audio output fails.
    pub(super) fn watch_output(&mut self) {
        let Some(p) = &self.player else { return };
        let Some(trouble) = p.trouble() else { return };
        let name = p.device_name.clone();
        let (cause, then) = match trouble {
            OutputTrouble::Bug => (
                crate::localization::text("the audio engine hit an internal error (see the log)").to_string(),
                crate::localization::text("Use Reconnect audio device in Setup › Playback Engine, or restart SoundCraft."),
            ),
            OutputTrouble::Gone => (
                format!("“{}” {}", name, crate::localization::text("is unavailable")),
                crate::localization::text("Check the audio device, then use Reconnect audio device in Setup › Playback Engine."),
            ),
            OutputTrouble::Stalled => (
                format!("“{}” {}", name, crate::localization::text("stopped asking for audio")),
                crate::localization::text("Use Reconnect audio device in Setup › Playback Engine."),
            ),
        };
        let (recording, playing) = (self.engine.transport.recording, self.engine.transport.playing);
        if recording || playing {
            self.stop_play();
        }
        self.ui.status = if recording {
            crate::localized_format!("Recording stopped: {cause} The take is kept up to there. {then}", cause = cause, then = then)
        } else if playing {
            crate::localized_format!("Playback stopped: {cause} {then}", cause = cause, then = then)
        } else {
            crate::localized_format!("Audio output: {cause} {then}", cause = cause, then = then)
        };
    }

    /// Stop recording, keeping the take, when the input device or the disk fails, and say as soon
    /// as a slow disk loses input.
    pub(super) fn watch_input(&mut self) {
        let recording = self.engine.transport.recording;
        let routed = self.routed_recorder.is_some();
        let Some(r) = self.routed_recorder.as_mut().or(self.recorder.as_mut()) else { return };
        let Some(trouble) = r.trouble() else {
            let lost = r.lost_ms();
            if recording && lost > self.lost_shown {
                self.lost_shown = lost;
                self.ui.status = crate::localized_format!("The disk is too slow: this take has lost {lost} ms of input so far.", lost = lost);
            }
            return;
        };
        if recording {
            self.stop_play();
        }
        let (what, then) = match trouble {
            Trouble::Device(what) => {
                if !routed {
                    self.recorder = None;
                    self.recorder_failed = true;
                }
                (what, crate::localization::text("Reconnect it, then use Reconnect audio device in Setup › Playback Engine."))
            }
            Trouble::Disk(what) => (what, crate::localization::text("Check the disk, then record again.")),
        };
        self.ui.status = if recording {
            crate::localized_format!("Recording stopped: {what} The take is kept up to there. {then}", what = what, then = then)
        } else {
            crate::localized_format!("Audio input: {what} {then}", what = what, then = then)
        };
    }

    /// Reopen the audio devices, keeping a take in progress.
    pub fn reconnect_audio(&mut self) {
        if self.is_playing() || self.engine.transport.recording {
            self.stop_play();
        }
        if let Some(p) = &self.player {
            // Its plugin editors go with it; closed here, on the main thread (see `apply_audio_config`).
            p.close_editors();
        }
        self.recorder = None;
        self.recorder_failed = false;
        let player = reopen(&mut self.player, &self.ui.audio, || Player::with_config(self.engine.session_arc(), &self.ui.audio));
        self.attach_midi(&player);
        self.player = Some(player);
    }
}

/// How long the meters keep the last readings while no audio block arrives. Longer than the
/// longest device buffer (8192 frames at 44.1 kHz, 186 ms) plus the slowest meter poll (50 ms), so
/// a large buffer never reads as silence between its callbacks; once it has passed, the device has
/// stopped calling back (switched off, unplugged, stalled) and the meters fall to silence.
pub(super) const METER_STALE_SECS: f64 = 0.5;

/// After a meter take that `fresh`ly brought new blocks or not, at `now` (uptime, seconds): note
/// when the last block came in `last_block`, and clear `snap`'s readings once none has come for
/// [`METER_STALE_SECS`]. Otherwise the last block's levels would be fed to the meters every frame
/// and never fall.
pub(super) fn age_meters(snap: &mut soundcraft_playback::MeterSnapshot, fresh: bool, now: f64, last_block: &mut f64) {
    if fresh {
        *last_block = now;
    } else if now - *last_block >= METER_STALE_SECS {
        snap.clear_levels();
    }
}

/// Open the new device of `cfg` with `open` in place of the one in `slot`, and return it; the caller
/// stores it, which closes the old one if it is still there.
///
/// On ASIO the old device closes first: in cpal 0.18.2 a process holds one ASIO driver, and while
/// the old stream keeps it loaded the device list stops at the first other driver, so the new device
/// (even the same driver again) is often not found and the player falls back to the silent clock
/// (#1864). Elsewhere (Core Audio, WASAPI, ALSA, JACK) a device opens whatever else is open, and the
/// old one stays open until the new one is there, as before: closing first there would only make the
/// new device start cold, which on Core Audio holds Apply on the UI thread for about half a second.
fn reopen<T>(slot: &mut Option<T>, cfg: &soundcraft_playback::AudioConfig, open: impl FnOnce() -> T) -> T {
    if one_driver_per_process(cfg) {
        drop(slot.take());
    }
    open()
}

/// Whether `cfg`'s audio system opens one driver per process (ASIO in cpal 0.18.2), so the device in
/// use must close before another (or the same one again) can be found.
fn one_driver_per_process(cfg: &soundcraft_playback::AudioConfig) -> bool {
    cfg.system.as_deref().is_some_and(|s| s.eq_ignore_ascii_case("ASIO"))
}

/// Fold one reading into a strip's meter. `peak` is the stereo pair (a mono strip repeats its one
/// channel), `peaks` every channel of the strip: channels from the third on read from `peaks`.
/// `profile` carries the meter type, ballistics, hold and clip modes chosen in Preferences.
pub(super) fn feed_meter(d: &mut MeterDisplay, peak: [f32; 2], peaks: &[f32], gr: f32, dt: f32, profile: &MeterProfile) {
    use soundcraft_model::metering::MeterKind;
    let dt = if dt.is_finite() { dt.clamp(0.0, 0.5) } else { 0.0 };
    let fall = 10f32.powf(-profile.release_db_per_second * dt / 20.0);
    let alpha = if profile.integration_ms > 0.0 { 1.0 - (-dt * 1000.0 / profile.integration_ms).exp() } else { 1.0 };
    let mut clipped = false;
    // Each channel times its own hold, so activity on one channel cannot keep another's hold up.
    for c in 0..soundcraft_mix::MAX_CHANNELS {
        let v = if c < 2 { peak.get(c) } else { peaks.get(c) }.copied().filter(|v| v.is_finite()).unwrap_or(0.0).max(0.0);
        clipped |= v >= 1.0;
        match profile.kind {
            MeterKind::Peak => {
                let nv = if v >= d.level[c] { v } else { (d.level[c] * fall).max(v) };
                d.level[c] = if nv < 1e-5 { 0.0 } else { nv };
            }
            MeterKind::Integrating => {
                d.integration[c] += (v * v - d.integration[c]) * alpha;
                let nv = d.integration[c].sqrt();
                d.level[c] = if nv < 1e-5 { 0.0 } else { nv };
            }
        }
        if d.level[c] >= d.hold[c] {
            d.hold[c] = d.level[c];
            d.hold_age[c] = 0.0;
        } else {
            d.hold_age[c] += dt;
        }
        match profile.peak_hold {
            HoldMode::ThreeSeconds if d.hold_age[c] >= 3.0 => d.hold[c] = d.level[c],
            HoldMode::Infinite => {}
            HoldMode::None => d.hold[c] = d.level[c],
            HoldMode::ThreeSeconds => {}
        }
    }
    match profile.clip_clear {
        ClearMode::None => d.clip = false,
        ClearMode::Infinite => {
            if clipped {
                d.clip = true;
            }
        }
        ClearMode::ThreeSeconds => {
            if clipped {
                d.clip = true;
                d.clip_age = 0.0;
            } else if d.clip {
                d.clip_age += dt;
                if d.clip_age >= 3.0 {
                    d.clip = false;
                    d.clip_age = 0.0;
                }
            }
        }
    }
    d.gr = if gr > d.gr { gr } else { d.gr * fall };
}

#[cfg(test)]
mod tests {
    use super::{MeterDisplay, feed_meter};
    use soundcraft_model::metering::{ClearMode, HoldMode, MeterProfile};

    #[test]
    fn surround_channels_get_levels_holds_and_clip_like_the_stereo_pair() {
        let mut d = MeterDisplay::default();
        // A 5.1 strip: L R C LFE Ls Rs; the surround right channel clips.
        let peaks = [0.5, 0.4, 0.3, 0.2, 0.1, 1.0];
        feed_meter(&mut d, [0.5, 0.4], &peaks, 0.0, 0.05, &MeterProfile::default());
        assert_eq!(d.level.get(..6), Some(&peaks[..]));
        assert_eq!(d.hold.get(..6), Some(&peaks[..]));
        assert!(d.clip, "a clip on any channel lights the clip light");
        assert!(d.level.get(6..).is_some_and(|rest| rest.iter().all(|v| *v == 0.0)));
        // Silence: every channel falls back smoothly, and its peak hold stays up for now.
        feed_meter(&mut d, [0.0, 0.0], &[], 0.0, 0.05, &MeterProfile::default());
        let c = d.level.get(2).copied().unwrap_or_default();
        assert!(c > 0.0 && c < 0.3, "C falls, not drops: {c}");
        assert_eq!(d.hold.get(2).copied(), Some(0.3));
    }

    #[test]
    fn peak_holds_expire_after_three_seconds_of_silence_on_a_strip_with_unused_channels() {
        let mut d = MeterDisplay::default();
        // A stereo strip: every channel past the pair is unused and reads 0.
        feed_meter(&mut d, [0.5, 0.4], &[0.5, 0.4], 0.0, 0.05, &MeterProfile::default());
        for _ in 0..70 {
            feed_meter(&mut d, [0.0, 0.0], &[], 0.0, 0.05, &MeterProfile::default());
        }
        let l = d.hold.first().copied().unwrap_or_default();
        assert!(l < 0.5, "the L hold drops back to the falling level: {l}");
        assert_eq!(d.hold, d.level);
    }

    #[test]
    fn a_busy_channel_does_not_keep_a_silent_channels_peak_hold_up() {
        let mut d = MeterDisplay::default();
        // A 5.1 strip: L peaks once, then only C carries a steady signal.
        feed_meter(&mut d, [0.5, 0.0], &[0.5, 0.0, 0.3], 0.0, 0.05, &MeterProfile::default());
        for _ in 0..70 {
            feed_meter(&mut d, [0.0, 0.0], &[0.0, 0.0, 0.3], 0.0, 0.05, &MeterProfile::default());
        }
        let l = d.hold.first().copied().unwrap_or_default();
        assert!(l < 0.5, "the L hold expires while C plays on: {l}");
        assert_eq!(d.hold.get(2).copied(), Some(0.3));
    }

    #[test]
    fn a_meter_moving_only_past_the_stereo_pair_still_needs_repaints() {
        let mut d = MeterDisplay::default();
        assert!(!d.is_moving());
        // A 5.1 strip with signal on C only.
        feed_meter(&mut d, [0.0, 0.0], &[0.0, 0.0, 0.3], 0.0, 0.05, &MeterProfile::default());
        assert!(d.is_moving());
        // Its level has fallen away but the C hold is still up.
        d.level = Default::default();
        assert!(d.is_moving(), "the hold has yet to expire");
        d.hold = Default::default();
        assert!(!d.is_moving());
    }

    fn profile(kind: soundcraft_model::metering::MeterKind) -> MeterProfile {
        MeterProfile { kind, ..MeterProfile::default() }
    }

    fn feed_seconds(d: &mut MeterDisplay, v: f32, seconds: f32, p: &MeterProfile) {
        let blocks = (seconds / 0.05).round() as usize;
        for _ in 0..blocks {
            feed_meter(d, [v, v], &[v, v], 0.0, 0.05, p);
        }
    }

    fn db(v: f32) -> f32 {
        if v <= 1e-6 { -80.0 } else { 20.0 * v.log10() }
    }

    #[test]
    fn peak_and_integrating_meters_respond_differently_to_a_transient_and_a_sustained_tone() {
        use soundcraft_model::metering::MeterKind;
        let peak = profile(MeterKind::Peak);
        let integrating = MeterProfile { kind: MeterKind::Integrating, integration_ms: 200.0, ..peak };
        let (mut p, mut i) = (MeterDisplay::default(), MeterDisplay::default());
        // A one-block transient: the peak meter shows it at once, the integrating meter averages it.
        feed_seconds(&mut p, 0.5, 0.05, &peak);
        feed_seconds(&mut i, 0.5, 0.05, &integrating);
        assert!((p.level[0] - 0.5).abs() < 1e-6, "peak reads the transient at once");
        assert!(i.level[0] < 0.3, "the integrating meter has only averaged part of the transient: {}", i.level[0]);
        // A sustained tone: both settle at its level, the integrating meter after its window.
        feed_seconds(&mut p, 0.5, 1.0, &peak);
        feed_seconds(&mut i, 0.5, 1.0, &integrating);
        assert!((p.level[0] - 0.5).abs() < 1e-6);
        assert!((i.level[0] - 0.5).abs() < 0.02, "integration converges on a steady tone: {}", i.level[0]);
    }

    #[test]
    fn release_rate_sets_how_fast_a_peak_falls() {
        use soundcraft_model::metering::MeterKind;
        let slow = MeterProfile { release_db_per_second: 6.0, ..profile(MeterKind::Peak) };
        let fast = MeterProfile { release_db_per_second: 60.0, ..profile(MeterKind::Peak) };
        let threshold = 10f32.powf(-6.0 / 20.0);
        let time_to_threshold = |p: &MeterProfile| {
            let mut d = MeterDisplay::default();
            feed_meter(&mut d, [1.0, 1.0], &[1.0, 1.0], 0.0, 0.001, p);
            let mut elapsed: f32 = 0.0;
            while d.level[0] >= threshold && elapsed < 3.0 {
                feed_meter(&mut d, [0.0, 0.0], &[], 0.0, 0.001, p);
                elapsed += 0.001;
            }
            elapsed
        };
        let slow_time = time_to_threshold(&slow);
        let fast_time = time_to_threshold(&fast);
        assert!((slow_time - 1.0).abs() < 0.1, "−6 dB at 6 dB/s takes about a second: {slow_time}");
        assert!((fast_time - 0.1).abs() < 0.03, "−6 dB at 60 dB/s takes about a tenth: {fast_time}");
        let (mut s, mut f) = (MeterDisplay::default(), MeterDisplay::default());
        feed_seconds(&mut s, 1.0, 0.05, &slow);
        feed_seconds(&mut f, 1.0, 0.05, &fast);
        feed_seconds(&mut s, 0.0, 0.2, &slow);
        feed_seconds(&mut f, 0.0, 0.2, &fast);
        assert!(db(s.level[0]) > db(f.level[0]) + 6.0, "slow {} dB, fast {} dB", db(s.level[0]), db(f.level[0]));
    }

    #[test]
    fn integration_window_sets_how_quickly_a_tone_reaches_its_level() {
        use soundcraft_model::metering::MeterKind;
        let short = MeterProfile { kind: MeterKind::Integrating, integration_ms: 50.0, ..profile(MeterKind::Peak) };
        let long = MeterProfile { kind: MeterKind::Integrating, integration_ms: 800.0, ..profile(MeterKind::Peak) };
        let (mut s, mut l) = (MeterDisplay::default(), MeterDisplay::default());
        feed_seconds(&mut s, 0.5, 0.1, &short);
        feed_seconds(&mut l, 0.5, 0.1, &long);
        assert!(s.level[0] > l.level[0] * 1.5, "short window {} vs long window {}", s.level[0], l.level[0]);
        feed_seconds(&mut s, 0.5, 4.0, &short);
        feed_seconds(&mut l, 0.5, 4.0, &long);
        assert!((s.level[0] - l.level[0]).abs() < 0.01, "both converge on a sustained tone");
    }

    #[test]
    fn peak_hold_modes_hold_for_three_seconds_indefinitely_or_not_at_all() {
        use soundcraft_model::metering::MeterKind;
        for (mode, expect_hold) in [(HoldMode::ThreeSeconds, false), (HoldMode::Infinite, true), (HoldMode::None, false)] {
            let p = MeterProfile { peak_hold: mode, ..profile(MeterKind::Peak) };
            let mut d = MeterDisplay::default();
            feed_seconds(&mut d, 0.7, 0.05, &p);
            feed_seconds(&mut d, 0.0, 3.5, &p);
            if expect_hold {
                assert!((d.hold[0] - 0.7).abs() < 1e-6, "{mode:?} keeps the peak");
            } else {
                assert!(d.hold[0] <= d.level[0] + 1e-6, "{mode:?} lets the hold fall with the level");
            }
        }
    }

    #[test]
    fn clip_indication_can_expire_stay_or_be_disabled() {
        use soundcraft_model::metering::MeterKind;
        for (mode, expect_clip) in [(ClearMode::ThreeSeconds, false), (ClearMode::Infinite, true), (ClearMode::None, false)] {
            let p = MeterProfile { clip_clear: mode, ..profile(MeterKind::Peak) };
            let mut d = MeterDisplay::default();
            feed_seconds(&mut d, 1.2, 0.05, &p);
            assert!((d.level[0] - 1.2).abs() < 1e-6, "{mode:?} leaves the measured level alone");
            if mode != ClearMode::None {
                assert!(d.clip, "{mode:?} lights the clip indication");
            }
            feed_seconds(&mut d, 0.0, 3.5, &p);
            assert_eq!(d.clip, expect_clip, "{mode:?} clip indication after silence");
            assert!(d.level[0] < 1e-4, "{mode:?} leaves the level fall alone: {}", d.level[0]);
        }
    }

    #[test]
    fn a_misbehaving_plugin_cannot_stick_a_meter() {
        let mut d = MeterDisplay::default();
        // Non-finite readings on the stereo pair and past it read as silence, not as a clip.
        feed_meter(&mut d, [f32::NAN, f32::INFINITY], &[f32::NAN, f32::INFINITY, f32::NAN, f32::NEG_INFINITY], 0.0, 0.05, &MeterProfile::default());
        assert!(d.level.iter().chain(&d.hold).all(|v| *v == 0.0) && !d.clip, "{d:?}");
        // And the next good reading shows on every channel.
        feed_meter(&mut d, [0.5, 0.4], &[0.5, 0.4, 0.3, 0.2], 0.0, 0.05, &MeterProfile::default());
        assert_eq!(d.level.get(..4), Some(&[0.5, 0.4, 0.3, 0.2][..]));
        assert_eq!(d.hold.get(..4), Some(&[0.5, 0.4, 0.3, 0.2][..]));
    }
}

/// Whether a track needs the audio input opened: an audio track (or an aux) that is
/// record-enabled or input-monitored. A MIDI or instrument track listens to MIDI devices, so
/// arming one does not open an audio device or complain that there is none.
pub(super) fn wants_audio_input(s: &soundcraft_model::Session) -> bool {
    soundcraft_model::hardware_insert::active(s)
        || s.tracks.iter().any(|t| {
            !t.kind.is_midi()
                && !matches!(t.mixer.input, soundcraft_model::Route::Bus(_))
                && (!soundcraft_model::renderer_returns::is_return(&t.mixer.input) || soundcraft_model::renderer_returns::live(s, t).is_some())
                && (t.mixer.input_monitor || (t.mixer.record_arm && !soundcraft_engine::record_safe(&s.edit, t.id)))
                && !soundcraft_model::inactive_inputs(&s.edit).any(|id| id == t.id)
        })
}

#[cfg(test)]
mod reopen_tests {
    use super::reopen;
    use soundcraft_playback::AudioConfig;
    use std::cell::Cell;
    use std::rc::Rc;

    /// A fake audio system. `one_driver` models ASIO in cpal 0.18.2: while a stream holds the
    /// driver, looking a device up by name finds nothing. Without it, any device opens.
    #[derive(Default)]
    struct FakeHost {
        one_driver: bool,
        open_streams: Rc<Cell<u32>>,
        opened_while_another_was_open: Cell<u32>,
    }

    /// An open stream; dropping it closes it (and releases an ASIO driver).
    struct Stream(Rc<Cell<u32>>);

    impl Drop for Stream {
        fn drop(&mut self) {
            self.0.set(self.0.get() - 1);
        }
    }

    /// A player: its stream when the device was found, else the silent clock (no stream).
    struct FakePlayer {
        stream: Option<Stream>,
    }

    impl FakeHost {
        fn open(&self) -> FakePlayer {
            if self.open_streams.get() > 0 {
                self.opened_while_another_was_open.set(self.opened_while_another_was_open.get() + 1);
                if self.one_driver {
                    return FakePlayer { stream: None };
                }
            }
            self.open_streams.set(self.open_streams.get() + 1);
            FakePlayer { stream: Some(Stream(Rc::clone(&self.open_streams))) }
        }
    }

    fn config(system: &str) -> AudioConfig {
        AudioConfig { system: Some(system.into()), output: Some("ASIO4ALL v2".into()), ..AudioConfig::default() }
    }

    /// Apply, Apply, Reconnect: each step opens the device of `cfg` in place of the open one, as
    /// `apply_audio_config` and `reconnect_audio` do. Returns whether each step found the device.
    fn apply_apply_reconnect(host: &FakeHost, cfg: &AudioConfig) -> Vec<bool> {
        let mut player = Some(host.open());
        assert!(player.as_ref().is_some_and(|p| p.stream.is_some()), "the first open finds the device");
        let mut found = Vec::new();
        for _ in ["first Apply", "second Apply", "Reconnect"] {
            let new = reopen(&mut player, cfg, || host.open());
            found.push(new.stream.is_some());
            player = Some(new);
        }
        found
    }

    #[test]
    fn on_asio_every_apply_and_reconnect_finds_the_device() {
        let host = FakeHost { one_driver: true, ..FakeHost::default() };
        assert_eq!(apply_apply_reconnect(&host, &config("ASIO")), [true, true, true], "no step falls back to the silent clock");
        assert_eq!(host.opened_while_another_was_open.get(), 0, "the old stream released the driver before each lookup");
    }

    #[test]
    fn elsewhere_the_old_device_stays_open_until_the_new_one_is_there() {
        for system in ["CoreAudio", "WASAPI"] {
            let host = FakeHost::default();
            assert_eq!(apply_apply_reconnect(&host, &config(system)), [true, true, true]);
            assert_eq!(host.opened_while_another_was_open.get(), 3, "{system}: each new device opened before the old one closed, as before");
        }
    }
}

#[cfg(test)]
mod audio_input_tests {
    use super::wants_audio_input;
    use soundcraft_model::{ChannelFormat, Session, TrackKind};

    #[test]
    fn only_audio_tracks_ask_for_the_audio_input() {
        let mut s = Session::default();
        let synth = s.add_track(TrackKind::Instrument, ChannelFormat::Stereo, None);
        let midi = s.add_track(TrackKind::Midi, ChannelFormat::Stereo, None);
        let vox = s.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
        assert!(!wants_audio_input(&s));
        s.track_mut(synth).unwrap().mixer.record_arm = true;
        s.track_mut(midi).unwrap().mixer.input_monitor = true;
        assert!(!wants_audio_input(&s), "armed and monitored MIDI tracks listen to MIDI devices");
        s.track_mut(vox).unwrap().mixer.input_monitor = true;
        assert!(wants_audio_input(&s));
        s.track_mut(vox).unwrap().mixer.input_monitor = false;
        s.track_mut(vox).unwrap().mixer.record_arm = true;
        assert!(wants_audio_input(&s));
    }
}

#[cfg(test)]
mod meter_tests {
    use super::{METER_STALE_SECS, MeterDisplay, age_meters, feed_meter};
    use soundcraft_mix::StripMeter;
    use soundcraft_model::TrackId;
    use soundcraft_model::metering::MeterProfile;
    use soundcraft_playback::MeterSnapshot;

    /// Runs the UI's meter loop for `secs` at 60 frames a second, polling at 20 Hz as the Edit
    /// window does; `blocks(prev, now)` says whether a block (with `peak`) arrived since the
    /// previous poll.
    fn run(secs: f64, peak: [f32; 2], blocks: impl Fn(f64, f64) -> bool) -> (MeterDisplay, f32) {
        let t = TrackId(1);
        let mut snap = MeterSnapshot::default();
        let mut d = MeterDisplay::default();
        let (mut last_block, mut last_poll, mut lowest) = (f64::NEG_INFINITY, f64::NEG_INFINITY, f32::INFINITY);
        let dt = 1.0 / 60.0;
        let mut now = 0.0;
        while now < secs {
            if now - last_poll >= 1.0 / 20.0 {
                let fresh = blocks(last_poll.max(-1e-9), now);
                if fresh {
                    let m = snap.tracks.entry(t).or_insert_with(StripMeter::default);
                    m.peak = peak;
                    m.peaks = peak.to_vec();
                }
                age_meters(&mut snap, fresh, now, &mut last_block);
                last_poll = now;
            }
            let (peak, peaks) = snap.tracks.get(&t).map_or(([0.0; 2], Vec::new()), |m| (m.peak, m.peaks.clone()));
            feed_meter(&mut d, peak, &peaks, 0.0, dt as f32, &MeterProfile::default());
            if now > 0.0 {
                lowest = lowest.min(d.level[0]);
            }
            now += dt;
        }
        (d, lowest)
    }

    #[test]
    fn meters_fall_to_silence_when_the_device_stops_calling_back() {
        // Blocks come for a second, then the device is switched off: no callback ever again.
        let (d, _) = run(6.0, [0.4; 2], |_, now| now < 1.0);
        assert!(d.level.iter().chain(&d.hold).all(|v| *v == 0.0), "the meter still reads {d:?}");
    }

    /// A silent channel does not keep the other channel's peak hold up: 0.0 meets a hold of 0.0
    /// every frame, which must not restart the other channel's hold time.
    #[test]
    fn a_silent_channel_does_not_keep_the_other_channels_peak_hold() {
        let (d, _) = run(6.0, [0.4, 0.0], |_, now| now < 1.0);
        assert!(d.level.iter().chain(&d.hold).all(|v| *v == 0.0), "the meter still reads {d:?}");
    }

    #[test]
    fn a_large_device_buffer_keeps_the_meters_up_between_callbacks() {
        // 8192 frames at 44.1 kHz: one block every 186 ms, several polls without one.
        let period = 8192.0 / 44_100.0;
        assert!(period + 1.0 / 20.0 < METER_STALE_SECS);
        let (d, lowest) = run(3.0, [0.4; 2], |prev, now| (now / period).floor() > (prev / period).floor());
        assert!(lowest >= 0.4 && d.level[0] >= 0.4, "the meter dropped to {lowest} between callbacks");
    }
}
