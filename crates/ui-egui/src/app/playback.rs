use super::audio::{age_meters, feed_meter};
use super::plugins::failed_plugin_status;
use super::{Gesture, MainWindow, MeterDisplay, Range, Samples, SoundApp, TrackId, TransportRequest, json};
use soundcraft_engine::io::{RecordingFallback, TakePlanError};
use soundcraft_model::{
    AutomationLaneAccess::Write, VOLUME_TRIM_PARAM_ID, audio_pull::AudioPull, automation_lane_enabled, automation_volume_reads,
    automation_write_safe, metering::MeterConfig, volume_trim_fader, volume_trim_lane, volume_trim_writes,
};

use std::path::{Path, PathBuf};

/// Record preparation parks the armed takes without starting the transport.
const PREPARED_FLAG: &str = "transport.prepared";
/// A Record request from the Prepare Record command.
const PREPARE_ONLY_FLAG: &str = "transport.prepare_only";
/// A count-in is rolling before the take starts.
const COUNT_IN_FLAG: &str = "transport.count_in";
/// Whether click was on before a count-in forced it for the count.
const COUNT_IN_CLICK_VALUE: &str = "transport.count_in_click";
/// Whether click was limited to record before a count-in forced it on.
const COUNT_IN_ONLY_VALUE: &str = "transport.count_in_click_only_record";
/// Stop discards the pass instead of placing it.
const CANCEL_TAKE_FLAG: &str = "transport.cancel_take";
const PRE_ROLL_DISABLED_FLAG: &str = "options.pre_roll_disabled";
const POST_ROLL_DISABLED_FLAG: &str = "options.post_roll_disabled";

mod latch_resume;
mod ltc_input;
mod track_punch;
pub(crate) use track_punch::TrackPunch;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod renderer_punch_tests;

#[cfg(test)]
mod idle_meter_profile_tests {
    use super::*;
    use soundcraft_model::{ChannelFormat, TrackKind};

    /// Stopped meters decay with their own profile: the Master strip keeps the integrating
    /// release even when the session's track meters are peak meters.
    #[test]
    fn idle_master_meter_keeps_the_independent_master_profile() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        let master = app.engine.session_mut().add_track(TrackKind::Master, ChannelFormat::Stereo, Some("Master"));
        let audio = app.engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Audio"));
        app.run(
            "setup.meter",
            json!({"action": "set", "linked": false, "track_kind": "peak", "master_kind": "integrating", "integration_ms": 2000.0}),
        )
        .unwrap();
        let seeded = || {
            let mut d = MeterDisplay::default();
            for channel in 0..2 {
                d.level[channel] = 0.5;
                d.hold[channel] = 0.5;
                d.integration[channel] = 0.25;
            }
            d
        };
        app.meters.insert(master, seeded());
        app.meters.insert(audio, seeded());
        app.handle_transport(0.1);
        let master_level = app.meters.get(&master).unwrap().level[0];
        let audio_level = app.meters.get(&audio).unwrap().level[0];
        assert!(master_level > 0.45, "the Master meter integrates its release: {master_level}");
        assert!(audio_level < 0.4, "the audio track keeps the fast peak release: {audio_level}");
    }
}

const AUTOMATION_PASS: &str = "automation_pass";

#[derive(Clone, Copy)]
enum RecordStart {
    Local,
    AtTimecode(Samples),
    Bounded(Range),
}

fn is_paired_instrument_return(session: &soundcraft_model::Session, bus: soundcraft_model::BusId) -> bool {
    use soundcraft_model::{Route, TrackKind, plugin_aux};
    let target = Route::Bus(bus);
    let mut sources = session.tracks.iter().filter(|track| !track.inactive && track.mixer.output == target);
    let paired = sources.next().is_some_and(|track| track.kind == TrackKind::Instrument && track.mixer.record_arm && track.instrument.is_some());
    paired
        && sources.next().is_none()
        && !session
            .tracks
            .iter()
            .filter(|track| !track.inactive)
            .flat_map(|track| track.mixer.sends.iter().flatten())
            .any(|send| !send.mute && send.target == target)
        && !plugin_aux::routes(&session.edit).any(|route| route.bus == bus)
}

fn arm_capture(
    recorder: &mut soundcraft_playback::record::Recorder,
    destinations: Vec<(TrackId, Vec<usize>, PathBuf)>,
    files: soundcraft_playback::record::TakeFiles,
    split_mono: bool,
    session_rate: u32,
    bounded: Option<Samples>,
) -> Result<(), String> {
    if let Some(samples) = bounded {
        let frames = (u128::from(samples.unsigned_abs()) * u128::from(recorder.sample_rate)).div_ceil(u128::from(session_rate));
        let frames = u64::try_from(frames).map_err(|_| "Auto Edit capture length exceeds the recorder limit")?;
        recorder.arm_bounded_in_existing_folders(destinations, files, split_mono, frames)
    } else {
        recorder.arm_in_existing_folders(destinations, files, split_mono)
    }
}

/// Whether another automation-write pass is due: the transport moved at least
/// `step` since `last` in either direction. `last == i64::MIN` marks "never
/// written", so the first pass after (re)start is always due. Saturating
/// arithmetic keeps restarts and loop wraps overflow-free: the previous
/// `(pos - last).abs()` panicked in debug builds on the first playing frame,
/// when `last` is still `i64::MIN`.
pub(crate) fn automation_step_due(pos: Samples, last: Samples, step: Samples) -> bool {
    last == i64::MIN || pos.saturating_sub(last) >= step || last.saturating_sub(pos) >= step
}

fn volume_uses_touch(mode: soundcraft_model::AutomationMode) -> bool {
    matches!(mode, soundcraft_model::AutomationMode::Touch | soundcraft_model::AutomationMode::TouchLatch)
}

fn latch_prime_param_id(param: &soundcraft_model::AutoParam) -> Option<String> {
    use soundcraft_model::AutoParam;
    match *param {
        AutoParam::Volume => Some("volume".into()),
        AutoParam::SendLevel(slot) => Some(format!("send_{}_level", char::from(b'a' + slot))),
        AutoParam::SendPan(slot) => Some(format!("send_{}_pan", char::from(b'a' + slot))),
        _ => None,
    }
}

fn latched_control_value(track: &soundcraft_model::Track, param: &soundcraft_model::AutoParam) -> Option<f32> {
    use soundcraft_model::AutoParam;
    match *param {
        AutoParam::Volume => Some(track.mixer.volume_db),
        AutoParam::SendLevel(slot) | AutoParam::SendPan(slot) => {
            let send = track.mixer.sends.get(usize::from(slot))?.as_ref()?;
            Some(if matches!(param, AutoParam::SendLevel(_)) { send.level_db } else { send.pan })
        }
        _ => None,
    }
}

fn vca_ride_enabled(session: &soundcraft_model::Session, track: &soundcraft_model::Track) -> bool {
    use soundcraft_model::{AUTOMATION_SUSPENDED, AutoParam, AutomationLaneAccess::Read, AutomationMode, AutomationWriteType};
    track.mixer.vca.is_some()
        && session.edit.flag(&soundcraft_model::vca_ride_flag(track.id))
        && matches!(track.mixer.automation_mode, AutomationMode::Write | AutomationMode::Touch | AutomationMode::Latch | AutomationMode::TouchLatch)
        && !track.inactive
        && !session.edit.flag(AUTOMATION_SUSPENDED)
        && !session.edit.flag(AutomationWriteType::Volume.disarmed_flag())
        && !automation_write_safe(&session.edit, track.id)
        && automation_lane_enabled(&session.edit, Read, track.id, &AutoParam::Volume)
        && automation_lane_enabled(&session.edit, Write, track.id, &AutoParam::Volume)
}

fn trim_lane(track: &soundcraft_model::Track, slot: Option<usize>) -> Option<&soundcraft_model::AutomationLane> {
    slot.map_or_else(|| volume_trim_lane(track), |slot| soundcraft_model::send_trim_lane(track, slot))
}

impl SoundApp {
    pub fn is_playing(&self) -> bool {
        self.engine.transport.playing
    }

    pub(crate) fn cancel_scrub(&mut self) {
        if matches!(self.gesture, Some(Gesture::Scrub { .. } | Gesture::TrimStart { audition: true, .. } | Gesture::TrimEnd { audition: true, .. })) {
            self.gesture = None;
            if let Some(player) = &self.player {
                player.stop_scrub();
            }
        }
    }

    /// Why the last Record press did nothing, for a few seconds and while it still holds.
    pub(crate) fn record_hint(&self) -> Option<&'static str> {
        let (at, why) = self.record_hint?;
        let fresh = self.last_frame.unwrap_or_default() - at < 4.0;
        (fresh && !self.engine.session().tracks.iter().any(|t| t.mixer.record_arm)).then_some(why)
    }

    /// Current transport position (playhead while playing, else the edit insertion).
    pub fn position(&self) -> Samples {
        #[cfg(not(target_arch = "wasm32"))]
        if !self.engine.transport.playing && self.transport_link.has_remote_position() {
            return self.engine.transport.position;
        }
        if self.engine.transport.playing || self.waiting_for_midi_note {
            self.engine.transport.position
        } else {
            self.engine.session().edit.selection.start
        }
    }

    /// The note pairs played on live inputs recently, positioned against the current playhead.
    pub(crate) fn recent_midi_notes(&self) -> Vec<serde_json::Value> {
        let Some(inputs) = &self.midi_inputs else { return Vec::new() };
        let now = inputs.feed().clock();
        let s = self.engine.session();
        let rate = s.sample_rate.hz() as f64;
        let playhead = self.position();
        let at = |micros: i64| {
            let back = ((now.saturating_sub(micros)) as f64 * rate / 1_000_000.0).round() as i64;
            playhead.saturating_sub(back).max(0)
        };
        let mut open = std::collections::BTreeMap::<u8, (i64, u8)>::new();
        let mut out = Vec::new();
        let mut note = |pitch: u8, velocity: u8, start: Samples, end: Samples| {
            let start_ticks = s.tempo.samples_to_ticks(start, s.sample_rate);
            let end_ticks = s.tempo.samples_to_ticks(end.max(start + 1), s.sample_rate);
            out.push(json!({
                "pitch": pitch,
                "velocity": velocity.max(1),
                "start": start,
                "length_ticks": end_ticks.saturating_sub(start_ticks).max(1),
            }));
        };
        for (micros, pitch, velocity, on) in inputs.feed().recent_notes() {
            if on {
                open.insert(pitch, (micros, velocity));
            } else if let Some((started, velocity)) = open.remove(&pitch) {
                note(pitch, velocity, at(started), at(micros));
            }
        }
        for (pitch, (started, velocity)) in open {
            note(pitch, velocity, at(started), playhead);
        }
        out
    }

    pub(crate) fn picture_link_playing(&self) -> Option<bool> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.transport_link.picture_playing()
        }
        #[cfg(target_arch = "wasm32")]
        {
            None
        }
    }

    pub(crate) fn picture_position(&self) -> Samples {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(at) = self.transport_link.picture_position(self.engine.session().sample_rate.as_f64()) {
            return at;
        }
        if let Some((position, _)) = self.picture_ltc {
            return position;
        }
        if self.engine.transport.playing
            && let Some(at) = self.player.as_ref().and_then(crate::Player::picture_position)
        {
            return at;
        }
        self.position()
    }

    fn local_audio_pull(&self) -> Option<AudioPull> {
        let session = self.engine.session();
        if self.engine.transport.recording
            || self.online_external_timecode()
            || self.deck_rehearsal
            || matches!(self.engine.deck_remote_status(), soundcraft_engine::deck::RemoteStatus::Following)
            || self.player.as_ref().is_some_and(|player| player.speed() != 1.0)
        {
            return None;
        }
        Some(AudioPull::configured(session))
    }

    /// Prepare the playback graph while stopped. The next Play reuses this snapshot instead of
    /// handing the session to the audio engine again.
    fn prime_playback(&mut self) {
        if self.is_playing() || self.engine.transport.recording {
            self.ui.status = crate::localization::text("Stop the transport before priming playback.").into();
            return;
        }
        if let Some(player) = &self.player {
            // Set the flag before taking the snapshot: mutating the session after the player
            // holds it would copy the session and leave the primed snapshot behind.
            self.engine.session_mut().edit.set_flag("transport.play_prepared", true);
            let session = self.playback_session();
            player.update_session(std::sync::Arc::clone(&session));
            self.primed_playback = Some(session);
            self.ui.status = crate::localization::text("Playback prepared").into();
        } else {
            self.ui.status = crate::localization::text("Playback priming needs an audio output engine.").into();
        }
    }

    fn clear_primed_playback(&mut self) {
        if self.primed_playback.take().is_some() {
            self.engine.session_mut().edit.set_flag("transport.play_prepared", false);
        }
    }

    fn start_local_play(&mut self, from: Samples, end: Option<Samples>, looped: Option<Range>) {
        let session = self.engine.session();
        if !self.is_playing()
            && self.ui.show_video
            && crate::video_track::online(session)
            && soundcraft_engine::cmd::picture_start_buffer(session) > 0
            && !self.online_external_timecode()
            && !matches!(self.engine.deck_remote_status(), soundcraft_engine::deck::RemoteStatus::Following)
            && crate::video_track::picture_at(session, from).is_some_and(|picture| picture.path.is_ok())
        {
            self.cancel_picture_start();
            self.pending_picture_start = Some(crate::state::PendingPictureStart { from, end, looped, deadline: self.uptime + 2.0 });
            self.ui.status = crate::localization::text("Preparing picture playback").into();
        } else {
            self.start_play_with_audio_pull(from, end, looped, self.local_audio_pull());
        }
    }

    fn cancel_picture_start(&mut self) {
        if self.pending_picture_start.take().is_some() {
            self.video.cancel_prime();
            if self.ui.status == crate::localization::text("Preparing picture playback") {
                self.ui.status = crate::localization::text("Picture preparation canceled").into();
            }
        }
    }

    pub(super) fn advance_picture_start(&mut self, ctx: &egui::Context) {
        let Some(pending) = &self.pending_picture_start else { return };
        self.video.poll(ctx);
        let session = self.engine.session_arc();
        let frames = soundcraft_engine::cmd::picture_start_buffer(&session);
        let result = if let Some(result) = self.video.take_prime() {
            Some(result)
        } else if self.uptime >= pending.deadline || !self.ui.show_video || !crate::video_track::online(&session) || frames == 0 {
            Some(Err("picture preparation unavailable".to_owned()))
        } else if self.video.is_priming() {
            None
        } else {
            let preview = crate::video_track::PreviewOptions {
                raster: soundcraft_engine::cmd::picture_raster(&session),
                space: soundcraft_engine::cmd::picture_viewing_space(&session),
                quality: soundcraft_engine::cmd::picture_preview_quality(&session),
                accelerate: self.ui.video_accelerate,
            };
            if crate::video_track::picture_at(&session, pending.from)
                .is_some_and(|picture| self.video.begin_prime(ctx, &picture, picture.target.secs_at(pending.from), frames, preview))
            {
                None
            } else {
                Some(Err("picture could not be prepared".to_owned()))
            }
        };
        if let Some(result) = result
            && let Some(pending) = self.pending_picture_start.take()
        {
            self.video.cancel_prime();
            self.start_play_with_audio_pull(pending.from, pending.end, pending.looped, self.local_audio_pull());
            self.ui.status = match result {
                Ok(count) => crate::localized_format!("Prepared picture frames: {count}", count = count),
                Err(_) => crate::localization::text("Playback started without a picture buffer").into(),
            };
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(10));
        }
    }

    fn start_play(&mut self, from: Samples, end: Option<Samples>, looped: Option<Range>) {
        self.start_play_with_audio_pull(from, end, looped, None);
    }

    /// Start a beat-following cue without changing the saved timeline or edit selection.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn start_tempo_peer_playback(&mut self, at: Samples, speed: f32) {
        if let Some(player) = &self.player {
            player.set_speed(speed);
        }
        self.start_play(at, None, None);
    }

    fn start_play_with_audio_pull(&mut self, from: Samples, end: Option<Samples>, looped: Option<Range>, pull: Option<AudioPull>) {
        self.cancel_picture_start();
        self.cancel_scrub();
        self.video.reset_presentation();
        self.last_pulled_picture_position = None;
        let session = self.playback_session();
        let primed = self.primed_playback.as_ref().is_some_and(|prepared| std::sync::Arc::ptr_eq(prepared, &session));
        self.clear_primed_playback();
        if let Some(p) = &self.player {
            if !primed {
                p.update_session(session);
            }
            let fade = soundcraft_engine::cmd::monitor_start_fade_ms(self.engine.session());
            if let Some(pull) = pull {
                p.play_local_with_monitor_fade(from, end, looped, pull, fade);
            } else {
                p.play_with_monitor_fade(from, end, looped, fade);
            }
        } else {
            self.sim = Some((from, end, looped));
        }
        // The loop as the audio engine takes it: a range too short to loop is played once.
        self.play_loop = looped.filter(|l| soundcraft_playback::loops(*l));
        self.mark_play_started(from);
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn apply_linked_transport(&mut self, remote: crate::transport_link::TransportState) {
        let (at, playing) = (remote.at, remote.playing);
        let forced = self.transport_link.remote.as_ref().is_none_or(|prior| prior.jump != remote.jump || !prior.playing);
        if self.transport_link.share_selection
            && let Some(range) = remote.selection
            && soundcraft_engine::cmd::dynamic_playback_range(self.engine.session()) != range
        {
            // This changes the playback bounds, not selected tracks or clips. Preserve the
            // document's Timeline/Edit Selection link policy.
            let edit = &mut self.engine.session_mut().edit;
            edit.timeline_selection = range;
            if edit.link_timeline_edit {
                edit.selection = range;
            }
        }
        self.transport_link.remote = Some(remote);
        if playing && !self.is_playing() {
            self.cancel_picture_start();
            self.start_play(at, None, None);
            self.transport_link.drives_playback = true;
        } else if !playing && self.is_playing() {
            self.stop_play();
            self.transport_link.drives_playback = false;
        }
        if playing {
            let session = self.engine.session();
            let frame = session.frame_rate.samples_at_frame(1, session.sample_rate).max(1);
            if forced || self.position().abs_diff(at) > frame as u64 {
                if self.position() != at {
                    self.engine.transport_requests.push(TransportRequest::Locate(at));
                    self.apply_transport_requests();
                }
                self.transport_link.drives_playback = true;
            }
        } else {
            self.engine.transport.position = at;
        }
    }

    fn mark_play_started(&mut self, from: Samples) {
        self.engine.transport.playing = true;
        self.engine.transport.position = from;
        self.break_automation_write_span();
        if self.live_automation_writes_allowed() && self.latch_punch_at.is_none_or(|punch| from >= punch) {
            self.begin_primed_latch(from);
        }
        // A fresh start resumes the playhead follow: clear a manual hold and
        // re-sync the follow tracker so the current view is not mistaken for
        // an outside move on the first frame.
        self.edit_layout.follow_hold = false;
        self.edit_layout.last_scroll = self.engine.session().edit.zoom.scroll;
        self.edit_layout.last_follow_to = None;
    }

    pub(crate) fn stop_play(&mut self) {
        self.cancel_count_in();
        self.cancel_prepared_recording();
        self.cancel_picture_start();
        self.cancel_online_recording();
        self.midi_chase_clock = None;
        self.midi_freewheeling = false;
        if self.is_playing() {
            self.remember_resumable_latch();
        }
        let end = self.player.as_ref().and_then(crate::Player::picture_position).unwrap_or(self.engine.transport.position);
        self.video.finish_presentation_span(end);
        self.last_pulled_picture_position = None;
        self.waiting_for_midi_note = false;
        let write_final_point = self.automation_recording_allowed();
        let restore_playlist = self.engine.cancel_playlist_range_preview();
        let restore_scene = self.engine.cancel_scene_preview();
        self.finish_mute_holds();
        self.cancel_scrub();
        if let Some(p) = &self.player {
            // Half-speed is a separate command. Stop must not leave that rate for the next Play.
            p.set_speed(1.0);
            p.stop_file_preview();
            p.stop();
        }
        if restore_playlist || restore_scene {
            self.refresh_playback_monitor();
        }
        let was_recording = self.engine.transport.recording;
        if was_recording {
            self.finish_recording();
        }
        self.sim = None;
        self.play_loop = None;
        self.engine.transport.playing = false;
        self.engine.transport.recording = false;
        if was_recording {
            self.engine.apply_record_locks_after_stop(self.ui.release_input_on_disarm);
        }
        self.clear_latch_primes();
        if write_final_point {
            self.write_automation();
        } else {
            self.automation_write_end = None;
            self.finish_automation_pass();
        }
        self.automation_write_end = None;
        // A pass interrupted by Preview, Suspend, or record policy may bypass the usual writer exit.
        self.coalesce_completed_trim();
        let stop_at = self.engine.transport.position;
        let rehearsing = std::mem::take(&mut self.deck_rehearsal);
        let selection_preview = std::mem::take(&mut self.selection_preview);
        // Snapshot the session flags first: `session_mut` below needs a
        // mutable borrow, so no session borrow may span it.
        let (follow_insertion, after_playback) = {
            let s = self.engine.session();
            (s.edit.insertion_follows_playback, s.edit.scrolling == "after_playback")
        };
        #[cfg(not(target_arch = "wasm32"))]
        let follow_insertion = follow_insertion && (self.transport_link.remote.is_none() || self.transport_link.picture_link_active());
        if follow_insertion && !rehearsing && !selection_preview {
            let pos = self.engine.transport.position;
            self.engine.session_mut().edit.selection = Range::point(pos);
        }
        if after_playback {
            // After Playback never scrolls while playing, so bring the stopped
            // position into view now (only if it is off-screen); every other
            // mode keeps its view.
            let at = stop_at.max(0);
            let (scroll, spp) = {
                let z = &self.engine.session().edit.zoom;
                (z.scroll, z.samples_per_px.max(0.01))
            };
            let width = f64::from(self.edit_layout.timeline[2] - self.edit_layout.timeline[0]).max(0.0);
            let end = scroll.saturating_add((width * spp) as Samples);
            if at < scroll || at >= end {
                let _ = self.engine.execute("view.scroll", &json!({ "to": at }));
            }
        }
        self.edit_layout.follow_hold = false;
    }

    pub(crate) fn retry_recording_allocation(&mut self, document: u64, tracks: &[TrackId], directory: &Path) -> bool {
        if self.doc_epoch != document || self.engine.transport.recording {
            self.ui.status = crate::localization::text("Start a new recording to recover its allocation.").into();
            return true;
        }
        self.start_recording(Some(RecordingFallback { tracks, directory }))
    }

    fn play_with_record_lock(&mut self) {
        if self.engine.transport.record_ready
            && (soundcraft_engine::io::records_audio(&self.engine) || soundcraft_engine::io::records_midi(&self.engine))
        {
            self.start_recording(None);
        } else {
            self.play_from_selection();
        }
    }

    fn toggle_recording(&mut self) {
        if self.engine.transport.recording && self.is_playing() && self.engine.session().edit.flag("options.quick_punch") {
            let at = self.position();
            if let Some(start) = self.quick_punch_start.take() {
                if at > start {
                    self.quick_punch_spans.push(Range::new(start, at));
                }
                self.ui.status = crate::localization::text("QuickPunch out").into();
            } else {
                self.quick_punch_start = Some(at);
                self.ui.status = crate::localization::text("QuickPunch in").into();
            }
            return;
        }
        if !self.track_punches.is_empty() {
            self.finish_track_punches();
            return;
        }
        if self.cancel_online_recording() {
            self.ui.status = crate::localization::text("Online recording canceled").into();
            return;
        }
        if self.engine.session().edit.flag(PREPARE_ONLY_FLAG) {
            self.engine.session_mut().edit.set_flag(PREPARE_ONLY_FLAG, false);
            self.prepare_recording();
            return;
        }
        if self.engine.session().edit.flag(PREPARED_FLAG) {
            self.engine.session_mut().edit.set_flag(PREPARED_FLAG, false);
            let takes = self.take_plan.take().map_or_else(Vec::new, |plan| plan.takes);
            self.take_plan = None;
            self.begin_recording(takes, false, RecordStart::Local);
            return;
        }
        let playing = self.is_playing();
        if self.engine.transport.recording {
            if playing {
                // Punching out places the take while playback keeps running.
                self.finish_recording();
            } else {
                self.stop_play();
                self.engine.transport.record_ready = false;
            }
        } else if self.engine.transport.record_ready && !playing {
            self.engine.transport.record_ready = false;
        } else {
            self.start_recording(None);
        }
    }

    /// Open the inputs and park the takes for the armed tracks without rolling the transport or
    /// writing audio. The next Record starts the pass from the same plan.
    fn prepare_recording(&mut self) -> bool {
        if self.engine.transport.recording || self.is_playing() {
            self.ui.status = crate::localization::text("Stop the transport before preparing a recording.").into();
            return false;
        }
        if self.engine.session().edit.flag("options.record_half_speed") {
            self.ui.status = crate::localization::text("Half-speed recording cannot be prepared in advance.").into();
            return false;
        }
        let audio = soundcraft_engine::io::records_audio(&self.engine);
        let midi = soundcraft_engine::io::records_midi(&self.engine);
        if !audio && !midi {
            let why = crate::localization::text("No track is record-enabled: click the R button on the track to record.");
            self.ui.status = why.into();
            self.record_hint = Some((self.last_frame.unwrap_or_default(), why));
            return false;
        }
        let takes = if audio {
            if super::audio::wants_audio_input(self.engine.session()) {
                self.ensure_input();
            }
            match self.arm_recorder(None, None, false) {
                Ok(takes) => takes,
                Err(error) => {
                    self.ui.status = crate::localized_format!("Cannot prepare recording: {err}", err = error);
                    return false;
                }
            }
        } else {
            Vec::new()
        };
        let e = self.engine.session().edit.clone();
        let sel = e.selection;
        let (from, punch, pass) = if e.loop_record && !sel.is_empty() && soundcraft_playback::loops(sel) {
            (sel.start, None, Some(sel.len()))
        } else {
            let pre = if e.pre_post_roll && !e.flag(PRE_ROLL_DISABLED_FLAG) { e.pre_roll } else { 0 };
            ((sel.start - pre).max(0), (!sel.is_empty()).then_some(sel), None)
        };
        self.record_start = from;
        self.punch = punch;
        self.plan_recording(takes, pass);
        self.engine.session_mut().edit.set_flag(PREPARED_FLAG, true);
        self.ui.status = crate::localization::text("Recording prepared: press Record to capture.").into();
        true
    }

    /// Roll a count-in of the configured bars, then start the take at `record_start`. The click is
    /// forced on for the count and restored when the take begins, so no count-in audio is
    /// captured.
    fn start_count_in(&mut self, takes: Vec<soundcraft_engine::io::Take>) -> bool {
        let e = self.engine.session().edit.clone();
        let sel = e.selection;
        if e.loop_record && !sel.is_empty() && soundcraft_playback::loops(sel) {
            return false;
        }
        let (from, punch, end) = if sel.is_empty() {
            (sel.start, None, None)
        } else {
            let pre = if e.pre_post_roll && !e.flag(PRE_ROLL_DISABLED_FLAG) { e.pre_roll } else { 0 };
            let post = if e.pre_post_roll && !e.flag(POST_ROLL_DISABLED_FLAG) { e.post_roll } else { 0 };
            ((sel.start - pre).max(0), Some(sel), Some(sel.end + post))
        };
        if from <= 0 {
            return false;
        }
        let session = self.engine.session();
        let tick = session.tempo.samples_to_ticks(from, session.sample_rate);
        let bars = i64::from(session.edit.countoff_bars.max(1));
        let count_end = tick.saturating_add(session.tempo.meter_at_tick(tick).ticks_per_bar().saturating_mul(bars));
        let count_in = session.tempo.tick_to_samples(count_end, session.sample_rate).saturating_sub(from);
        if count_in <= 0 || from < count_in {
            return false;
        }
        let start = from - count_in;
        self.record_start = from;
        self.punch = punch;
        self.plan_recording(takes, None);
        let click_was_on = self.engine.session().edit.click;
        let only_during_record = self.engine.session().edit.flag("click.only_during_record");
        {
            let session = self.engine.session_mut();
            session.edit.values.insert(COUNT_IN_CLICK_VALUE.into(), if click_was_on { 1.0 } else { 0.0 });
            session.edit.values.insert(COUNT_IN_ONLY_VALUE.into(), if only_during_record { 1.0 } else { 0.0 });
            session.edit.click = true;
            session.edit.set_flag("click.only_during_record", false);
            session.edit.set_flag(COUNT_IN_FLAG, true);
        }
        self.engine.transport.record_ready = false;
        self.ui.status = crate::localized_format!("Count-in: {} bar(s)", bars);
        self.start_play(start, end, None);
        true
    }

    /// The count reached the take start: capture the parked takes where playback already stands.
    fn finish_count_in(&mut self) {
        let takes = self.take_plan.as_ref().map_or_else(Vec::new, |plan| plan.takes.clone());
        self.restore_count_in_audio();
        self.lost_shown = 0;
        self.renderer_punch.clear();
        self.begin_midi_take(false);
        if let Some(p) = &self.player {
            p.set_recording(true);
        }
        self.engine.transport.record_ready = false;
        self.engine.transport.recording = true;
        if !self.automation_recording_allowed() {
            self.reset_record_automation_span();
        }
        if self.take_plan.is_none() {
            self.plan_recording(takes, None);
        }
        self.ui.status = crate::localization::text("Recording").into();
    }

    /// Stop during the count-in before any take began: leave the edit untouched.
    fn cancel_count_in(&mut self) -> bool {
        if !self.engine.session().edit.flag(COUNT_IN_FLAG) {
            return false;
        }
        self.restore_count_in_audio();
        self.discard_armed_takes();
        self.ui.status = crate::localization::text("Count-in canceled").into();
        true
    }

    /// Return click to its state before the count-in forced it on.
    fn restore_count_in_audio(&mut self) {
        let click_was_on = self.engine.session().edit.value(COUNT_IN_CLICK_VALUE, 0.0) != 0.0;
        let only_during_record = self.engine.session().edit.value(COUNT_IN_ONLY_VALUE, 0.0) != 0.0;
        let session = self.engine.session_mut();
        session.edit.set_flag(COUNT_IN_FLAG, false);
        session.edit.click = click_was_on;
        session.edit.set_flag("click.only_during_record", only_during_record);
        session.edit.values.remove(COUNT_IN_CLICK_VALUE);
        session.edit.values.remove(COUNT_IN_ONLY_VALUE);
    }

    /// Drop a recording prepared in advance when another transport action takes over.
    fn cancel_prepared_recording(&mut self) -> bool {
        if !self.engine.session().edit.flag(PREPARED_FLAG) {
            return false;
        }
        self.engine.session_mut().edit.set_flag(PREPARED_FLAG, false);
        self.discard_armed_takes();
        self.ui.status = crate::localization::text("Recording preparation canceled").into();
        true
    }

    fn discard_armed_takes(&mut self) {
        if let Some(mut recorder) = self.routed_recorder.take() {
            let _ = recorder.finish();
            if let Some(player) = &self.player {
                player.clear_routed_recorder();
            }
        } else if let Some(recorder) = self.recorder.as_mut() {
            let _ = recorder.finish();
        }
        self.take_plan = None;
        self.punch = None;
        self.engine.transport.recording = false;
        self.engine.transport.record_ready = false;
    }

    /// Discard the pass in progress without placing any take.
    fn discard_active_recording(&mut self) {
        self.engine.session_mut().edit.set_flag(CANCEL_TAKE_FLAG, false);
        self.engine.transport.recording = false;
        self.engine.transport.record_ready = false;
        if let Some(player) = &self.player {
            player.set_recording(false);
        }
        if let Some(mut recorder) = self.routed_recorder.take() {
            let _ = recorder.finish();
            if let Some(player) = &self.player {
                player.clear_routed_recorder();
            }
        }
        if let Some(recorder) = self.recorder.as_mut() {
            let _ = recorder.finish();
        }
        if let Some(inputs) = &self.midi_inputs {
            inputs.feed().take_recorded(&mut self.midi_take);
        }
        self.midi_take.clear();
        self.midi_take_inputs.clear();
        self.midi.recorded_pitches.clear();
        self.take_plan = None;
        self.punch = None;
        self.renderer_punch.clear();
        self.autosaved_rev = 0;
        self.ui.status = crate::localization::text("Recording canceled: no take was placed.").into();
    }

    fn start_recording(&mut self, fallback: Option<RecordingFallback<'_>>) -> bool {
        use soundcraft_engine::cmd::{OnlineRecordPolicy, online_record_policy};
        let session = self.engine.session();
        let mode = online_record_policy(session);
        if fallback.is_some() || mode == OnlineRecordPolicy::Manual || !session.edit.flag("options.transport_online") {
            return self.start_recording_in(fallback, RecordStart::Local);
        }
        let Some(source) = self.online_timecode_source() else {
            self.ui.status = crate::localization::text("Choose a MIDI Timecode source before starting online recording").into();
            return false;
        };
        if !soundcraft_engine::io::records_audio(&self.engine) && !soundcraft_engine::io::records_midi(&self.engine) {
            self.ui.status = crate::localization::text("Record-enable a track before starting online recording").into();
            return false;
        }
        let range = (mode == OnlineRecordPolicy::SelectedRange).then_some(session.edit.selection);
        if range.is_some_and(|range| range.is_empty() || range.start < 0 || range.end > soundcraft_time::MAX_POSITION) {
            self.ui.status = crate::localization::text("Select a non-empty timeline range for online recording").into();
            return false;
        }
        self.pending_online_record = Some(crate::state::PendingOnlineRecord { source: source.to_owned(), mode, range });
        self.engine.transport.record_ready = true;
        self.ui.status = crate::localization::text("Waiting for moving MIDI Timecode to start recording").into();
        true
    }

    fn cancel_online_recording(&mut self) -> bool {
        if self.pending_online_record.take().is_none() {
            return false;
        }
        self.engine.transport.record_ready = false;
        true
    }

    fn start_recording_in(&mut self, fallback: Option<RecordingFallback<'_>>, start: RecordStart) -> bool {
        self.cancel_picture_start();
        if fallback.is_none() && matches!(self.dialogs.open, Some(crate::dialogs::Dialog::RecoverRecording(_))) {
            return false;
        }
        let half_speed = matches!(start, RecordStart::Local) && self.engine.session().edit.flag("options.record_half_speed");
        if self.is_playing() && (half_speed || self.player.as_ref().is_some_and(|player| player.speed() != 1.0)) {
            self.ui.status = crate::localization::text("Stop the transport before starting a recording at a different speed.").into();
            return false;
        }
        if half_speed
            && (self.online_timecode_source().is_some()
                || self.engine.deck_transport_pending()
                || (soundcraft_engine::cmd::serial_deck_online(self.engine.session())
                    && !matches!(self.engine.deck_remote_status(), soundcraft_engine::deck::RemoteStatus::Local))
                || self.player.is_none())
        {
            self.ui.status = crate::localization::text("Half-speed recording needs the local audio transport.").into();
            return false;
        }
        let armed = self.engine.session().tracks.iter().any(|t| t.mixer.record_arm);
        if !armed {
            let why = if self.engine.session().tracks.is_empty() {
                crate::localization::text("Nothing to record on yet: add a track with Track › New…, then click its R button.")
            } else {
                crate::localization::text("No track is record-enabled: click the R button on the track to record.")
            };
            self.ui.status = why.into();
            self.record_hint = Some((self.last_frame.unwrap_or_default(), why));
            return false;
        }
        // A pass records audio, MIDI or both: it needs one of them ready. The audio input is
        // only opened for audio tracks. An inactive track keeps its record button but takes no
        // part (`plan_takes` leaves it out too), so it must not make the pass an audio one.
        let audio_tracks = soundcraft_engine::io::records_audio(&self.engine);
        let midi_tracks = soundcraft_engine::io::records_midi(&self.engine);
        if half_speed && !audio_tracks {
            self.ui.status = crate::localization::text("Enable recording on an audio input track for half-speed recording.").into();
            return false;
        }
        let midi_ready = midi_tracks && self.midi_connected();
        let local = matches!(start, RecordStart::Local);
        let wait_for_note = local && !self.is_playing() && midi_tracks && self.engine.session().edit.flag("options.midi_wait_for_note");
        if wait_for_note {
            if audio_tracks {
                self.ui.status =
                    crate::localization::text("Record on First MIDI Note requires only MIDI or instrument tracks to be record-enabled.").into();
                return false;
            }
            if self.engine.session().edit.flag("midi.filter.notes") {
                self.ui.status = crate::localization::text("Enable notes in the MIDI Input Filter before using Record on First MIDI Note.").into();
                return false;
            }
        }
        if midi_tracks && self.midi_pass_pending() {
            self.ui.status = crate::localization::text(
                "Cannot record: the audio engine has not finished the previous record pass yet (is the audio device running?)",
            )
            .into();
            return false;
        }
        if audio_tracks && super::audio::wants_audio_input(self.engine.session()) {
            self.ensure_input();
        }
        let takes = if audio_tracks {
            // An audio track is record-enabled: its audio has to be recordable. A pass that would
            // quietly record only the MIDI tracks is refused, with the reason.
            let duration = if let RecordStart::Bounded(range) = start { Some(range.len()) } else { None };
            match self.arm_recorder(fallback, duration, half_speed) {
                Ok(takes) => takes,
                Err(TakePlanError::Unavailable(failures)) if local => {
                    let directory = self.suggest_recording_fallback();
                    self.dialogs.open_recording_recovery(self.doc_epoch, failures, directory);
                    return false;
                }
                Err(err) => {
                    self.ui.status = crate::localized_format!("Cannot record: {err}", err = err);
                    return false;
                }
            }
        } else if midi_ready {
            // MIDI alone makes a pass.
            Vec::new()
        } else {
            self.ui.status =
                crate::localization::text("Cannot record: no MIDI input device is connected (Setup > Playback Engine lists them)").into();
            return false;
        };
        if half_speed && let Some(player) = &self.player {
            player.set_speed(0.5);
        }
        if !wait_for_note
            && matches!(start, RecordStart::Local)
            && !self.is_playing()
            && self.engine.session().edit.countoff
            && self.engine.session().edit.countoff_bars > 0
        {
            let count_takes = takes.clone();
            if self.start_count_in(count_takes) {
                return true;
            }
        }
        self.begin_recording(takes, wait_for_note, start);
        true
    }

    fn begin_recording(&mut self, takes: Vec<soundcraft_engine::io::Take>, wait_for_note: bool, start: RecordStart) {
        if self.engine.session().edit.record_mode == "destructive" {
            self.ui.status = crate::localization::text("Destructive Record will overwrite the selected clip's audio file.").into();
        }
        self.lost_shown = 0;
        self.renderer_punch.clear();
        self.begin_midi_take(wait_for_note);
        if !wait_for_note && let Some(p) = &self.player {
            p.set_recording(true);
        }
        let already_playing = self.is_playing();
        self.engine.transport.record_ready = false;
        self.engine.transport.recording = true;
        if self.engine.cancel_playlist_range_preview() && already_playing {
            self.refresh_playback_monitor();
        }
        if !self.automation_recording_allowed() {
            self.reset_record_automation_span();
        }
        if let Some((from, range)) = match start {
            RecordStart::Local => None,
            RecordStart::AtTimecode(at) => Some((at, None)),
            RecordStart::Bounded(range) => Some((range.start, Some(range))),
        } {
            self.record_start = from;
            self.punch = range;
            if let Some(player) = &self.player {
                player.set_speed(1.0);
            }
            self.start_record_transport(from, range.map(|range| range.end), None, false);
            self.plan_recording(takes, None);
            return;
        }
        if already_playing {
            // Punch in on the fly at the current playhead.
            self.record_start = self.position();
            self.punch = None;
            self.quick_punch_spans.clear();
            self.quick_punch_start = self.engine.session().edit.flag("options.quick_punch").then_some(self.record_start);
            self.plan_recording(takes, None);
            return;
        }
        let e = self.engine.session().edit.clone();
        let sel = e.selection;
        // Loop recording needs a selection the transport will loop: one too short for that is
        // recorded as a punch, like any other selection.
        if e.loop_record && !sel.is_empty() && soundcraft_playback::loops(sel) {
            self.record_start = sel.start;
            self.punch = None;
            self.start_record_transport(sel.start, None, Some(sel), wait_for_note);
            self.plan_recording(takes, Some(sel.len()));
        } else {
            // Record into the selection when there is one (punch), with pre/post-roll if enabled;
            // the take is trimmed back to the punch range afterwards.
            let pre = if e.pre_post_roll && !e.flag(PRE_ROLL_DISABLED_FLAG) { e.pre_roll } else { 0 };
            let post = if e.pre_post_roll && !e.flag(POST_ROLL_DISABLED_FLAG) { e.post_roll } else { 0 };
            let from = if wait_for_note { sel.start } else { (sel.start - pre).max(0) };
            self.record_start = from;
            self.punch = (!sel.is_empty()).then_some(sel);
            let end = (!sel.is_empty()).then_some(sel.end + post);
            self.start_record_transport(from, end, None, wait_for_note);
            self.plan_recording(takes, None);
        }
    }

    fn start_record_transport(&mut self, from: Samples, end: Option<Samples>, looped: Option<Range>, wait_for_note: bool) {
        if wait_for_note {
            self.cancel_scrub();
            if let (Some(player), Some(inputs)) = (&self.player, &self.midi_inputs) {
                player.update_session(self.playback_session());
                player.record_on_first_midi_note(inputs.feed(), from, end, looped);
            }
            self.waiting_for_midi_note = true;
            self.play_loop = looped.filter(|l| soundcraft_playback::loops(*l));
            self.engine.transport.position = from;
            self.ui.status = crate::localization::text("Waiting for the first MIDI note").into();
        } else {
            self.start_play(from, end, looped);
        }
    }

    /// Remember where the armed `takes` go (split into passes of `pass` when loop recording) and
    /// autosave that plan with the session.
    fn plan_recording(&mut self, takes: Vec<soundcraft_engine::io::Take>, pass: Option<Samples>) {
        let rate = self.routed_recorder.as_ref().or(self.recorder.as_ref()).map_or(0, |r| r.take_rate());
        self.take_plan =
            Some(soundcraft_engine::io::Recording { start: self.record_start, pass, punch: self.punch, rate, takes, regions: Vec::new() });
        if let Some(player) = &self.player {
            player.set_record_punch(self.punch);
        }
        if let Some(root) = self.autosave_dir.clone() {
            self.queue_autosave(root);
        }
    }

    /// Arm the input for the record-enabled tracks; a session never saved records into its
    /// autosave folder. Returns the takes it records.
    fn arm_recorder(
        &mut self,
        fallback: Option<RecordingFallback<'_>>,
        bounded: Option<Samples>,
        half_speed: bool,
    ) -> Result<Vec<soundcraft_engine::io::Take>, TakePlanError> {
        let error = soundcraft_engine::EngineError::Io;
        let name = soundcraft_engine::io::sanitize_name(&self.engine.session().name);
        // Without a settings folder the takes go under the temporary folder, in a folder of this
        // run's own that nobody else could have made first.
        let unsaved_dir = match &self.autosave_dir {
            Some(d) => d.join(name),
            // A saved session records beside its file: `plan_takes` never uses this folder.
            None if self.engine.path.is_some() => std::path::PathBuf::new(),
            None => self.fallback_take_dir().map_err(error)?,
        };
        let input_channels = self.recorder.as_ref().map_or(0, |recorder| recorder.channels);
        let plan = soundcraft_engine::io::plan_takes_with_fallback(&self.engine, &unsaved_dir, input_channels, fallback)?;
        let split_mono = soundcraft_model::recording::split_mono(self.engine.session());
        if plan.takes.is_empty() {
            return Err(error(crate::localization::text("no audio track is record-enabled").into()).into());
        }
        let takes = plan
            .takes
            .iter()
            .map(|(track, inputs, path)| soundcraft_engine::io::Take {
                track: *track,
                path: path.clone(),
                channels: inputs.len(),
                split_mono: split_mono && inputs.len() > 1,
            })
            .collect();
        let session = self.engine.session();
        let rate = session.sample_rate.hz();
        if !plan.bus_inputs.is_empty() {
            if half_speed {
                return Err(error(crate::localization::text("Half-speed recording requires audio device inputs.").into()).into());
            }
            use soundcraft_playback::record::RoutedInput;
            let player = self.player.as_ref().ok_or_else(|| error(crate::localization::text("no audio output engine").into()))?;
            let mut inputs = Vec::new();
            let mut offsets = Vec::with_capacity(plan.takes.len());
            for (track, indices, _) in &plan.takes {
                let start = inputs.len();
                if let Some(&bus) = plan.bus_inputs.get(track) {
                    let aligned = session.edit.flag("options.midi_live_mode") && self.midi_connected() && is_paired_instrument_return(session, bus);
                    inputs.extend((0..indices.len()).map(|channel| {
                        if aligned { RoutedInput::InstrumentReturn { track: *track, bus, channel } } else { RoutedInput::Bus(bus, channel) }
                    }));
                } else {
                    if self.recorder.is_none() && session.track(*track).is_some_and(|track| track.mixer.input != soundcraft_model::Route::None) {
                        return Err(error(crate::localization::text("no audio input device").into()).into());
                    }
                    inputs.extend(indices.iter().copied().map(RoutedInput::Device));
                }
                offsets.push(start..inputs.len());
            }
            plan.prepare_default_folder(self.engine.path.is_none())?;
            let mut destinations = plan.takes;
            for ((_, indices, _), offset) in destinations.iter_mut().zip(offsets) {
                *indices = offset.collect();
            }
            let files = soundcraft_playback::record::TakeFiles {
                samples: soundcraft_engine::io::take_file_samples(rate, rate),
                part: soundcraft_engine::io::take_part,
            };
            let mut recorder = player.routed_recorder(rate, inputs);
            if let Err(problem) = arm_capture(&mut recorder, destinations, files, split_mono, rate, bounded) {
                player.clear_routed_recorder();
                return Err(error(problem).into());
            }
            self.routed_recorder = Some(recorder);
            return Ok(takes);
        }
        let Some(r) = &mut self.recorder else { return Err(error(crate::localization::text("no audio input device").into()).into()) };
        plan.prepare_default_folder(self.engine.path.is_none())?;
        let take_rate = if half_speed {
            r.sample_rate
                .checked_mul(2)
                .ok_or_else(|| error(crate::localization::text("The input rate is too high for half-speed recording.").into()))?
        } else {
            r.sample_rate
        };
        // Use the file's rate for both limits and placement; the input stream runs at its hardware rate.
        let files = soundcraft_playback::record::TakeFiles {
            samples: soundcraft_engine::io::take_file_samples(take_rate, rate),
            part: soundcraft_engine::io::take_part,
        };
        if half_speed {
            r.arm_at_rate_in_existing_folders(plan.takes, files, split_mono, take_rate).map_err(error)?;
        } else {
            arm_capture(r, plan.takes, files, split_mono, rate, bounded).map_err(error)?;
        }
        Ok(takes)
    }

    fn suggest_recording_fallback(&mut self) -> Option<PathBuf> {
        if let Some(document) = self.engine.path.as_deref() {
            let parent = Path::new(document).parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
            for folder in [parent.join("Audio Files"), parent.to_path_buf()] {
                if let Ok(folder) = soundcraft_engine::io::existing_recording_folder(&folder) {
                    return Some(folder);
                }
            }
        }
        let folder = self.fallback_take_dir().ok()?;
        soundcraft_engine::io::existing_recording_folder(&folder).ok()
    }

    /// The folder for the takes of a session never saved when there is no autosave folder, made on
    /// first use: exclusively and under a name nobody can guess, so another account cannot have
    /// made it first, with open permissions or as a link.
    fn fallback_take_dir(&mut self) -> Result<std::path::PathBuf, String> {
        if let Some(dir) = &self.fallback_take_dir {
            return Ok(dir.clone());
        }
        let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft")
            .map_err(|e| format!("temporary take folder: {e}"))?;
        self.fallback_take_dir = Some(dir.clone());
        Ok(dir)
    }

    /// Ends recording, clears the punch state and places the recorded takes
    /// (from the recorder or the take plan when the recorder is already gone).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn receive_renderer_positions(&mut self, positions: Vec<soundcraft_model::renderer_inputs::PositionUpdate>) {
        use soundcraft_model::AUTOMATION_SUSPENDED;
        if self.engine.session().edit.flag(AUTOMATION_SUSPENDED) {
            return;
        }
        if self.engine.transport.recording
            && let Some(span) = self.take_plan.as_ref().and_then(|plan| plan.punch)
        {
            self.renderer_punch
                .extend(positions.into_iter().filter(|point| point.is_valid() && span.start <= point.sample && point.sample < span.end));
            return;
        }
        for points in positions.chunks(256) {
            let _ = self.engine.execute_merged("automation.record_renderer_motion", &json!({"positions":points}), "renderer-motion");
        }
    }

    fn finish_recording(&mut self) {
        if self.engine.session().edit.flag(CANCEL_TAKE_FLAG) {
            self.discard_active_recording();
            return;
        }
        if !self.track_punches.is_empty() {
            self.finish_track_punches();
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.take_plan.as_ref().is_some_and(|plan| plan.punch.is_some()) {
            let positions = self.renderer_link.drain_positions(self.engine.session(), self.engine.transport.playing);
            self.receive_renderer_positions(positions);
        }
        if !self.automation_recording_allowed() {
            self.reset_record_automation_span();
            self.clamp_latch_punch_to_playhead(self.engine.transport.position);
        }
        self.engine.transport.recording = false;
        let midi_pass = self.end_midi_pass();
        if let Some(p) = &self.player {
            match midi_pass {
                Some(pass) => p.end_recording(pass),
                None => p.set_recording(false),
            }
        }
        // The audio input stops taking in first: waiting for the MIDI below would otherwise add
        // what the input hears meanwhile to the audio takes. No input device is open when the
        // pass was MIDI only.
        // Close the last QuickPunch region on the continuous pass.
        if let Some(start) = self.quick_punch_start.take() {
            let at = self.engine.transport.position;
            if at > start {
                self.quick_punch_spans.push(Range::new(start, at));
            }
        }
        if let Some(plan) = self.take_plan.as_mut() {
            plan.regions.clone_from(&self.quick_punch_spans);
        }
        // The audio thread writes down what was played up to the stop; the clips wait for that.
        let plan = self.take_plan.take();
        self.punch = None;
        if let Some(player) = &self.player {
            player.set_record_punch(None);
        }
        self.autosaved_rev = 0;
        // The recorder can already be gone (tests run headless): the plan still names the takes,
        // so place what it holds; with neither, there is nothing to place.
        let mut routed_recorder = self.routed_recorder.take();
        if routed_recorder.is_some()
            && let Some(player) = &self.player
        {
            player.clear_routed_recorder();
        }
        let (takes, problem) = match (routed_recorder.as_mut().or(self.recorder.as_mut()), &plan) {
            (Some(r), _) => r.finish(),
            (None, Some(plan)) => (plan.takes.iter().flat_map(|t| t.paths(1).into_iter().map(move |path| (t.track, path))).collect(), None),
            (None, None) => (Vec::new(), None),
        };
        let midi_confirmed = self.await_midi_capture(midi_pass);
        // Where the pass ended: the audio engine's own position is the freshest.
        let engine_at = self.player.as_ref().map(|p| p.position());
        let stopped_at = super::midi::pass_stop(engine_at, self.engine.transport.position);
        let tracks = takes.iter().map(|(track, _)| *track).collect::<std::collections::HashSet<_>>().len().max(1);
        let plan = plan.unwrap_or_else(|| soundcraft_engine::io::Recording {
            start: self.record_start,
            pass: None,
            punch: self.punch,
            rate: 0,
            takes: Vec::new(),
            regions: Vec::new(),
        });
        let before = self.engine.messages.last().cloned();
        let motion = std::mem::take(&mut self.renderer_punch);
        let mut alignment = Vec::new();
        let mut unstable_return = false;
        if let Some(recorder) = &routed_recorder {
            for (track, offset) in recorder.instrument_return_alignment() {
                if let Some(offset) = offset {
                    alignment.push((track, offset));
                } else {
                    unstable_return = true;
                }
            }
        }
        let ids = soundcraft_engine::io::place_recording_with_return_alignment(&mut self.engine, &plan, takes, &motion, &alignment);
        let take_problem = self.engine.messages.last().filter(|message| Some(*message) != before.as_ref()).cloned();
        // The audio engine may have confirmed the pass while the audio takes were finished: the
        // stop position and what the user is told go by one answer.
        let midi_confirmed = midi_confirmed || self.midi_pass_stopped_at(midi_pass).is_some();
        // MIDI goes where the audio of the pass goes: the loop, the punch range, or all of it. A
        // pass punched in while a loop was playing went on round that loop.
        let midi_loop = match plan.pass {
            Some(len) => Some(Range::new(plan.start, plan.start.saturating_add(len))),
            None => self.play_loop,
        };
        // A loop pass stopped somewhere inside the loop: where, the audio engine said with its
        // confirmation, in step with the rounds it wrote into the take. Its position now may be
        // a round further on; without the confirmation there is no position to trust, and the
        // keys still down are held to the end of the loop (the take is reported as incomplete).
        let (midi_range, midi_kind) =
            super::midi::midi_take_span(midi_loop, plan.punch, self.record_start, stopped_at, self.midi_pass_stopped_at(midi_pass));
        let (midi_clips, midi_problem) = self.finish_midi_take(midi_range, !ids.is_empty(), midi_confirmed, midi_kind.with_linear_stop(stopped_at));
        self.quick_punch_spans.clear();
        self.ui.status = if plan.pass.is_some() && midi_clips == 0 {
            crate::localized_format!("Loop-recorded {} take(s)", ids.len() / tracks)
        } else if ids.is_empty() && midi_clips == 0 {
            crate::localization::text("Nothing was recorded: the record-enabled tracks received no input").to_string()
        } else {
            crate::localized_format!("Recorded {} clip(s)", ids.len() + midi_clips)
        };
        // A take that lost MIDI input, or whose end was not confirmed, is not reported as complete.
        if let Some(p) = midi_problem {
            self.ui.status = format!("{} ({p})", self.ui.status);
        }
        if unstable_return {
            let notice =
                crate::localization::text("An instrument return kept its recorded timing because its delay changed or could not be measured.");
            self.ui.status = format!("{} ({notice})", self.ui.status);
        }
        if let Some(p) = problem.or(take_problem) {
            log::warn!("recording: {p}");
            self.ui.status = format!("{} ({p})", self.ui.status);
        }
    }

    pub(crate) fn volume_preview_controls(&self) -> Option<usize> {
        self.volume_preview.as_ref().map(|preview| preview.proposals.len())
    }

    pub(crate) fn preview_auditions_stored(&self) -> bool {
        self.volume_preview.as_ref().is_some_and(|preview| preview.audition_stored)
    }

    pub(crate) fn automation_preview_command(&mut self, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        match params.get("action").and_then(serde_json::Value::as_str) {
            None | Some("status") => {}
            Some("begin") if self.volume_preview.is_none() => {
                if !self.held_mutes.is_empty() {
                    return Err("Release the held Mute before starting Preview.".into());
                }
                self.clear_automation_pass();
                self.volume_preview = Some(Default::default());
            }
            Some("begin") => {}
            Some(action @ ("audition_stored" | "audition_proposed")) => {
                let preview = self.volume_preview.as_mut().ok_or("Fader preview is inactive.")?;
                preview.audition_stored = action == "audition_stored";
                self.refresh_playback_monitor();
            }
            Some("cancel") => {
                self.volume_preview = None;
                self.refresh_playback_monitor();
            }
            Some("commit") => {
                let proposals = self
                    .volume_preview
                    .as_ref()
                    .map(|preview| &preview.proposals)
                    .filter(|proposals| !proposals.is_empty())
                    .ok_or("Move a fader in Preview first.")?;
                let values: Vec<_> = proposals.iter().map(|(track, db)| json!({"track": track.0, "db": db})).collect();
                let mut range = self.engine.session().edit.selection;
                if range.is_empty() {
                    let at = self.position().clamp(0, soundcraft_engine::cmd::MAX_POSITION - 1);
                    range = Range::new(at, at + 1);
                }
                self.engine
                    .execute("automation.commit_volume_preview", &json!({"values": values, "start": range.start, "end": range.end}))
                    .map_err(|error| error.to_string())?;
                self.volume_preview = None;
                self.refresh_playback_monitor();
            }
            _ => return Err("Choose begin, audition_stored, audition_proposed, cancel, commit, or status.".into()),
        }
        let audition = self.volume_preview.as_ref().map(|preview| if preview.audition_stored { "stored" } else { "proposed" });
        Ok(json!({"active": self.volume_preview.is_some(), "controls": self.volume_preview_controls().unwrap_or_default(), "audition": audition}))
    }

    /// The strip, Edit and Output faders share the same preview and normal drag path.
    pub(crate) fn move_track_fader(&mut self, track: TrackId, db: f32, dragging: bool) {
        self.move_track_fader_impl(track, db, dragging, false);
    }

    pub(crate) fn drag_track_fader(&mut self, track: TrackId, db: f32, ignore_groups: bool) {
        self.move_track_fader_impl(track, db, true, ignore_groups);
    }

    fn move_track_fader_impl(&mut self, track: TrackId, db: f32, dragging: bool, ignore_groups: bool) {
        if dragging && self.latch_pointer_released(track) {
            return;
        }
        let args = json!({"track": track.0, "db": db, "ignore_groups": ignore_groups});
        if self.volume_preview.is_some() {
            if let Err(error) = self.preview_volume_command(&args) {
                self.ui.status = crate::localization::error_text(&error);
            }
        } else if self.engine.session().track(track).is_some_and(volume_trim_fader) {
            self.move_trim_fader(track, None, db, dragging);
        } else {
            let session = self.engine.session();
            let ride = (dragging || self.vca_rides.contains_key(&track))
                && self.is_playing()
                && self.live_automation_writes_allowed()
                && session
                    .track(track)
                    .is_some_and(|member| vca_ride_enabled(session, member) && soundcraft_mix::VcaMemberLevel::new(session, member).is_some());
            let start_db = session.track(track).map_or(db, |track| track.mixer.volume_db);
            if dragging {
                self.remember_latched_curve(track, "volume");
                self.gesture = Some(Gesture::Fader { track, start_db });
            }
            if ride {
                self.vca_rides.entry(track).or_insert(crate::VcaRide { db, previous_fader: start_db }).db = db;
                self.refresh_playback_monitor();
            } else {
                let _ = self.engine.execute_merged("mix.volume", &args, &format!("fader:{}", track.0));
            }
            if dragging {
                self.remember_stopped_latch_gesture();
            }
        }
    }

    pub(crate) fn move_send_fader(&mut self, track: TrackId, slot: usize, db: f32, dragging: bool) {
        if dragging && self.latch_pointer_released(track) {
            return;
        }
        if self.send_fader_uses_trim(track) {
            self.move_trim_fader(track, Some(slot), db, dragging);
        } else {
            if dragging {
                self.remember_latched_curve(track, &format!("send_{}_level", (b'a' + slot as u8) as char));
                self.gesture = Some(Gesture::SendFader { track, slot });
            }
            let args = json!({"track": track, "slot": slot, "db": db});
            if dragging {
                let _ = self.engine.execute_merged("mix.send_level", &args, &format!("send:{}:{slot}", track.0));
                self.remember_stopped_latch_gesture();
            } else {
                let _ = self.run("mix.send_level", args);
            }
        }
    }

    pub(crate) fn send_fader_uses_trim(&self, track: TrackId) -> bool {
        self.ui.include_sends_in_trim && self.engine.session().track(track).is_some_and(volume_trim_fader)
    }

    pub(crate) fn displayed_send_level(&self, track: TrackId, slot: usize, base: f32) -> f32 {
        let Some(track) = self.engine.session().track(track).filter(|track| self.ui.include_sends_in_trim && volume_trim_fader(track)) else {
            return base;
        };
        self.displayed_trim(track, Some(slot))
    }

    fn displayed_trim(&self, track: &soundcraft_model::Track, slot: Option<usize>) -> f32 {
        if let Some(trim) = self.trim_fader.as_ref().filter(|trim| trim.track == track.id && trim.slot == slot) {
            return trim.db;
        }
        trim_lane(track, slot).map_or(0.0, |lane| lane.value_at(self.position(), 0.0))
    }

    fn trim_fader_writes(&self, session: &soundcraft_model::Session, track: &soundcraft_model::Track, slot: Option<usize>) -> bool {
        match slot {
            None => volume_trim_writes(&session.edit, track),
            Some(slot) => self.ui.include_sends_in_trim && soundcraft_model::send_trim_writes(session, track, slot),
        }
    }

    fn move_trim_fader(&mut self, track: TrackId, slot: Option<usize>, db: f32, dragging: bool) {
        let session = self.engine.session();
        if !self.is_playing()
            || !self.live_automation_writes_allowed()
            || !session.track(track).is_some_and(|track| self.trim_fader_writes(session, track, slot))
        {
            self.ui.status = crate::localization::text("Play an active Trim track with writing enabled for this fader.").into();
            return;
        }
        let at = self.engine.transport.position;
        let db = db.clamp(-144.0, 12.0);
        if self.trim_fader.as_ref().is_some_and(|trim| trim.track != track || trim.slot != slot || at < trim.last_at) {
            self.write_trim_automation(at, true, false);
        }
        if dragging && self.trim_fader.as_ref().is_some_and(|trim| (trim.db - db).abs() <= f32::EPSILON) {
            return;
        }
        let (mut trim, from) = self.trim_fader.take().map_or_else(
            || {
                let previous = self.engine.session().track(track).and_then(|track| trim_lane(track, slot)).cloned();
                (crate::TrimFader { track, slot, previous, last_at: at, db }, None)
            },
            |trim| {
                let from = trim.last_at;
                (trim, Some(from))
            },
        );
        trim.db = db;
        self.write_trim_sample(&mut trim, at, from, db);
        self.trim_fader = Some(trim);
        if dragging {
            self.gesture = Some(match slot {
                Some(slot) => Gesture::SendFader { track, slot },
                None => Gesture::Fader { track, start_db: db },
            });
            self.refresh_playback_monitor();
        } else {
            self.write_trim_automation(at, true, false);
        }
    }

    fn write_trim_sample(&mut self, trim: &mut crate::TrimFader, at: Samples, from: Option<Samples>, db: f32) {
        let restore_db = trim.previous.as_ref().map_or(0.0, |lane| lane.value_at(at.saturating_add(1), 0.0));
        let mut args = json!({"track": trim.track.0, "at": at, "db": db, "restore_db": restore_db});
        if let Some(from) = from {
            args["from"] = from.into();
        }
        if let Some(slot) = trim.slot {
            args["slot"] = slot.into();
        }
        if self.engine.execute_merged("automation.write_volume_trim_point", &args, AUTOMATION_PASS).is_ok() {
            trim.last_at = at;
            self.trim_pass_tracks.insert(trim.track);
            let id = trim.slot.map_or_else(|| VOLUME_TRIM_PARAM_ID.into(), soundcraft_model::send_trim_param_id);
            self.record_written_span(trim.track, id, from, at);
        }
    }

    fn write_trim_automation(&mut self, at: Samples, playing: bool, held: bool) {
        let Some(mut trim) = self.trim_fader.take() else { return };
        let session = self.engine.session();
        let Some(track) = session.track(trim.track).filter(|track| self.trim_fader_writes(session, track, trim.slot)) else {
            self.refresh_playback_monitor();
            return;
        };
        let db = trim.db;
        if at < trim.last_at {
            // A loop starts a fresh writing span, with its own underlying curve and anchors.
            if playing && held {
                trim.previous = trim_lane(track, trim.slot).cloned();
                self.write_trim_sample(&mut trim, at, None, db);
            } else {
                self.refresh_playback_monitor();
                return;
            }
        } else if at > trim.last_at && (!playing || !held || automation_step_due(at, trim.last_at, session.sample_rate.samples(0.02))) {
            let from = trim.last_at;
            self.write_trim_sample(&mut trim, at, Some(from), db);
        }
        if playing && held {
            self.trim_fader = Some(trim);
        } else {
            if playing && at < soundcraft_time::MAX_POSITION {
                let duration = self.engine.session().sample_rate.samples(f64::from(self.ui.automation_match_ms) / 1000.0).max(1);
                let end = at.saturating_add(duration).min(soundcraft_time::MAX_POSITION);
                let destination = trim.previous.as_ref().map_or(0.0, |lane| lane.value_at(end, 0.0));
                self.write_trim_sample(&mut trim, end, Some(at), destination);
            }
            self.refresh_playback_monitor();
        }
    }

    pub(crate) fn preview_volume_command(&mut self, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        let tracks = soundcraft_engine::cmd::tracks_required(&self.engine, "mix.volume", params).map_err(|error| error.to_string())?;
        let absolute = params.get("db").and_then(serde_json::Value::as_f64);
        let delta = params.get("delta_db").and_then(serde_json::Value::as_f64);
        if absolute.or(delta).is_none() {
            return Err("Provide a fader value or a relative change.".into());
        }
        let mut volumes = Vec::new();
        let mut clamped = false;
        for id in tracks {
            let track = self.engine.session().track(id).ok_or("No track.")?;
            if track.inactive || matches!(track.kind, soundcraft_model::TrackKind::Video | soundcraft_model::TrackKind::Folder) {
                return Err("Preview requires an active fader.".into());
            }
            let value = absolute.unwrap_or_else(|| f64::from(self.displayed_volume(track)) + delta.unwrap_or_default());
            let db = value.clamp(-144.0, 12.0) as f32;
            clamped |= !(-144.0..=12.0).contains(&value);
            volumes.push((id, db));
        }
        let preview = self.volume_preview.as_mut().ok_or("Fader preview is inactive.")?;
        preview.proposals.extend(volumes.iter().copied());
        self.refresh_playback_monitor();
        let reported: Vec<_> = volumes.iter().map(|(id, db)| json!({"track": id.0, "db": db})).collect();
        Ok(json!({"tracks": reported.len(), "volumes": reported, "clamped": clamped}))
    }

    pub(crate) fn vca_ride_fader(&self, track: &soundcraft_model::Track) -> bool {
        self.is_playing() && vca_ride_enabled(self.engine.session(), track)
    }

    /// Position of the volume control, including a relative offset while the track is in Trim.
    pub(crate) fn displayed_volume(&self, track: &soundcraft_model::Track) -> f32 {
        let value = track.mixer.volume_db;
        let edit = &self.engine.session().edit;
        let safe = automation_write_safe(edit, track.id);
        if let Some(preview) = &self.volume_preview {
            if !preview.audition_stored
                && let Some(db) = preview.proposals.get(&track.id)
            {
                return *db;
            }
            if automation_volume_reads(edit, track)
                && let Some(lane) = track.lane(&soundcraft_model::AutoParam::Volume)
            {
                return lane.value_at(self.position(), value);
            }
        }
        if volume_trim_fader(track) && self.volume_preview.is_none() {
            return self.displayed_trim(track, None);
        }
        if self.vca_ride_fader(track) {
            if let Some(ride) = self.vca_rides.get(&track.id) {
                return ride.db;
            }
            if let Some(levels) = soundcraft_mix::VcaMemberLevel::new(self.engine.session(), track) {
                return levels.effective_at(self.position()).clamp(-144.0, 12.0);
            }
        }
        let touching = self.pointer_down && matches!(self.gesture, Some(Gesture::Fader { track: id, .. }) if id == track.id);
        let touch_is_reading = !touching
            && (volume_uses_touch(track.mixer.automation_mode)
                || (track.mixer.automation_mode == soundcraft_model::AutomationMode::Latch && !self.touched.contains(&track.id)));
        if self.is_playing()
            && (safe || touch_is_reading)
            && automation_volume_reads(edit, track)
            && let Some(lane) = track.lane(&soundcraft_model::AutoParam::Volume)
        {
            return lane.value_at(self.engine.transport.position, value);
        }
        value
    }

    /// Change an insert control and let the engine decide if the gesture writes automation.
    pub(crate) fn move_insert_parameter(&mut self, track: TrackId, slot: usize, param: &'static str, value: f32, continuing_drag: bool) {
        let mut args = json!({"track": track.0, "slot": slot, "param": param, "value": value, "gesture": self.live_automation_writes_allowed()});
        let from = self
            .plugin_param_drag
            .as_ref()
            .filter(|drag| continuing_drag && drag.track == track && drag.slot == slot && drag.param == param)
            .map(|drag| drag.at);
        if let Some(from) = from {
            args["from"] = from.into();
        }
        let key = format!("param:{}:{slot}:{param}", track.0);
        let at = self.engine.execute_merged("mix.insert_param", &args, &key).ok().and_then(|result| result["automation_at"].as_i64());
        self.plugin_param_drag = at.filter(|_| continuing_drag).map(|at| crate::PluginParamDrag { track, slot, param, at });
        if let Some(at) = at {
            self.record_written_span(track, format!("plugin:{}:{param}", (b'a' + slot as u8) as char), from, at);
            if self.engine.session().track(track).is_some_and(|t| t.mixer.automation_mode == soundcraft_model::AutomationMode::Write) {
                self.wrote_tracks.insert(track);
            }
        }
    }

    pub(crate) fn latch_prime_command(&mut self, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        use soundcraft_model::AutoParam;
        match params.get("action").and_then(serde_json::Value::as_str) {
            Some("clear") => self.clear_latch_primes(),
            Some("resume_last") => self.prepare_saved_latch()?,
            Some("set_punch") | Some("clear_punch") if self.is_playing() => {
                return Err("Stop playback before changing the Latch punch point.".into());
            }
            Some("set_punch") => {
                if !self.ui.allow_latch_prime_in_stop {
                    return Err("Enable Allow Latch Prime in Stop to set a punch point.".into());
                }
                let at = soundcraft_engine::cmd::position_param(&self.engine, "automation.latch_prime", params, "at")
                    .map_err(|error| error.to_string())?
                    .unwrap_or(self.engine.session().edit.selection.start);
                self.latch_punch_at = Some(at.max(0));
            }
            Some("clear_punch") => self.latch_punch_at = None,
            Some("prime") => {
                let track = soundcraft_engine::cmd::track_param(&self.engine, "automation.latch_prime", params, "track")
                    .map_err(|error| error.to_string())?
                    .ok_or_else(|| "A track is required to prime a control.".to_string())?;
                let param = params
                    .get("param")
                    .and_then(serde_json::Value::as_str)
                    .and_then(AutoParam::parse)
                    .ok_or_else(|| "Specify volume, a send level, or a send pan.".to_string())?;
                if self.is_playing() || !self.ui.allow_latch_prime_in_stop {
                    return Err("Enable Allow Latch Prime in Stop and stop playback to prime a control.".into());
                }
                if self.latch_prime_value(track, &param).is_none() {
                    return Err("The control must be enabled for writing on an active Latch track.".into());
                }
                self.latch_primes.insert((track.0, param));
            }
            None | Some("list") => {}
            Some(_) => return Err("Choose prime, list, clear, set_punch, clear_punch, or resume_last.".into()),
        }
        let primed: Vec<_> = self
            .latch_primes
            .iter()
            .filter_map(|(track, param)| {
                latch_prime_param_id(param).map(|param| {
                    json!({
                        "track": track, "param": param,
                    })
                })
            })
            .collect();
        Ok(json!({"primed": primed, "punch_at": self.latch_punch_at}))
    }

    /// A moved control can prepare its Latch state while stopped without writing automation.
    pub(crate) fn remember_stopped_latch_gesture(&mut self) {
        use soundcraft_model::AutoParam;
        if self.is_playing() || !self.ui.allow_latch_prime_in_stop {
            return;
        }
        let (track, param) = match self.gesture {
            Some(Gesture::Fader { track, .. }) => (track, AutoParam::Volume),
            Some(Gesture::SendFader { track, slot }) => (track, AutoParam::SendLevel(slot as u8)),
            Some(Gesture::SendPan { track, slot }) => (track, AutoParam::SendPan(slot as u8)),
            _ => return,
        };
        if self.latch_prime_value(track, &param).is_some() {
            self.latch_primes.insert((track.0, param));
        }
    }

    fn latch_prime_value(&self, track: TrackId, param: &soundcraft_model::AutoParam) -> Option<f32> {
        use soundcraft_model::{AUTOMATION_SUSPENDED, AutoParam, AutomationMode as M, AutomationWriteType as W, Route, send_pan_width_compatible};
        let session = self.engine.session();
        let tr = session.track(track)?;
        if tr.inactive
            || automation_write_safe(&session.edit, track)
            || !matches!(tr.mixer.automation_mode, M::Latch | M::TouchLatch)
            || session.edit.flag(AUTOMATION_SUSPENDED)
        {
            return None;
        }
        let (kind, value) = match *param {
            AutoParam::Volume if tr.mixer.automation_mode == M::Latch => (W::Volume, tr.mixer.volume_db),
            AutoParam::SendLevel(slot) | AutoParam::SendPan(slot) => {
                let slot = usize::from(slot);
                if session.edit.flag(&soundcraft_model::inactive_send_flag(track, slot)) {
                    return None;
                }
                let send = tr.mixer.sends.get(slot)?.as_ref()?;
                let Route::Bus(bus) = send.target else { return None };
                let format = session.bus(bus)?.format;
                if matches!(param, AutoParam::SendPan(_)) {
                    if !send_pan_width_compatible(tr, format) {
                        return None;
                    }
                    (W::SendPan, send.pan)
                } else {
                    (W::SendLevel, send.level_db)
                }
            }
            _ => return None,
        };
        (!session.edit.flag(kind.disarmed_flag()) && automation_lane_enabled(&session.edit, Write, track, param)).then_some(value)
    }

    pub(crate) fn latch_pointer_released(&self, track: TrackId) -> bool {
        self.pointer_down && self.released_latch_pointer == Some(track)
    }

    pub(crate) fn remember_latched_send_pan(&mut self, track: TrackId, slot: usize) {
        self.remember_latched_curve(track, &format!("send_{}_pan", (b'a' + slot as u8) as char));
    }

    fn control_is_latched(&self, track: &soundcraft_model::Track, param: &soundcraft_model::AutoParam) -> bool {
        use soundcraft_model::{AutoParam, AutomationMode};
        match *param {
            AutoParam::Volume => track.mixer.automation_mode == AutomationMode::Latch && self.touched.contains(&track.id),
            AutoParam::SendLevel(slot) => self.touched_sends.contains(&(track.id, usize::from(slot))),
            AutoParam::SendPan(slot) => self.touched_send_pans.contains_key(&(track.id, usize::from(slot))),
            _ => false,
        }
    }

    fn remember_latched_curve(&mut self, track: TrackId, param: &str) {
        use soundcraft_model::{AutoParam, AutomationMode};
        if !self.is_playing() || !self.live_automation_writes_allowed() {
            return;
        }
        let session = self.engine.session();
        let Some(track) = session.track(track) else { return };
        if track.inactive || automation_write_safe(&session.edit, track.id) {
            return;
        }
        let Some(parameter) = AutoParam::parse(param) else { return };
        let latches = track.mixer.automation_mode == AutomationMode::Latch
            || (track.mixer.automation_mode == AutomationMode::TouchLatch && parameter != AutoParam::Volume);
        if !latches {
            return;
        }
        let key = (track.id, param.to_owned());
        if self.latched_curves.contains_key(&key) {
            return;
        }
        let Some(default) = latched_control_value(track, &parameter) else { return };
        let previous = track.lane(&parameter).filter(|lane| !lane.points.is_empty()).cloned();
        self.latched_curves.insert(key, crate::LatchedAutomation { previous, default, first_at: None, last_at: None });
    }

    pub(crate) fn can_release_latch(&self, track: TrackId) -> bool {
        self.is_playing() && self.latched_curves.iter().any(|((id, _), latch)| *id == track && latch.last_at.is_some())
    }

    pub(crate) fn release_latched_automation(&mut self, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        use soundcraft_model::{AUTOMATION_SUSPENDED, AutoParam, AutomationMode};
        let session = self.engine.session();
        if !self.is_playing() || session.edit.flag(AUTOMATION_SUSPENDED) || !self.live_automation_writes_allowed() {
            return Err("Play with automation enabled to release latched controls.".into());
        }
        let tracks =
            soundcraft_engine::cmd::tracks_required(&self.engine, "automation.release_latched", params).map_err(|error| error.to_string())?;
        let at = self.engine.transport.position;
        let duration = session.sample_rate.samples(f64::from(self.ui.automation_match_ms) / 1000.0).max(1);
        let end = at.saturating_add(duration).min(soundcraft_time::MAX_POSITION);
        let writes: Vec<_> = self
            .latched_curves
            .iter()
            .filter_map(|((track, id), latch)| {
                let last = latch.last_at?;
                let target = session.track(*track)?;
                if !tracks.contains(track)
                    || target.inactive
                    || automation_write_safe(&session.edit, *track)
                    || !matches!(target.mixer.automation_mode, AutomationMode::Latch | AutomationMode::TouchLatch)
                {
                    return None;
                }
                let param = AutoParam::parse(id)?;
                if !self.control_is_latched(target, &param) {
                    return None;
                }
                let current = latched_control_value(target, &param)?;
                let destination = latch.previous.as_ref().map_or(latch.default, |lane| lane.value_at(end, latch.default));
                Some((*track, id.clone(), (last <= at).then_some(last), current, destination))
            })
            .collect();
        if writes.is_empty() {
            return Err("The selected tracks have no latched controls to release.".into());
        }
        let released: std::collections::BTreeSet<_> = writes.iter().map(|(track, ..)| *track).collect();
        for (track, param, from, current, destination) in &writes {
            if param == "volume"
                && let Some(ride) = self.vca_rides.remove(track)
            {
                self.write_vca_member_level(*track, at, *from, ride.db);
            } else {
                self.write_automation_point(*track, param.clone(), at, *from, *current);
            }
            self.write_automation_point(*track, param.clone(), end, Some(at), *destination);
        }
        self.latched_curves.retain(|(track, _), _| !released.contains(track));
        self.touched.retain(|track| !released.contains(track));
        self.touched_sends.retain(|(track, _)| !released.contains(track));
        self.touched_send_pans.retain(|(track, _), _| !released.contains(track));
        self.latch_primes.retain(|(track, _)| !released.contains(&TrackId(*track)));
        if let Some(Gesture::Fader { track, .. } | Gesture::SendFader { track, .. } | Gesture::SendPan { track, .. }) = self.gesture
            && released.contains(&track)
        {
            if self.pointer_down {
                self.released_latch_pointer = Some(track);
            }
            self.gesture = None;
        }
        self.refresh_playback_monitor();
        Ok(json!({"tracks": released, "controls": writes.len(), "at": at, "matched_at": end}))
    }

    pub(crate) fn clear_latch_primes(&mut self) {
        self.latch_primes.clear();
        self.latch_punch_at = None;
    }

    fn begin_primed_latch(&mut self, at: Samples) {
        use soundcraft_model::AutoParam;
        self.latch_punch_at = None;
        let primes = std::mem::take(&mut self.latch_primes);
        for (track, param) in primes {
            let track = TrackId(track);
            let (Some(value), Some(id)) = (self.latch_prime_value(track, &param), latch_prime_param_id(&param)) else { continue };
            self.remember_latched_curve(track, &id);
            if let Some(latch) = self.latched_curves.get_mut(&(track, id.clone())) {
                // The guard sample below preserves preroll and is outside the punch.
                latch.first_at = Some(at);
            }
            if at > 0
                && let Some(lane) = self.engine.session().track(track).and_then(|track| track.lane(&param)).filter(|lane| !lane.points.is_empty())
            {
                // Retain the last sample before the write without altering the earlier curve.
                self.write_automation_point(track, id.clone(), at - 1, None, lane.value_at(at - 1, value));
            }
            self.write_automation_point(track, id, at, None, value);
            match param {
                AutoParam::Volume => {
                    self.touched.insert(track);
                    self.volume_write_at = Some(at);
                }
                AutoParam::SendLevel(slot) => {
                    self.touched_sends.insert((track, usize::from(slot)));
                    self.send_write_at = Some(at);
                }
                AutoParam::SendPan(slot) => {
                    self.touched_send_pans.insert((track, usize::from(slot)), Some(at));
                }
                _ => {}
            }
        }
    }

    fn can_hold_mute(&self, track: TrackId) -> bool {
        use soundcraft_model::{AUTOMATION_SUSPENDED, AutomationMode, AutomationWriteType, TrackKind};
        let s = self.engine.session();
        self.is_playing()
            && self.live_automation_writes_allowed()
            && !s.edit.flag(AUTOMATION_SUSPENDED)
            && !s.edit.flag(AutomationWriteType::Mute.disarmed_flag())
            && automation_lane_enabled(&s.edit, Write, track, &soundcraft_model::AutoParam::Mute)
            && !automation_write_safe(&s.edit, track)
            && s.track(track).is_some_and(|t| {
                !t.inactive
                    && !matches!(t.kind, TrackKind::Master | TrackKind::Vca | TrackKind::Video)
                    && t.mixer.automation_mode == AutomationMode::Touch
            })
    }

    pub(crate) fn mute_button_value(&self, track: &soundcraft_model::Track) -> bool {
        self.held_mutes.get(&track.id.0).map_or(track.mixer.mute, |hold| hold.muted)
    }

    pub(crate) fn hold_mute_button(&mut self, track: TrackId, response: &egui::Response) {
        if self.held_mutes.get(&track.0).is_some_and(|hold| hold.pointer) {
            return; // The pointer release belongs to the hold, never to the static toggle.
        }
        if self.can_hold_mute(track) {
            let _ = response.clone().on_hover_text(crate::localization::text("Hold to mute. Shift-hold to write the current mute state."));
            let (primary_down, overwrite) = response.ctx.input(|input| (input.pointer.primary_down(), input.modifiers.shift));
            if response.is_pointer_button_down_on() && primary_down {
                let muted = !overwrite || self.current_track_mute(track);
                self.begin_mute_hold(track, muted, true);
                return;
            }
        }
        if response.clicked() {
            let _ = self.run("mix.mute", json!({"track": track.0}));
        }
    }

    pub(crate) fn mute_hold_command(&mut self, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        let track = soundcraft_engine::cmd::track_param(&self.engine, "automation.mute_hold", params, "track")
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "A track is required.".to_string())?;
        match params.get("action").and_then(serde_json::Value::as_str) {
            Some("begin") if self.can_hold_mute(track) => {
                let muted = match params.get("mode").and_then(serde_json::Value::as_str) {
                    None | Some("momentary") => true,
                    Some("overwrite") => self.current_track_mute(track),
                    Some(_) => return Err("Choose momentary or overwrite.".into()),
                };
                self.begin_mute_hold(track, muted, false);
            }
            Some("begin") => return Err("Play an active Touch track with mute writing enabled to hold Mute.".into()),
            Some("end") => self.finish_mute_hold(track.0),
            _ => return Err("Choose begin or end.".into()),
        }
        Ok(json!({"holding": self.held_mutes.contains_key(&track.0)}))
    }

    fn current_track_mute(&self, track: TrackId) -> bool {
        let Some(track) = self.engine.session().track(track) else { return false };
        let at = self.engine.transport.position;
        track.mixer.mute
            || track.lane(&soundcraft_model::AutoParam::Mute).is_some_and(|lane| {
                automation_lane_enabled(&self.engine.session().edit, soundcraft_model::AutomationLaneAccess::Read, track.id, &lane.param)
                    && lane.value_at(at, 0.0) >= 0.5
            })
    }

    fn begin_mute_hold(&mut self, track: TrackId, muted: bool, pointer: bool) {
        let start = self.engine.transport.position.max(0);
        let entry = self.held_mutes.entry(track.0);
        if let std::collections::btree_map::Entry::Vacant(entry) = entry {
            entry.insert(crate::MuteHold { start, muted, pointer });
            self.refresh_playback_monitor();
        }
    }

    fn finish_mute_hold(&mut self, track: u64) {
        let Some(hold) = self.held_mutes.remove(&track) else { return };
        let end = self.engine.transport.position;
        if end > hold.start {
            let args = json!({"track": track, "start": hold.start, "end": end, "muted": hold.muted});
            if self.engine.execute_merged("automation.write_mute_run", &args, AUTOMATION_PASS).is_ok() {
                self.record_written_span(TrackId(track), "mute".into(), None, hold.start);
                self.record_written_span(TrackId(track), "mute".into(), Some(hold.start), end);
            }
        }
        self.refresh_playback_monitor();
    }

    pub(crate) fn release_pointer_mutes(&mut self) {
        let tracks: Vec<_> = self.held_mutes.iter().filter_map(|(track, hold)| hold.pointer.then_some(*track)).collect();
        for track in tracks {
            self.finish_mute_hold(track);
        }
    }

    fn finish_mute_holds(&mut self) {
        while let Some(track) = self.held_mutes.keys().next().copied() {
            self.finish_mute_hold(track);
        }
    }

    pub(crate) fn refresh_playback_monitor(&self) {
        if let Some(player) = &self.player {
            player.update_session(self.playback_session());
        }
    }

    /// A scene launch while the transport is rolling must swap the player to the sketch snapshot
    /// before the PlayFrom request is applied. Ordinary locates leave the edit session in place.
    fn refresh_scene_preview_before_play(&self) {
        if self.engine.scene_playback().is_some() {
            self.refresh_playback_monitor();
        }
    }

    /// Overlay temporary monitor values without mutating the document or its lanes.
    /// Render only the first two selected tracks for the keyboard shuttle. The range is the Edit
    /// selection, or two seconds around the playhead when there is none. Backward playback uses
    /// the same frames in reverse; `speed` changes their duration without touching the selection.
    pub(crate) fn shuttle_selection_frames(
        session: &soundcraft_model::Session,
        tracks: &[TrackId],
        range: Range,
        forward: bool,
        speed: f32,
    ) -> Vec<[f32; 2]> {
        let wanted: std::collections::HashSet<_> = tracks.iter().copied().take(2).collect();
        let mut snapshot = session.clone();
        for track in &mut snapshot.tracks {
            if !wanted.contains(&track.id) && !matches!(track.kind, soundcraft_model::TrackKind::Master | soundcraft_model::TrackKind::Vca) {
                track.inactive = true;
            }
        }
        let rendered = soundcraft_mix::render_range(&snapshot, range, 1024);
        let mut frames: Vec<[f32; 2]> = rendered
            .first()
            .map(|left| {
                let right = rendered.get(1).unwrap_or(left);
                left.iter().zip(right).map(|(&left, &right)| [left, right]).collect()
            })
            .unwrap_or_default();
        if !forward {
            frames.reverse();
        }
        if (speed - 1.0).abs() > 1e-4 && speed > 0.0 {
            let count = (frames.len() as f32 / speed).round().max(1.0) as usize;
            frames = (0..count)
                .map(|index| {
                    let at = ((index as f32) * speed).floor() as usize;
                    frames.get(at).copied().unwrap_or([0.0, 0.0])
                })
                .collect();
        }
        frames
    }

    pub(crate) fn shuttle_first_two(&mut self, forward: bool, speed: f32) -> Result<serde_json::Value, String> {
        if self.player.is_none() {
            return Err("No audio output is available for audition.".into());
        }
        let s = self.engine.session();
        let tracks = s.edit.selected_tracks.clone();
        if tracks.len() < 2 {
            return Err("Select at least two tracks to shuttle.".into());
        }
        let speed = speed.clamp(0.1, 4.0);
        let mut range = s.edit.selection;
        if range.is_empty() {
            let span = s.sample_rate.samples(2.0);
            range = if forward {
                Range::new(self.position(), self.position().saturating_add(span))
            } else {
                Range::new(self.position().saturating_sub(span).max(0), self.position())
            };
        }
        let frames = Self::shuttle_selection_frames(s, &tracks, range, forward, speed);
        let frame_count = frames.len();
        if frames.is_empty() || !self.player.as_ref().is_some_and(|player| player.play_file_preview(frames)) {
            return Err("There is nothing to shuttle in the selection.".into());
        }
        self.ui.status = crate::localized_format!("Shuttling the first two selected tracks at {speed}x", speed = speed).into();
        Ok(json!({"tracks": tracks.iter().take(2).map(|id| id.0).collect::<Vec<_>>(), "forward": forward, "speed": speed, "frames": frame_count}))
    }

    pub(crate) fn follows_linked_solo(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.transport_link.linked_solo.is_some()
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }

    pub(crate) fn solo_button_value(&self, track: &soundcraft_model::Track) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if track.kind != soundcraft_model::TrackKind::Video
            && let Some(ids) = &self.transport_link.linked_solo
        {
            return ids.binary_search(&track.id).is_ok();
        }
        track.mixer.solo
    }

    pub(crate) fn solo_mutes_display(&self, track: &soundcraft_model::Track) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((_, session)) = &self.transport_link.solo_display {
            return session.track(track.id).is_some_and(|track| soundcraft_mix::solo_mutes(session, track));
        }
        soundcraft_mix::solo_mutes(self.engine.session(), track)
    }

    pub(crate) fn playback_session(&self) -> std::sync::Arc<soundcraft_model::Session> {
        let mut session = self.engine.scene_playback().or_else(|| self.engine.playlist_range_playback()).unwrap_or_else(|| self.engine.session_arc());
        let proposals = self
            .volume_preview
            .as_ref()
            .filter(|preview| !preview.audition_stored && !preview.proposals.is_empty())
            .map(|preview| &preview.proposals);
        let trim = self.trim_fader.as_ref().filter(|trim| {
            proposals.is_none()
                && self.is_playing()
                && session.track(trim.track).is_some_and(|track| self.trim_fader_writes(&session, track, trim.slot))
        });
        let monitor_vca = self.is_playing() && self.live_automation_writes_allowed() && !self.vca_rides.is_empty();
        if !self.held_mutes.is_empty() || proposals.is_some() || trim.is_some() || monitor_vca {
            let session = std::sync::Arc::make_mut(&mut session);
            if monitor_vca {
                for (&track, ride) in &self.vca_rides {
                    if session.track(track).is_some_and(|member| vca_ride_enabled(session, member)) {
                        soundcraft_model::set_vca_monitor_level(&mut session.edit, track, ride.db);
                    }
                }
            }
            if let Some(trim) = trim
                && let Some(track) = session.track_mut(trim.track)
            {
                let param = trim.slot.map_or_else(soundcraft_model::volume_trim_param, soundcraft_model::send_trim_param);
                let lane = track.lane_mut(&param);
                lane.points.clear();
                lane.set_point(0, trim.db);
            }
            if let Some(proposals) = proposals {
                for (track, db) in proposals {
                    if let Some(track) = session.track_mut(*track) {
                        track.mixer.volume_db = *db;
                        track.automation.retain(|lane| lane.param != soundcraft_model::AutoParam::Volume);
                    }
                }
            }
            for (track, hold) in &self.held_mutes {
                if !automation_write_safe(&session.edit, TrackId(*track))
                    && let Some(track) = session.track_mut(TrackId(*track))
                {
                    track.mixer.mute = hold.muted;
                    track.automation.retain(|lane| lane.param != soundcraft_model::AutoParam::Mute);
                }
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(ids) = &self.transport_link.linked_solo {
            crate::transport_link::overlay_solo(&mut session, ids);
        }
        self.overlay_recalled_presets(&mut session);
        self.extra.apply_renderer_monitor(&mut session);
        session
    }

    pub(crate) fn automation_recording_allowed(&self) -> bool {
        !self.deck_rehearsal && !self.selection_preview && (self.ui.enable_automation_in_record || !self.engine.transport.recording)
    }

    pub(crate) fn live_automation_writes_allowed(&self) -> bool {
        self.volume_preview.is_none() && self.automation_recording_allowed()
    }

    pub(crate) fn reset_record_automation_span(&mut self) {
        self.finish_mute_holds();
        self.break_automation_write_span();
        self.engine.hold_merge(None);
        if self.engine.merge_key() == Some(AUTOMATION_PASS) {
            self.engine.end_merge();
        }
    }

    /// A protected control can no longer finish a pending gesture or connect the next write
    /// across the interval during which it was protected.
    pub(super) fn discard_safe_automation_gestures(&mut self) {
        let edit = &self.engine.session().edit;
        use soundcraft_model::AutoParam;
        let writable = |track, param: &AutoParam| !automation_write_safe(edit, track) && automation_lane_enabled(edit, Write, track, param);
        self.touched.retain(|&track| writable(track, &AutoParam::Volume));
        self.touched_sends.retain(|&(track, slot)| writable(track, &AutoParam::SendLevel(slot as u8)));
        self.touched_send_pans.retain(|&(track, slot), _| writable(track, &AutoParam::SendPan(slot as u8)));
        self.latch_primes.retain(|(track, param)| writable(TrackId(*track), param));
        self.latched_curves.retain(|(track, param), _| AutoParam::parse(param).is_some_and(|param| writable(*track, &param)));
        if self.touch_volume.as_ref().is_some_and(|touch| !writable(touch.track, &AutoParam::Volume)) {
            self.touch_volume = None;
        }
        if self.trim_fader.as_ref().is_some_and(|trim| {
            let param = trim.slot.map_or_else(soundcraft_model::volume_trim_param, soundcraft_model::send_trim_param);
            !writable(trim.track, &param)
        }) {
            self.trim_fader = None;
            self.refresh_playback_monitor();
        }
        if self
            .plugin_param_drag
            .as_ref()
            .is_some_and(|drag| !writable(drag.track, &AutoParam::Plugin { slot: drag.slot as u8, param: drag.param.into() }))
        {
            self.plugin_param_drag = None;
        }
        let session = self.engine.session();
        let rides = self.vca_rides.len();
        self.vca_rides.retain(|track, _| session.track(*track).is_some_and(|member| vca_ride_enabled(session, member)));
        if self.vca_rides.len() != rides {
            self.refresh_playback_monitor();
        }
        let held_mutes = self.held_mutes.len();
        self.held_mutes.retain(|track, _| writable(TrackId(*track), &AutoParam::Mute));
        if self.held_mutes.len() != held_mutes {
            self.refresh_playback_monitor();
        }
    }

    /// While playing, record volume automation from fader positions for tracks in Write mode, and
    /// for Touch/Latch tracks whose fader is (or, for Latch, was) being moved. Send levels and
    /// compatible send pans follow the same rules from their own controls. Each point replaces the
    /// automation since the previous one, and Stop writes a last point. A pass and whatever is
    /// dragged during it, its fader included, are one undo step.
    pub(crate) fn write_automation(&mut self) {
        use soundcraft_model::{AutoParam, AutomationMode as M, AutomationWriteType as W};
        self.discard_safe_automation_gestures();
        if self.volume_preview.is_some() {
            return;
        }
        if !self.automation_recording_allowed() {
            self.reset_record_automation_span();
            return;
        }
        let closed: Vec<_> = self.held_mutes.keys().copied().filter(|track| !self.can_hold_mute(TrackId(*track))).collect();
        for track in closed {
            self.finish_mute_hold(track);
        }
        if self.engine.session().edit.flag(soundcraft_model::AUTOMATION_SUSPENDED) {
            if self.is_playing() {
                self.clear_latch_primes();
            }
            self.plugin_param_drag = None;
            if self.last_write_at != i64::MIN
                || !self.touched.is_empty()
                || !self.touched_sends.is_empty()
                || !self.touched_send_pans.is_empty()
                || self.trim_fader.is_some()
            {
                self.clear_automation_pass();
            }
            return;
        }
        let playing = self.is_playing();
        let edit = &self.engine.session().edit;
        let volume_armed = !edit.flag(W::Volume.disarmed_flag());
        let pan_armed = !edit.flag(W::Pan.disarmed_flag());
        let send_armed = !edit.flag(W::SendLevel.disarmed_flag());
        let send_pan_armed = !edit.flag(W::SendPan.disarmed_flag());
        if edit.flag(W::Plugin.disarmed_flag()) {
            self.plugin_param_drag = None;
        }
        if !volume_armed {
            self.volume_write_at = None;
            self.touch_volume = None;
        }
        if !send_armed {
            self.send_write_at = None;
        }
        if !send_pan_armed {
            self.touched_send_pans.values_mut().for_each(|at| *at = None);
        }
        let may_write = playing
            && (volume_armed || pan_armed || send_armed || send_pan_armed)
            && self.engine.session().tracks.iter().any(|t| {
                self.trim_fader.as_ref().is_some_and(|trim| trim.track == t.id)
                    || volume_trim_writes(edit, t)
                    || (!automation_write_safe(edit, t.id) && matches!(t.mixer.automation_mode, M::Write | M::Touch | M::Latch | M::TouchLatch))
            });
        self.engine.hold_merge(may_write.then_some(AUTOMATION_PASS));
        if !playing
            && self.touched.is_empty()
            && self.touched_sends.is_empty()
            && self.touched_send_pans.is_empty()
            && self.written_automation.is_empty()
        {
            self.break_automation_write_span();
            return;
        }
        let pos = self.engine.transport.position;
        if playing && (self.latch_punch_at.is_some() || !self.latch_primes.is_empty()) && self.latch_punch_at.is_none_or(|punch| pos >= punch) {
            self.begin_primed_latch(self.latch_punch_at.unwrap_or(pos));
        }
        // The gesture state cached from the known UI phase, never hidden-tick stale input.
        let dragging = self.pointer_down;
        let fader_track = match &self.gesture {
            Some(Gesture::Fader { track, .. }) if dragging => Some(*track),
            _ => None,
        };
        if playing {
            self.match_touch_release(fader_track, pos);
        }
        let trim_held = dragging
            && self.trim_fader.as_ref().is_some_and(|trim| match self.gesture {
                Some(Gesture::Fader { track, .. }) => trim.track == track && trim.slot.is_none(),
                Some(Gesture::SendFader { track, slot }) => trim.track == track && trim.slot == Some(slot),
                _ => false,
            });
        self.write_trim_automation(pos, playing, trim_held);
        let step = self.engine.session().sample_rate.samples(0.02);
        if playing && !automation_step_due(pos, self.last_write_at, step) {
            return;
        }
        self.last_write_at = if playing { pos } else { i64::MIN };
        self.write_volume_automation(pos, playing, fader_track, volume_armed);
        let send_from = self.send_write_at;
        let send_fader = match &self.gesture {
            Some(Gesture::SendFader { track, slot }) => Some((*track, *slot)),
            _ => None,
        };
        let edit = &self.engine.session().edit;
        self.touched_sends.retain(|&(track, slot)| !edit.flag(&soundcraft_model::inactive_send_flag(track, slot)));
        let send_writes: Vec<(TrackId, M, usize, f32)> = self
            .engine
            .session()
            .tracks
            .iter()
            .filter(|t| send_armed && !t.inactive && !automation_write_safe(edit, t.id))
            .flat_map(|t| {
                let m = t.mixer.automation_mode;
                t.mixer.sends.iter().enumerate().filter_map(move |(slot, s)| s.as_ref().map(|s| (t.id, m, slot, s.level_db)))
            })
            .filter(|&(t, m, slot, _)| {
                if edit.flag(&soundcraft_model::inactive_send_flag(t, slot))
                    || !automation_lane_enabled(edit, Write, t, &AutoParam::SendLevel(slot as u8))
                {
                    return false;
                }
                let touched_now = dragging && send_fader == Some((t, slot));
                match m {
                    M::Write => playing || self.wrote_tracks.contains(&t),
                    M::Touch => touched_now,
                    M::Latch | M::TouchLatch => {
                        !self.latch_primes.contains(&(t.0, AutoParam::SendLevel(slot as u8)))
                            && (touched_now || self.touched_sends.contains(&(t, slot)))
                    }
                    _ => false,
                }
            })
            .collect();
        self.send_write_at = (playing && !send_writes.is_empty()).then_some(pos);
        for (track, mode, slot, value) in send_writes {
            let param = format!("send_{}_level", (b'a' + slot as u8) as char);
            // Another send may have kept writing across this send's inactive or protected interval.
            let from = send_from.filter(|at| {
                self.touched_sends.contains(&(track, slot))
                    && self.written_automation.get(&(track.0, param.clone())).and_then(|spans| spans.last()).is_some_and(|span| span.end == *at)
            });
            self.write_automation_point(track, param, pos, from, value);
            self.touched_sends.insert((track, slot));
            if playing && mode == M::Write {
                self.wrote_tracks.insert(track);
            }
        }
        if send_pan_armed {
            self.write_send_pan_automation(pos, playing);
        }
        if !playing {
            self.finish_automation_pass();
        }
    }

    fn write_volume_automation(&mut self, pos: Samples, playing: bool, fader_track: Option<TrackId>, volume_armed: bool) {
        use soundcraft_model::{AutoParam, AutomationMode as M};
        let volume_from = self.volume_write_at;
        let edit = &self.engine.session().edit;
        let writes: Vec<_> = self
            .engine
            .session()
            .tracks
            .iter()
            .filter(|t| {
                volume_armed && !t.inactive && !automation_write_safe(edit, t.id) && automation_lane_enabled(edit, Write, t.id, &AutoParam::Volume)
            })
            .filter_map(|t| {
                let m = t.mixer.automation_mode;
                let touched_now = fader_track == Some(t.id);
                let write = match m {
                    M::Write => playing || self.wrote_tracks.contains(&t.id),
                    M::Touch | M::TouchLatch => touched_now,
                    M::Latch => !self.latch_primes.contains(&(t.id.0, AutoParam::Volume)) && (touched_now || self.touched.contains(&t.id)),
                    _ => false,
                };
                let from = if volume_uses_touch(m) {
                    self.touch_volume.as_ref().filter(|touch| touch.track == t.id).map(|touch| touch.last_at)
                } else {
                    volume_from.filter(|_| self.touched.contains(&t.id))
                };
                write.then_some((t.id, m, t.mixer.volume_db, from))
            })
            .collect();
        if playing && let Some((track, ..)) = writes.iter().find(|&&(track, mode, ..)| Some(track) == fader_track && volume_uses_touch(mode)) {
            if let Some(touch) = &mut self.touch_volume {
                touch.last_at = pos;
            } else {
                let previous =
                    self.engine.session().track(*track).and_then(|t| t.lane(&AutoParam::Volume)).filter(|lane| !lane.points.is_empty()).cloned();
                self.touch_volume = Some(crate::TouchVolume { track: *track, previous, last_at: pos });
            }
        }
        self.volume_write_at = (playing && !writes.is_empty()).then_some(pos);
        for (track, mode, value, from) in writes {
            if let Some(target) = self.vca_rides.get(&track).map(|ride| ride.db) {
                self.write_vca_member_level(track, pos, from, target);
            } else {
                self.write_automation_point(track, "volume".into(), pos, from, value);
            }
            self.touched.insert(track);
            if playing && mode == M::Write {
                self.wrote_tracks.insert(track);
            }
        }
    }

    pub(super) fn finish_trim_before_mode_change(&mut self, params: &serde_json::Value) {
        use soundcraft_model::AutomationMode;
        let Some(trim) = &self.trim_fader else { return };
        let exits_trim =
            params.get("mode").and_then(serde_json::Value::as_str).and_then(AutomationMode::from_id).is_some_and(|mode| mode != AutomationMode::Trim);
        if exits_trim
            && soundcraft_engine::cmd::tracks_required(&self.engine, "mix.automation_mode", params).is_ok_and(|tracks| tracks.contains(&trim.track))
        {
            self.write_trim_automation(self.engine.transport.position, false, false);
        }
    }

    fn coalesce_completed_trim(&mut self) {
        let tracks = std::mem::take(&mut self.trim_pass_tracks);
        if self.ui.trim_coalesce != crate::preferences::TrimCoalesce::AfterPass {
            return;
        }
        let session = self.engine.session();
        let tracks: Vec<_> = tracks
            .into_iter()
            .filter(|&track| {
                !automation_write_safe(&session.edit, track)
                    && session.track(track).is_some_and(|track| {
                        volume_trim_lane(track).is_some_and(|lane| !lane.points.is_empty())
                            || track.automation.iter().any(|lane| soundcraft_model::send_trim_slot(&lane.param).is_some() && !lane.points.is_empty())
                    })
            })
            .collect();
        if !tracks.is_empty() {
            let _ = self.engine.execute_merged("track.coalesce_trim", &json!({"tracks": tracks}), AUTOMATION_PASS);
        }
    }

    fn finish_automation_pass(&mut self) {
        use soundcraft_model::AutomationMode as M;
        self.extend_automation_to_stop_endpoint();
        self.thin_completed_pass();
        self.coalesce_completed_trim();
        if let Some(mode) = self.ui.after_write.mode() {
            let tracks = self
                .engine
                .session()
                .tracks
                .iter()
                .filter(|t| {
                    self.wrote_tracks.contains(&t.id)
                        && t.mixer.automation_mode == M::Write
                        && !automation_write_safe(&self.engine.session().edit, t.id)
                })
                .map(|t| t.id.0)
                .collect::<Vec<_>>();
            if !tracks.is_empty() {
                let _ = self.engine.execute_merged("mix.automation_mode", &json!({"tracks": tracks, "mode": mode.label()}), AUTOMATION_PASS);
            }
        }
        self.clear_automation_pass();
    }

    pub(crate) fn write_to_end_command(&mut self, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        let id = "automation.write_to_end_on_stop";
        if let Some(value) = params.get("value") {
            if value.as_bool().ok_or_else(|| "`value` must be a boolean.".to_string())? {
                let selection = self.engine.session().edit.selection;
                let end = soundcraft_engine::cmd::position_param(&self.engine, id, params, "end")
                    .map_err(|error| error.to_string())?
                    .or_else(|| (!selection.is_empty()).then_some(selection.end))
                    .ok_or_else(|| "Choose a nonempty selection or an explicit write endpoint.".to_string())?;
                if end <= self.position() {
                    return Err("The write endpoint must be after the current position.".into());
                }
                self.automation_write_end = Some(end);
            } else {
                self.automation_write_end = None;
            }
        }
        Ok(json!({"end": self.automation_write_end}))
    }

    pub(crate) fn write_back_to_punch(&mut self) -> Result<serde_json::Value, String> {
        use soundcraft_model::{AUTOMATION_SUSPENDED, AutoParam, AutomationMode as M, AutomationWriteType as W, Route, send_pan_width_compatible};
        let s = self.engine.session();
        if !self.is_playing() || !self.live_automation_writes_allowed() || s.edit.flag(AUTOMATION_SUSPENDED) {
            return Err("Write Back to Punch needs running, enabled automation.".into());
        }
        let at = self.engine.transport.position;
        let mut writes = Vec::new();
        for ((track, id), spans) in &self.written_automation {
            let (Some(track), Some(param), Some(span)) = (s.track(TrackId(*track)), AutoParam::parse(id), spans.last()) else { continue };
            if track.inactive || automation_write_safe(&s.edit, track.id) || span.start >= at || span.end > at {
                continue;
            }
            let (kind, value, previous, latched, touching) = match param {
                AutoParam::Volume => (
                    W::Volume,
                    track.mixer.volume_db,
                    self.volume_write_at.filter(|_| self.touched.contains(&track.id)),
                    self.touched.contains(&track.id),
                    matches!(self.gesture, Some(Gesture::Fader { track: selected, .. }) if selected == track.id)
                        && self.touch_volume.as_ref().is_some_and(|touch| touch.track == track.id && touch.last_at == span.end),
                ),
                AutoParam::SendLevel(slot) | AutoParam::SendPan(slot) => {
                    let slot = usize::from(slot);
                    let Some(send) = track.mixer.sends.get(slot).and_then(Option::as_ref) else { continue };
                    if matches!(param, AutoParam::SendPan(_)) {
                        let Route::Bus(bus) = send.target else { continue };
                        if !s.bus(bus).is_some_and(|bus| send_pan_width_compatible(track, bus.format)) {
                            continue;
                        }
                        let previous = self.touched_send_pans.get(&(track.id, slot));
                        (
                            W::SendPan,
                            send.pan,
                            previous.copied().flatten(),
                            previous.is_some(),
                            matches!(self.gesture, Some(Gesture::SendPan { track: selected, slot: current }) if selected == track.id && current == slot),
                        )
                    } else {
                        (
                            W::SendLevel,
                            send.level_db,
                            self.send_write_at.filter(|_| self.touched_sends.contains(&(track.id, slot))),
                            self.touched_sends.contains(&(track.id, slot)),
                            matches!(self.gesture, Some(Gesture::SendFader { track: selected, slot: current }) if selected == track.id && current == slot),
                        )
                    }
                }
                _ => continue,
            };
            if previous != Some(span.end) || s.edit.flag(kind.disarmed_flag()) || !automation_lane_enabled(&s.edit, Write, track.id, &param) {
                continue;
            }
            let writing = match track.mixer.automation_mode {
                M::Write => true,
                M::Touch => self.pointer_down && touching,
                M::TouchLatch if param == AutoParam::Volume => self.pointer_down && touching,
                M::Latch | M::TouchLatch => latched && !self.latch_primes.contains(&(track.id.0, param.clone())),
                _ => false,
            };
            let Some(lane) = track.lane(&param).filter(|_| writing) else { continue };
            let before = (span.start > 0 && lane.points.binary_search_by_key(&(span.start - 1), |point| point.at).is_err())
                .then(|| lane.value_at(span.start - 1, value));
            let after = (at < soundcraft_time::MAX_POSITION && lane.points.binary_search_by_key(&(at + 1), |point| point.at).is_err())
                .then(|| lane.value_at(at + 1, value));
            writes.push((track.id, param, id.clone(), span.start, value, before, after));
        }
        if writes.is_empty() {
            return Err("No level or send control is writing from an earlier punch point.".into());
        }

        for (track, param, id, start, value, before, after) in &writes {
            for (position, value) in [(*start - 1, *before), (at + 1, *after)] {
                if let Some(value) = value {
                    let point = json!({"track": track.0, "param": id, "at": position, "value": value});
                    let _ = self.engine.execute_merged("automation.set_point", &point, AUTOMATION_PASS);
                }
            }
            self.write_automation_point(*track, id.clone(), *start, None, *value);
            self.write_automation_point(*track, id.clone(), at, Some(*start), *value);
            match *param {
                AutoParam::Volume => {
                    self.volume_write_at = Some(at);
                    if let Some(touch) = &mut self.touch_volume
                        && touch.track == *track
                    {
                        touch.last_at = at;
                    }
                }
                AutoParam::SendLevel(_) => self.send_write_at = Some(at),
                AutoParam::SendPan(slot) => {
                    self.touched_send_pans.insert((*track, usize::from(slot)), Some(at));
                }
                _ => {}
            }
        }
        Ok(json!({"lanes": writes.len()}))
    }

    fn extend_automation_to_stop_endpoint(&mut self) {
        use soundcraft_model::{AutoParam, AutomationMode as M, AutomationWriteType as W, plugin_automation_protected_flag};
        let at = self.engine.transport.position;
        let Some(end) = self.automation_write_end.take().filter(|end| *end > at) else { return };
        let session = self.engine.session();
        let mut extensions = Vec::new();
        for ((track, param), spans) in &self.written_automation {
            // Only a control still writing at Stop has a terminal sample to extend.
            if spans.last().is_none_or(|span| span.end != at) {
                continue;
            }
            let track = TrackId(*track);
            let Some(target) = session.track(track) else { continue };
            let Some(parameter) = AutoParam::parse(param) else { continue };
            let kind = match parameter {
                AutoParam::Volume => W::Volume,
                AutoParam::Pan(_) => W::Pan,
                AutoParam::Mute => W::Mute,
                AutoParam::SendLevel(_) => W::SendLevel,
                AutoParam::SendPan(_) => W::SendPan,
                AutoParam::SendMute(_) => W::SendMute,
                AutoParam::Plugin { slot, .. } => {
                    if session.edit.flag(&plugin_automation_protected_flag(track, usize::from(slot))) {
                        continue;
                    }
                    W::Plugin
                }
            };
            if target.inactive
                || automation_write_safe(&session.edit, track)
                || !matches!(target.mixer.automation_mode, M::Write | M::Touch | M::Latch | M::TouchLatch)
                || session.edit.flag(kind.disarmed_flag())
                || !automation_lane_enabled(&session.edit, Write, track, &parameter)
            {
                continue;
            }
            let latch_mode =
                target.mixer.automation_mode == M::Latch || (target.mixer.automation_mode == M::TouchLatch && parameter != AutoParam::Volume);
            if latch_mode && latched_control_value(target, &parameter).is_some() && !self.control_is_latched(target, &parameter) {
                continue;
            }
            let Some(lane) = target.lane(&parameter) else { continue };
            let last_written = if matches!(parameter, AutoParam::Mute | AutoParam::SendMute(_)) { at.saturating_sub(1) } else { at };
            let value = lane.value_at(last_written, 0.0);
            let after = end + 1;
            let restore = (end < soundcraft_time::MAX_POSITION && lane.points.binary_search_by_key(&after, |point| point.at).is_err())
                .then(|| lane.value_at(after, value));
            extensions.push((track, param.clone(), value, restore));
        }
        for (track, param, value, restore) in extensions {
            self.write_automation_point(track, param.clone(), at, None, value);
            self.write_automation_point(track, param.clone(), end, Some(at), value);
            if let Some(value) = restore {
                // This anchor restores the original curve and is never part of the written span.
                let point = json!({"track": track.0, "param": param, "at": end + 1, "value": value});
                let _ = self.engine.execute_merged("automation.set_point", &point, AUTOMATION_PASS);
            }
        }
    }

    fn write_send_pan_automation(&mut self, pos: Samples, playing: bool) {
        use soundcraft_model::{AutoParam, AutomationMode as M, Route, send_pan_width_compatible};
        let active = match self.gesture {
            Some(Gesture::SendPan { track, slot }) if self.pointer_down => Some((track, slot)),
            _ => None,
        };
        let s = self.engine.session();
        self.touched_send_pans.retain(|&(track, slot), _| !s.edit.flag(&soundcraft_model::inactive_send_flag(track, slot)));
        let mut writes = Vec::new();
        for track in s.tracks.iter().filter(|track| !track.inactive && track.channels() == 1 && !automation_write_safe(&s.edit, track.id)) {
            let mode = track.mixer.automation_mode;
            if !matches!(mode, M::Write | M::Touch | M::Latch | M::TouchLatch) {
                continue;
            }
            for (slot, send) in track.mixer.sends.iter().enumerate() {
                let Some(send) = send else { continue };
                if s.edit.flag(&soundcraft_model::inactive_send_flag(track.id, slot))
                    || !automation_lane_enabled(&s.edit, Write, track.id, &AutoParam::SendPan(slot as u8))
                {
                    continue;
                }
                let Route::Bus(bus) = send.target else { continue };
                if !s.bus(bus).is_some_and(|bus| send_pan_width_compatible(track, bus.format)) {
                    continue;
                }
                let key = (track.id, slot);
                let previous = self.touched_send_pans.get(&key);
                let write = match mode {
                    M::Write => playing || previous.is_some(),
                    M::Touch => active == Some(key),
                    M::Latch | M::TouchLatch => {
                        !self.latch_primes.contains(&(track.id.0, AutoParam::SendPan(slot as u8))) && (active == Some(key) || previous.is_some())
                    }
                    _ => false,
                };
                if write {
                    writes.push((key, mode, send.pan, previous.copied().flatten().filter(|last| *last <= pos)));
                }
            }
        }
        // Discontinuous Touch gestures must leave the intervening automation alone.
        self.touched_send_pans.values_mut().for_each(|at| *at = None);
        for ((track, slot), mode, value, from) in writes {
            self.write_automation_point(track, format!("send_{}_pan", (b'a' + slot as u8) as char), pos, from, value);
            self.touched_send_pans.insert((track, slot), Some(pos));
            if playing && mode == M::Write {
                self.wrote_tracks.insert(track);
            }
        }
    }

    fn match_touch_release(&mut self, fader_track: Option<TrackId>, pos: Samples) {
        let Some(touch) = &self.touch_volume else { return };
        let s = self.engine.session();
        let track =
            s.track(touch.track).filter(|t| !t.inactive && !automation_write_safe(&s.edit, t.id) && volume_uses_touch(t.mixer.automation_mode));
        let Some(track) = track.filter(|_| pos >= touch.last_at) else {
            // Changing mode or wrapping playback ends this stretch of the pass.
            self.touch_volume = None;
            return;
        };
        if fader_track == Some(touch.track) {
            return;
        }
        let release = track.mixer.volume_db;
        let Some(touch) = self.touch_volume.take() else { return };
        let ride = self.vca_rides.remove(&touch.track);
        if touch.previous.is_none() && ride.is_none() {
            return;
        }
        let duration = self.engine.session().sample_rate.samples(f64::from(self.ui.automation_match_ms) / 1000.0);
        let end = pos.saturating_add(duration.max(1));
        let fallback = ride.as_ref().map_or(release, |ride| ride.previous_fader);
        let destination = touch.previous.as_ref().map_or(fallback, |lane| lane.value_at(end, fallback));
        if let Some(ride) = ride {
            self.write_vca_member_level(touch.track, pos, Some(touch.last_at), ride.db);
            self.refresh_playback_monitor();
        } else {
            self.write_automation_point(touch.track, "volume".into(), pos, Some(touch.last_at), release);
        }
        self.write_automation_point(touch.track, "volume".into(), end, Some(pos), destination);
    }

    fn write_vca_member_level(&mut self, track: TrackId, at: Samples, from: Option<Samples>, db: f32) {
        self.remember_latched_curve(track, "volume");
        let mut args = json!({"track": track, "at": at, "db": db});
        if let Some(from) = from.filter(|&from| from <= at) {
            args["from"] = from.into();
        }
        if self.engine.execute_merged("automation.write_vca_member_level", &args, AUTOMATION_PASS).is_ok() {
            if let Some(latch) = self.latched_curves.get_mut(&(track, "volume".into())) {
                latch.first_at.get_or_insert(at);
                latch.last_at = Some(at);
            }
            self.record_written_span(track, "volume".into(), from, at);
        }
    }

    fn write_automation_point(&mut self, track: TrackId, param: String, at: Samples, from: Option<Samples>, value: f32) {
        let edit = &self.engine.session().edit;
        if automation_write_safe(edit, track)
            || soundcraft_model::AutoParam::parse(&param).is_some_and(|param| !automation_lane_enabled(edit, Write, track, &param))
        {
            return;
        }
        self.remember_latched_curve(track, &param);
        let mut point = json!({"track": track.0, "param": param, "at": at, "value": value});
        if let Some(from) = from {
            point["from"] = from.into();
        }
        if self.engine.execute_merged("automation.set_point", &point, AUTOMATION_PASS).is_err() {
            return;
        }
        if let Some(latch) = self.latched_curves.get_mut(&(track, param.clone())) {
            latch.first_at.get_or_insert(at);
            latch.last_at = Some(at);
        }
        self.record_written_span(track, param, from, at);
    }

    pub(super) fn record_written_span(&mut self, track: TrackId, param: String, from: Option<Samples>, at: Samples) {
        let spans = self.written_automation.entry((track.0, param)).or_default();
        if let Some(span) = spans.last_mut()
            && from == Some(span.end)
            && at >= span.end
        {
            span.end = at;
        } else {
            spans.push(Range::point(at));
        }
    }

    fn thin_completed_pass(&mut self) {
        if !self.ui.thin_automation_after_pass {
            return;
        }
        for ((track, param), mut spans) in std::mem::take(&mut self.written_automation) {
            if param == "mute" || automation_write_safe(&self.engine.session().edit, TrackId(track)) {
                continue;
            }
            // Loops can write to the same stretch repeatedly. Thin overlaps once so the error
            // bound is measured against the final written curve.
            spans.sort_unstable_by_key(|span| span.start);
            let mut spans = spans.into_iter().peekable();
            while let Some(mut span) = spans.next() {
                while let Some(overlap) = spans.next_if(|next| next.start <= span.end) {
                    span.end = span.end.max(overlap.end);
                }
                if !span.is_empty() {
                    let _ = self.engine.execute_merged(
                        "automation.thin",
                        &json!({"track": track, "param": param, "start": span.start, "end": span.end, "tolerance": self.ui.automation_thin_tolerance}),
                        AUTOMATION_PASS,
                    );
                }
            }
        }
    }

    fn clear_automation_pass(&mut self) {
        self.touched.clear();
        let had_vca_rides = !self.vca_rides.is_empty();
        self.vca_rides.clear();
        if had_vca_rides {
            self.refresh_playback_monitor();
        }
        self.touched_sends.clear();
        self.touched_send_pans.clear();
        self.wrote_tracks.clear();
        self.latched_curves.clear();
        self.released_latch_pointer = None;
        self.written_automation.clear();
        self.break_automation_write_span();
        self.engine.hold_merge(None);
        self.engine.end_merge();
    }

    fn break_automation_write_span(&mut self) {
        self.touch_volume = None;
        if self.trim_fader.take().is_some() {
            self.refresh_playback_monitor();
        }
        self.plugin_param_drag = None;
        self.last_write_at = i64::MIN;
        self.volume_write_at = None;
        self.send_write_at = None;
        self.touched_send_pans.values_mut().for_each(|at| *at = None);
    }

    pub(crate) fn clamp_latch_punch_to_playhead(&mut self, at: Samples) {
        if let Some(punch) = &mut self.latch_punch_at {
            // A seek or a recording gap can skip preroll. Leave that earlier timeline alone.
            *punch = (*punch).max(at);
        }
    }

    /// Play from the selection, honouring loop playback and selection end.
    pub fn play_from_selection(&mut self) {
        let s = self.engine.session();
        if s.edit.flag("options.dynamic_transport") {
            let from = soundcraft_engine::cmd::dynamic_playback_start(s);
            let (end, looped) = self.dynamic_playback_span(from);
            self.start_local_play(from, end, looped);
            return;
        }
        let sel = s.edit.selection;
        let preroll = if s.edit.pre_post_roll && !s.edit.flag(PRE_ROLL_DISABLED_FLAG) { s.edit.pre_roll } else { 0 };
        let postroll = if s.edit.pre_post_roll && !s.edit.flag(POST_ROLL_DISABLED_FLAG) { s.edit.post_roll } else { 0 };
        if s.edit.loop_playback && !sel.is_empty() {
            self.start_local_play(sel.start, None, Some(sel));
        } else if !sel.is_empty() {
            self.start_local_play((sel.start - preroll).max(0), Some(sel.end + postroll), None);
        } else {
            self.start_local_play((sel.start - preroll).max(0), None, None);
        }
    }

    fn dynamic_playback_span(&self, from: Samples) -> (Option<Samples>, Option<Range>) {
        let s = self.engine.session();
        let range = soundcraft_engine::cmd::dynamic_playback_range(s);
        if !s.edit.flag("options.dynamic_transport") || range.is_empty() || from >= range.end {
            return (None, None);
        }
        if s.edit.loop_playback && soundcraft_playback::loops(range) {
            (None, Some(range))
        } else {
            let postroll = if s.edit.pre_post_roll { s.edit.post_roll } else { 0 };
            (Some(range.end.saturating_add(postroll)), None)
        }
    }

    fn online_timecode_source(&self) -> Option<&str> {
        let session = self.engine.session();
        if self.online_ltc_channel().is_some() || !session.edit.flag("options.transport_online") {
            return None;
        }
        soundcraft_engine::cmd::midi_timecode_source(session)
    }

    fn connected_timecode_port(&self, inputs: &soundcraft_playback::midi::MidiInputs) -> Option<u8> {
        soundcraft_engine::cmd::midi_timecode_source(self.engine.session())
            .filter(|name| inputs.ports().iter().any(|port| port.open && port.name == *name))
            .map(|source| inputs.feed().ports().assign(source))
            .filter(|&port| port != u8::MAX)
    }

    /// Convert the external address using the same origin, span and offset as transport chase.
    fn timecode_position(&self, frame: i64, rate: soundcraft_time::FrameRate) -> Option<Samples> {
        let session = self.engine.session();
        let at = if let Some(span) = soundcraft_engine::cmd::external_timecode_span(session) {
            span.locate(frame, rate, session.sample_rate, session.timecode_start)?
        } else {
            rate.samples_at_frame(frame, session.sample_rate).saturating_sub(session.timecode_start)
        };
        let offset = soundcraft_engine::cmd::external_timecode_offset(session);
        Some(at.saturating_add(offset))
    }

    pub(crate) fn external_spot_position(&self) -> Option<Samples> {
        let inputs = self.midi_inputs.as_ref()?;
        let source = self.connected_timecode_port(inputs)?;
        let position = inputs.feed().stationary_timecode(source)?;
        let at = self.timecode_position(position.frame, position.rate)?;
        (0..=soundcraft_time::MAX_POSITION).contains(&at).then_some(at)
    }

    pub(crate) fn receive_midi_timecode(&mut self) {
        if self.pending_online_record.as_ref().is_some_and(|request| {
            self.online_timecode_source() != Some(request.source.as_str())
                || soundcraft_engine::cmd::online_record_policy(self.engine.session()) != request.mode
        }) {
            self.cancel_online_recording();
            self.ui.status = crate::localization::text("Online recording canceled because its timecode settings changed").into();
        }
        let online = self.online_timecode_source().is_some();
        let policy = soundcraft_engine::cmd::midi_timecode_freewheel(self.engine.session());
        let monitor_clock = online && policy.frames > 0 && !self.engine.transport.recording;
        let Some(inputs) = &self.midi_inputs else {
            if monitor_clock {
                self.advance_midi_freewheel(policy);
            }
            return;
        };
        let observe = online || self.engine.session().edit.flag("options.auto_spot_clips");
        let source = observe.then(|| self.connected_timecode_port(inputs)).flatten();
        let lock = online.then(|| soundcraft_engine::cmd::midi_timecode_lock_frames(self.engine.session()));
        if self.midi_chase_lock_frames != lock {
            inputs.feed().reset_timecode_stability();
            self.midi_chase_lock_frames = lock;
        }
        let (changed, position) = inputs.feed().timecode_with_stability(source);
        if !online || (changed && source.is_some()) || (source.is_none() && !monitor_clock) {
            self.midi_chase_started = false;
            self.midi_chase_clock = None;
            self.midi_freewheeling = false;
        }
        if !monitor_clock {
            self.midi_chase_clock = None;
            self.midi_freewheeling = false;
        } else if self.midi_chase_started
            && self.is_playing()
            && let Some((position, _)) = position.filter(|(position, _)| !position.locate)
        {
            self.observe_midi_chase_clock(position.rate);
        } else if self.advance_midi_freewheel(policy) {
            return;
        }
        if !online {
            return;
        }
        let Some((position, stable)) = position else { return };
        let session = self.engine.session();
        let span = soundcraft_engine::cmd::external_timecode_span(session);
        let waiting_to_record = self.pending_online_record.is_some();
        if self.engine.transport.recording
            || (waiting_to_record && position.locate)
            || (!waiting_to_record && self.midi_chase_started && (span.is_none() || !position.locate))
        {
            return;
        }
        if let Some(required) = lock.filter(|&required| (waiting_to_record || !self.midi_chase_started) && stable < required) {
            self.ui.status =
                crate::localized_format!("Waiting for stable MIDI Timecode ({stable}/{required} frames)", stable = stable, required = required);
            return;
        }
        let Some(at) = self.timecode_position(position.frame, position.rate) else {
            self.ui.status = crate::localization::text("Incoming MIDI Timecode is outside the external span").into();
            return;
        };
        if !(0..=soundcraft_time::MAX_POSITION).contains(&at) {
            if span.is_some() {
                self.ui.status = crate::localization::text("Incoming MIDI Timecode is outside the session timeline").into();
            }
            return;
        }
        if let Some(request) = &self.pending_online_record {
            let start = if let Some(range) = request.range {
                if at < range.start {
                    self.ui.status = crate::localization::text("Locked to MIDI Timecode. Waiting for the selected record start.").into();
                    return;
                }
                // A moving MTC address is decoded every two frames. Accept the first update
                // at the boundary, and require a new record request after a late start or seek.
                let update = position.rate.samples_at_frame(2, session.sample_rate).max(1);
                if at >= range.end || at - range.start >= update {
                    self.cancel_online_recording();
                    self.ui.status = crate::localization::text("MIDI Timecode passed the selected record start").into();
                    return;
                }
                RecordStart::Bounded(range)
            } else {
                RecordStart::AtTimecode(at)
            };
            self.cancel_online_recording();
            if self.start_recording_in(None, start) {
                self.midi_chase_started = true;
                self.ui.status = crate::localization::text("Recording in sync with MIDI Timecode").into();
            }
            return;
        }
        if self.midi_chase_started {
            self.engine.transport_requests.push(TransportRequest::Locate(at));
            self.ui.status = crate::localization::text("Located to incoming MIDI Timecode").into();
            return;
        }
        self.midi_chase_started = true;
        self.start_play(at, None, None);
        if monitor_clock && !position.locate {
            self.observe_midi_chase_clock(position.rate);
        }
        self.ui.status = crate::localization::text("MIDI Timecode synchronized").into();
    }

    fn observe_midi_chase_clock(&mut self, rate: soundcraft_time::FrameRate) {
        self.midi_chase_clock = Some((self.uptime, rate));
        if std::mem::take(&mut self.midi_freewheeling) {
            self.ui.status = crate::localization::text("MIDI Timecode synchronized").into();
        }
    }

    fn advance_midi_freewheel(&mut self, policy: soundcraft_engine::cmd::MidiTimecodeFreewheel) -> bool {
        let Some((last, rate)) = self.midi_chase_clock.filter(|_| self.midi_chase_started && self.is_playing()) else { return false };
        let (n, d) = rate.rational();
        let frame = d as f64 / n as f64;
        let elapsed = (self.uptime - last).max(0.0);
        // The decoder produces a complete moving address every two transmitted frames.
        if elapsed > (2.0 + f64::from(policy.frames)) * frame {
            self.midi_chase_clock = None;
            self.midi_chase_started = false;
            self.midi_freewheeling = false;
            if let Some(inputs) = &self.midi_inputs {
                inputs.feed().reset_timecode_stability();
            }
            use soundcraft_engine::cmd::MidiTimecodeLoss;
            self.ui.status = match policy.on_loss {
                MidiTimecodeLoss::Stop => {
                    self.stop_play();
                    crate::localization::text("MIDI Timecode lost. Playback stopped.").into()
                }
                MidiTimecodeLoss::Disengage => {
                    let _ = self.run("options.transport_online", json!({"value":false}));
                    crate::localization::text("MIDI Timecode lost. Playback continues locally.").into()
                }
            };
            true
        } else {
            if elapsed > 2.0 * frame && !self.midi_freewheeling {
                self.midi_freewheeling = true;
                self.ui.status = crate::localization::text("MIDI Timecode freewheel").into();
            }
            false
        }
    }

    fn send_midi_machine_control(&mut self, destination: &str, device: u8, play: bool) {
        let Some(packet) = soundcraft_playback::MachineControlPacket::addressed(device, play) else { return };
        #[cfg(test)]
        let sent = self.services.mmc_output_fixture.as_ref().map_or_else(|| packet.send(destination), |send| send(destination, packet.bytes()));
        #[cfg(not(test))]
        let sent = packet.send(destination);
        self.ui.status = match sent {
            Ok(()) => {
                let message = if play { "Sent Play to {port}" } else { "Sent Stop to {port}" };
                crate::localization::format_named(message, &[("port", crate::localization::Arg::new(&destination))])
            }
            Err(error) => crate::localized_format!("MIDI Machine Control output: {error}", error = error),
        };
    }

    /// Apply engine transport requests to the player and recorder. A reset also clears
    /// per-document capture, edit-gesture and meter state.
    fn apply_transport_requests(&mut self) {
        let reqs: Vec<TransportRequest> = std::mem::take(&mut self.engine.transport_requests);
        for r in reqs {
            let half_speed_recording = self.engine.transport.recording && self.player.as_ref().is_some_and(|player| player.speed() == 0.5);
            if (half_speed_recording || !self.track_punches.is_empty())
                && matches!(
                    r,
                    TransportRequest::Play
                        | TransportRequest::PlayFrom(_)
                        | TransportRequest::PlaySelection
                        | TransportRequest::HalfSpeed
                        | TransportRequest::Locate(_)
                )
            {
                self.ui.status = crate::localization::text(if half_speed_recording {
                    "Stop the half-speed recording before moving the transport."
                } else {
                    "Close the track punches before moving the transport."
                })
                .into();
                continue;
            }
            if let Some(status) = self.waiting_for_external_timecode()
                && matches!(r, TransportRequest::Play | TransportRequest::PlayFrom(_) | TransportRequest::PlaySelection | TransportRequest::HalfSpeed
                    | TransportRequest::TogglePlay if !self.is_playing())
            {
                self.ui.status = crate::localization::text(status).into();
                continue;
            }
            if self.waiting_for_midi_note
                && matches!(
                    r,
                    TransportRequest::Play
                        | TransportRequest::PlayFrom(_)
                        | TransportRequest::PlaySelection
                        | TransportRequest::AuditionSelectionRange(_)
                        | TransportRequest::HalfSpeed
                        | TransportRequest::Locate(_)
                )
            {
                self.stop_play();
            }
            if self.selection_preview
                && matches!(
                    r,
                    TransportRequest::PlayFrom(_) | TransportRequest::PlaySelection | TransportRequest::HalfSpeed | TransportRequest::Locate(_)
                )
            {
                self.stop_play();
            }
            match r {
                TransportRequest::ResetSession => {
                    self.cancel_track_punches();
                    self.cancel_picture_start();
                    self.cancel_online_recording();
                    self.ltc_source = None;
                    self.ltc_chase_clock = None;
                    self.picture_ltc = None;
                    self.video.reset_presentation();
                    self.last_pulled_picture_position = None;
                    self.waiting_for_midi_note = false;
                    self.deck_rehearsal = false;
                    self.selection_preview = false;
                    if let Some(p) = &self.player {
                        p.stop();
                        p.reset_loudness();
                        p.set_recording(false);
                        p.clear_routed_recorder();
                        p.set_speed(1.0);
                        p.locate(self.engine.transport.position);
                    }
                    self.sim = None;
                    // The old capture belongs to the replaced document, never to the new one.
                    self.recorder = None;
                    self.routed_recorder = None;
                    self.recorder_failed = false;
                    self.punch = None;
                    self.gesture = None;
                    self.clear_latch_primes();
                    self.held_mutes.clear();
                    self.volume_preview = None;
                    self.automation_write_end = None;
                    self.trim_pass_tracks.clear();
                    self.clear_automation_pass();
                    self.edit_layout.follow_hold = false;
                    self.primed_playback = None;
                    self.shuttle_target = None;
                    self.quick_punch_spans.clear();
                    self.quick_punch_start = None;
                    self.meters.clear();
                    self.main_meter = MeterDisplay::default();
                }
                TransportRequest::Play => {
                    if !self.is_playing()
                        && !self.waiting_for_midi_note
                        && self.pending_online_record.is_none()
                        && self.pending_picture_start.is_none()
                    {
                        self.play_with_record_lock();
                    }
                }
                TransportRequest::PlayFrom(at) => {
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        self.transport_link.jump = self.transport_link.jump.wrapping_add(1);
                    }
                    let (end, looped) = self.dynamic_playback_span(at);
                    if self.is_playing() {
                        self.video.reset_presentation();
                        self.last_pulled_picture_position = None;
                        // A scene launch replaces the temporary playback session while the transport
                        // is already rolling; the player must switch before it is told to play from
                        // the new boundary or it keeps rendering the edit timeline.
                        self.refresh_scene_preview_before_play();
                        if let Some(p) = &self.player {
                            if let Some(pull) = self.local_audio_pull() {
                                p.play_with_audio_pull(at, end, looped, pull);
                            } else {
                                p.play(at, end, looped);
                            }
                        }
                        if let Some(sim) = &mut self.sim {
                            *sim = (at, end, looped);
                        }
                        self.play_loop = looped;
                        self.finish_mute_holds();
                        self.break_automation_write_span();
                        self.clamp_latch_punch_to_playhead(at);
                        self.engine.transport.position = at;
                    } else {
                        self.start_local_play(at, end, looped);
                    }
                }
                TransportRequest::PrimePlayback => self.prime_playback(),
                TransportRequest::AuditionRange { from, to } => {
                    self.shuttle_target = Some(to);
                    self.start_local_play(from, Some(to), None);
                    self.ui.status = crate::localization::text("Auditioning the navigated span").into();
                }
                TransportRequest::Stop | TransportRequest::Pause => {
                    self.engine.cancel_deck_transport();
                    self.stop_play();
                }
                TransportRequest::TogglePlay => {
                    if self.is_playing() || self.waiting_for_midi_note || self.pending_online_record.is_some() || self.pending_picture_start.is_some()
                    {
                        self.stop_play();
                    } else {
                        self.play_with_record_lock();
                    }
                }
                TransportRequest::Record if self.deck_rehearsal => {
                    self.ui.status = crate::localization::text("Recording is unavailable during a deck rehearsal").into();
                }
                TransportRequest::Record if self.selection_preview => {
                    self.ui.status = crate::localization::text("Recording is unavailable during a selection preview").into();
                }
                TransportRequest::Record => self.toggle_recording(),
                TransportRequest::TrackPunch { tracks, value } => self.apply_track_punches(tracks, value),
                TransportRequest::Locate(at) => {
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        self.transport_link.jump = self.transport_link.jump.wrapping_add(1);
                    }
                    self.cancel_count_in();
                    self.cancel_prepared_recording();
                    self.cancel_picture_start();
                    self.video.break_presentation_span();
                    self.last_pulled_picture_position = None;
                    let playing = self.is_playing();
                    if let Some(p) = &self.player
                        && (playing || soundcraft_playback::timecode_output::destination(self.engine.session()).is_some())
                    {
                        p.locate(at);
                    }
                    if playing {
                        if let Some(sim) = &mut self.sim {
                            sim.0 = at;
                        }
                        self.finish_mute_holds();
                        self.break_automation_write_span();
                        self.clamp_latch_punch_to_playhead(at);
                    }
                    self.engine.transport.position = at;
                }
                TransportRequest::DeckPlay { from, end } => {
                    if soundcraft_engine::cmd::serial_deck_online(self.engine.session())
                        && !self.is_playing()
                        && !self.engine.transport.recording
                        && !self.waiting_for_midi_note
                    {
                        self.deck_rehearsal = end.is_some();
                        self.start_play(from, end, None);
                    }
                }
                TransportRequest::RemoteDeck(action) => self.follow_deck_transport(action),
                TransportRequest::RemoteAutoEdit { range, policy } => self.perform_remote_auto_edit(range, policy),
                TransportRequest::PlaySelection => {
                    let sel = self.engine.session().edit.selection;
                    self.start_local_play(sel.start, Some(sel.end.max(sel.start + 1)), None);
                }
                TransportRequest::AuditionSelectionRange(span) => {
                    if !self.is_playing() && !self.engine.transport.recording {
                        self.selection_preview = true;
                        self.start_play(span.start, Some(span.end), None);
                    }
                }
                TransportRequest::HalfSpeed if self.engine.transport.recording => {
                    self.ui.status = crate::localization::text("Stop recording before changing the transport speed.").into();
                }
                TransportRequest::HalfSpeed => {
                    if let Some(p) = &self.player {
                        p.set_speed(0.5);
                    }
                    self.play_from_selection();
                }
                TransportRequest::Scrub(at) => self.engine.transport.position = at,
                TransportRequest::OfflinePreview(audition) => {
                    if !self
                        .player
                        .as_ref()
                        .is_some_and(|player| player.play_offline_preview_on(&audition.processed, &audition.dry, audition.bypass, audition.audition))
                    {
                        self.ui.status = crate::localization::text("No audio output is available for audition.").into();
                    }
                }
                TransportRequest::OfflinePreviewBypass(bypass) => {
                    if let Some(player) = &self.player {
                        player.set_offline_preview_bypass(bypass);
                    }
                }
                TransportRequest::StopOfflinePreview => {
                    if let Some(player) = &self.player {
                        player.stop_offline_preview();
                    }
                }
                TransportRequest::MidiMachineControl { destination, device, play } => {
                    if soundcraft_engine::cmd::midi_machine_control_online(self.engine.session()) {
                        self.send_midi_machine_control(&destination, device, play);
                    }
                }
                TransportRequest::AllNotesOff => {}
            }
        }
    }

    /// Apply requests, read back the position and refresh meters.
    fn follow_deck_transport(&mut self, action: soundcraft_engine::deck::RemoteAction) {
        use soundcraft_engine::deck::{RemoteAction, RemoteStatus};
        if !matches!(self.engine.deck_remote_status(), RemoteStatus::Following)
            || !soundcraft_engine::cmd::serial_deck_online(self.engine.session())
            || self.engine.transport.recording
            || self.waiting_for_midi_note
            || self.deck_rehearsal
            || self.online_external_timecode()
        {
            return;
        }
        match action {
            RemoteAction::Play if !self.is_playing() => self.play_from_selection(),
            RemoteAction::Stop if self.is_playing() => self.stop_play(),
            _ => {}
        }
    }

    fn perform_remote_auto_edit(&mut self, range: Range, policy: u64) {
        if self.engine.deck_auto_edit_permitted(policy)
            && range.start >= 0
            && !range.is_empty()
            && !self.engine.transport.recording
            && !self.is_playing()
            && !self.waiting_for_midi_note
            && !self.deck_rehearsal
            && !self.quit_requested
            && self.start_recording_in(None, RecordStart::Bounded(range))
        {
            self.ui.status = crate::localization::text("Recording the remote Auto Edit range").into();
        }
    }

    pub(crate) fn handle_transport(&mut self, dt: f32) {
        self.apply_transport_requests();
        self.confirm_track_punch_starts();
        self.engine.advance_deck_transport(!self.waiting_for_midi_note && !self.quit_requested);
        if self.waiting_for_midi_note && self.player.as_ref().is_some_and(|p| !p.waiting_for_midi_note()) {
            self.waiting_for_midi_note = false;
            self.mark_play_started(self.record_start);
            self.ui.status = crate::localization::text("Recording MIDI").into();
        }
        if let Some(p) = &self.player {
            let playing = p.is_playing();
            let ended = self.engine.transport.playing && !playing;
            if ended {
                p.set_speed(1.0);
            }
            if self.engine.transport.playing {
                let position = p.position();
                let picture = p.picture_position();
                let wrapped = match picture {
                    Some(at) => self.last_pulled_picture_position.is_some_and(|previous| at < previous),
                    None => position < self.engine.transport.position,
                };
                self.last_pulled_picture_position = picture;
                if wrapped && let Some(looped) = self.play_loop {
                    self.video.finish_presentation_span(looped.end);
                }
                self.engine.transport.position = position;
            }
            let now = self.uptime;
            let meter_interval = if self.ui.window == MainWindow::Mix { 1.0 / 60.0 } else { 1.0 / 20.0 };
            if now - self.last_meter_poll >= meter_interval {
                let fresh = p.take_meters(&mut self.meter_snapshot);
                age_meters(&mut self.meter_snapshot, fresh, now, &mut self.last_meter_block);
                self.last_meter_poll = now;
            }
            let snap = &self.meter_snapshot;
            let meter_config = MeterConfig::from_edit(&self.engine.session().edit);
            for (id, m) in &snap.tracks {
                let kind = self.engine.session().track(*id).map(|track| track.kind);
                let profile = meter_config.for_track(kind);
                let d = self.meters.entry(*id).or_default();
                feed_meter(d, m.peak, &m.peaks, m.gain_reduction_db, dt, &profile);
                if m.plugin_failures.count != d.plugin_failures {
                    d.plugin_failures = m.plugin_failures.count;
                    if let Some(msg) = failed_plugin_status(self.engine.session(), *id, m.plugin_failures.last) {
                        self.ui.status = msg;
                    }
                }
            }
            feed_meter(&mut self.main_meter, snap.main.peak, &snap.main.peaks, 0.0, dt, &meter_config.profile(true));
            if ended {
                if let Some(target) = self.shuttle_target.take() {
                    self.engine.transport.position = target;
                    self.engine.session_mut().edit.playhead = target;
                }
                self.stop_play();
            }
        } else if let Some((pos, end, looped)) = &mut self.sim {
            let sr = self.engine.session().sample_rate.as_f64();
            *pos += (f64::from(dt) * sr) as i64;
            if let Some(l) = looped
                && *pos >= l.end
            {
                self.video.finish_presentation_span(l.end);
                *pos = l.start;
            }
            self.engine.transport.position = *pos;
            if let Some(end) = end.filter(|&end| *pos >= end) {
                if self.deck_rehearsal || self.selection_preview {
                    self.engine.transport.position = end;
                }
                self.video.finish_presentation_span(end);
                self.stop_play();
            }
        }
        if self.engine.session().edit.flag(COUNT_IN_FLAG) && self.engine.transport.position >= self.record_start {
            self.finish_count_in();
        }
        if !self.meters_live() {
            let meter_config = MeterConfig::from_edit(&self.engine.session().edit);
            for (id, d) in &mut self.meters {
                let kind = self.engine.session().track(*id).map(|track| track.kind);
                feed_meter(d, [0.0, 0.0], &[], 0.0, dt, &meter_config.for_track(kind));
            }
            feed_meter(&mut self.main_meter, [0.0, 0.0], &[], 0.0, dt, &meter_config.profile(true));
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod remote_auto_edit_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod online_record_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod half_speed_record_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scene_launch_while_rolling_switches_playback_to_the_sketch_snapshot() {
        let engine = crate::Engine::default();
        let (player, mut callback) = crate::Player::callback_fixture(engine.session_arc());
        let mut app = SoundApp::new(engine, Some(player), crate::Services::default());
        app.run("scene.new", json!({"name":"Rolling"})).unwrap();
        app.run("scene.add_tone", json!({"scene":0,"track":0,"seconds":0.25})).unwrap();
        app.run("transport.play", json!({})).unwrap();
        app.handle_transport(0.0);
        assert!(app.is_playing());

        app.run("scene.launch_cell", json!({"scene":0,"track":0,"at":1})).unwrap();
        app.handle_transport(0.0);
        assert!(app.is_playing(), "the scene launch keeps the transport rolling");
        assert_eq!(app.engine.transport.position, 96_000, "the launch starts at the sketch quantum");
        let playing = app.playback_session();
        assert_eq!(playing.tracks.len(), 3, "the player now renders the sketch snapshot");
        assert_eq!(playing.tracks[0].clips().len(), 1);
        assert_eq!(playing.tracks[0].clips()[0].start, 96_000);
        let mut output = vec![0.0; 1024];
        callback(&mut output);
        let peak = output.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
        assert!(peak > 0.01, "the callback renderer switched from the silent edit timeline to the sketch tone");

        app.run("track.new", json!({"kind":"audio"})).unwrap();
        app.handle_transport(0.0);
        assert!(app.engine.scene_playback().is_some(), "editing the timeline does not invalidate the scene take");
        output.fill(0.0);
        callback(&mut output);
        let peak = output.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
        assert!(peak > 0.01, "the callback stays on the sketch snapshot after an unrelated edit");
    }

    #[test]
    fn stale_deck_transport_actions_are_ignored_in_local_mode() {
        use soundcraft_engine::deck::RemoteAction;
        let mut app = SoundApp::new(crate::Engine::default(), None, crate::Services::default());
        app.engine.transport_requests.push(TransportRequest::RemoteDeck(RemoteAction::Play));
        app.handle_transport(0.0);
        assert!(!app.is_playing());

        app.run("transport.play", json!({})).unwrap();
        app.handle_transport(0.0);
        app.engine.transport_requests.push(TransportRequest::RemoteDeck(RemoteAction::Stop));
        app.handle_transport(0.0);
        assert!(app.is_playing());
        assert!(!app.engine.transport.recording);
    }

    #[test]
    fn a_bounded_deck_rehearsal_preserves_the_edit_and_blocks_recording() {
        let mut e = crate::Engine::default();
        let selection = Range::new(48_000, 53_760);
        e.session_mut().edit.selection = selection;
        e.session_mut().edit.insertion_follows_playback = true;
        let mut app = SoundApp::new(e, None, crate::Services::default());
        app.engine.transport_requests.push(TransportRequest::DeckPlay { from: selection.start, end: Some(selection.end) });
        app.handle_transport(0.0);
        assert!(app.is_playing());
        assert!(!app.live_automation_writes_allowed());
        app.run("transport.record", json!({})).unwrap();
        app.handle_transport(0.0);
        assert!(!app.engine.transport.recording);
        assert!(app.ui.status.contains("rehearsal"));

        app.handle_transport(1.0);
        assert!(!app.is_playing());
        assert!(!app.engine.transport.recording);
        assert_eq!(app.engine.transport.position, selection.end);
        assert_eq!(app.engine.session().edit.selection, selection);
        assert!(app.live_automation_writes_allowed());
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn finish_fixture_midi_recording(
        app: &mut SoundApp,
        feed: &std::sync::Arc<soundcraft_playback::midi::MidiFeed>,
        mut callback: impl FnMut(&mut [f32]) + Send,
        mut output: Vec<f32>,
    ) {
        app.run("transport.stop", json!({})).unwrap();
        std::thread::scope(|scope| {
            let (done, completed) = std::sync::mpsc::channel();
            let (ready, running) = std::sync::mpsc::sync_channel(0);
            let input = std::sync::Arc::clone(feed);
            scope.spawn(move || {
                ready.send(()).unwrap();
                while matches!(completed.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)) {
                    if input.pass_owed() {
                        callback(&mut output);
                    }
                    std::thread::yield_now();
                }
            });
            running.recv().unwrap();
            app.handle_transport(0.0);
            let _ = done.send(());
        });
        assert!(!app.engine.transport.recording);
        assert!(feed.captured(1));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn computer_keys_monitor_and_record_until_key_up_or_window_blur() {
        use egui::{Event, Key, Modifiers};
        use egui_kittest::{Harness, kittest::Queryable};
        use soundcraft_model::{ChannelFormat, ClipContent, Insert, Session, TrackKind};
        use soundcraft_playback::midi::MidiInputs;

        let mut session = Session::default();
        let track = session.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Computer keys fixture"));
        let instrument = session.track_mut(track).unwrap();
        instrument.mixer.record_arm = true;
        let mut synth = Insert::new("subtractive_synth");
        synth.params.insert("amp_release".into(), 5.0);
        instrument.instrument = Some(synth);
        let engine = crate::Engine::new(session);
        let (player, mut callback) = crate::Player::callback_fixture(engine.session_arc());
        let mut app = SoundApp::new(engine, Some(player), crate::Services::default());
        app.midi_inputs = Some(MidiInputs::with_port_names(Vec::new(), Vec::new()));
        app.attach_midi(app.player.as_ref().unwrap());
        let feed = app.midi_inputs.as_ref().unwrap().feed().clone();
        assert_eq!(feed.connected(), 0);
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1024.0, 768.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
        let key = |key, pressed, repeat, modifiers| Event::Key { key, physical_key: Some(key), pressed, repeat, modifiers };
        h.run_steps(4);
        h.event(key(Key::K, true, false, Modifiers::SHIFT));
        h.event(key(Key::K, false, false, Modifiers::SHIFT));
        h.run_steps(2);
        assert_eq!(feed.connected(), 1);
        h.get_by_label("Keyboard velocity").set_value_accesskit(83.0);
        h.get_by_label("Keyboard octave").set_value_accesskit(4.0);
        h.run_steps(2);
        h.get_by_label("Play Computer Keys").click();
        h.run_steps(2);

        // The transport record shortcut works with the play surface focused.
        h.event(key(Key::F12, true, false, Modifiers::NONE));
        h.event(key(Key::F12, false, false, Modifiers::NONE));
        h.run_steps(2);
        assert!(h.state().engine.transport.recording);
        let mut output = vec![0.0; 1024];
        callback(&mut output);

        // Original performance: hold C4 and F4 together, release one earlier, then lose window focus.
        h.event(key(Key::A, true, false, Modifiers::NONE));
        h.event(key(Key::F, true, false, Modifiers::NONE));
        h.run_steps(2);
        for _ in 0..12 {
            callback(&mut output);
        }
        assert!(output.iter().any(|sample| sample.abs() > 0.003));
        h.event(key(Key::A, true, true, Modifiers::NONE));
        h.event(key(Key::A, false, false, Modifiers::CTRL));
        h.run_steps(2);
        for _ in 0..36 {
            callback(&mut output);
        }
        assert!(output.iter().any(|sample| sample.abs() > 0.003));

        h.input_mut().focused = false;
        h.event(Event::WindowFocused(false));
        h.run_steps(2);
        for _ in 0..12 {
            callback(&mut output);
        }
        assert!(output.iter().all(|sample| sample.abs() < 0.003));
        finish_fixture_midi_recording(h.state_mut(), &feed, callback, output);

        let clips = h.state().engine.session().track(track).unwrap().clips();
        assert_eq!(clips.len(), 1);
        let ClipContent::Midi { sequence } = &clips[0].content else { panic!("expected a MIDI clip") };
        assert_eq!(sequence.notes.len(), 2, "host auto-repeat never lengthens the take with retriggered notes");
        let short = sequence.notes.iter().find(|note| note.pitch == 72).unwrap();
        let long = sequence.notes.iter().find(|note| note.pitch == 77).unwrap();
        assert_eq!((short.velocity, long.velocity), (83, 83));
        assert!(short.length > 0 && long.length > short.length * 2, "note lengths follow the time the keys were held");

        // A repeat after returning to the host window must not restart a key released on blur.
        let activity = feed.activity();
        h.input_mut().focused = true;
        h.event(Event::WindowFocused(true));
        h.event(key(Key::F, true, true, Modifiers::NONE));
        h.run_steps(2);
        assert_eq!(feed.activity(), activity);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_latched_desktop_controller_take_keeps_the_physical_pedal_up_and_stops_overwriting_at_stop() {
        use soundcraft_engine::Engine;
        use soundcraft_midi::{CtrlEvent, CtrlKind, Sequence};
        use soundcraft_model::{ChannelFormat, Clip, ClipContent, Insert, Session, TrackKind};
        use soundcraft_playback::{Player, midi::MidiInputs};

        let mut session = Session::default();
        let range = Range::new(0, 65_536);
        session.edit.selection = range;
        let track = session.add_track(TrackKind::Instrument, ChannelFormat::Stereo, None);
        let id = session.new_clip_id();
        let controller = |at, number, value| CtrlEvent {
            tick: session.tempo.samples_to_ticks(at, session.sample_rate),
            channel: 0,
            kind: CtrlKind::Cc(number),
            value,
        };
        // Original fixture: two pedal changes before the actual stop of the punch and one after.
        let sequence = Sequence {
            ctrls: vec![controller(8_192, 64, 12), controller(16_384, 64, 22), controller(16_384, 1, 79), controller(49_152, 64, 85)],
            ..Sequence::default()
        };
        let instrument = session.track_mut(track).unwrap();
        instrument.mixer.record_arm = true;
        let mut synth = Insert::new("subtractive_synth");
        synth.params.insert("amp_release".into(), 5.0);
        instrument.instrument = Some(synth);
        instrument.playlist_mut().unwrap().clips.push(Clip::midi(id, "Pedal fixture", 0, range.len(), sequence));
        let engine = Engine::new(session);
        let (player, mut callback) = Player::callback_fixture(engine.session_arc());
        let mut app = SoundApp::new(engine, Some(player), crate::Services::default());
        let inputs = MidiInputs::with_port_names(Vec::new(), vec!["Fixture keys".into()]);
        let feed = std::sync::Arc::clone(inputs.feed());
        let port = feed.ports().assign("Fixture keys");
        app.midi_inputs = Some(inputs);
        app.attach_midi(app.player.as_ref().unwrap());
        app.run("options.midi_merge", json!({"value": true})).unwrap();
        app.run("options.midi_merge_release", json!({"mode": "latch"})).unwrap();
        app.run("transport.record", json!({})).unwrap();
        app.handle_transport(0.0);
        let mut output = vec![0.0; 1024];
        callback(&mut output);
        feed.receive(port, &[0xB0, 64, 127]);
        feed.receive(port, &[0x90, 69, 110]);
        callback(&mut output);
        feed.receive(port, &[0x80, 69, 64]);
        for _ in 0..44 {
            callback(&mut output);
        }
        assert!(output.iter().any(|sample| sample.abs() > 0.003), "the held pedal sustains a released live key");
        feed.receive(port, &[0xB0, 64, 0]);
        for _ in 0..8 {
            callback(&mut output);
        }
        assert!(output.iter().all(|sample| sample.abs() < 0.003), "a physically released pedal ends the live note even when Latch is on");
        finish_fixture_midi_recording(&mut app, &feed, callback, output);

        let clip = &app.engine.session().track(track).unwrap().clips()[0];
        let ClipContent::Midi { sequence } = &clip.content else { panic!("expected a MIDI clip") };
        let pedals: Vec<_> = sequence.ctrls.iter().filter(|event| event.kind == CtrlKind::Cc(64)).map(|event| event.value).collect();
        assert_eq!(pedals, [127, 0, 85], "the take removes covered automation and retains the played pedal-up and the event after Stop");
        assert!(sequence.ctrls.iter().any(|event| event.kind == CtrlKind::Cc(1) && event.value == 79));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_desktop_midi_loop_take_keeps_each_round_on_its_own_playlist() {
        use soundcraft_engine::{Engine, io::MidiPass};
        use soundcraft_model::{ChannelFormat, ClipContent, Insert, Session, TrackKind};
        use soundcraft_playback::{Player, midi::MidiInputs};

        let mut session = Session::default();
        let range = Range::new(32_768, 40_960);
        session.edit.selection = range;
        let track = session.add_track(TrackKind::Instrument, ChannelFormat::Stereo, None);
        let instrument = session.track_mut(track).unwrap();
        instrument.mixer.record_arm = true;
        instrument.instrument = Some(Insert::new("subtractive_synth"));
        let engine = Engine::new(session);
        let (player, mut callback) = Player::callback_fixture(engine.session_arc());
        let mut app = SoundApp::new(engine, Some(player), crate::Services::default());
        let inputs = MidiInputs::with_port_names(Vec::new(), vec!["Fixture keys".into()]);
        let feed = std::sync::Arc::clone(inputs.feed());
        let port = feed.ports().assign("Fixture keys");
        app.midi_inputs = Some(inputs);
        app.attach_midi(app.player.as_ref().unwrap());
        app.run("options.loop_record", json!({"value": true})).unwrap();
        app.run("transport.record", json!({})).unwrap();
        app.handle_transport(0.0);
        let mut output = vec![0.0; 1024];
        for _ in 0..3 {
            callback(&mut output);
        }
        // Original notes in two different positions on successive rounds.
        feed.receive(port, &[0x90, 55, 99]);
        callback(&mut output);
        feed.receive(port, &[0x80, 55, 0]);
        for _ in 0..21 {
            callback(&mut output);
        }
        feed.receive(port, &[0x90, 71, 99]);
        callback(&mut output);
        feed.receive(port, &[0x80, 71, 0]);
        callback(&mut output);

        let pass = app.end_midi_pass().unwrap();
        let player = app.player.as_ref().unwrap();
        player.stop();
        player.end_recording(pass);
        callback(&mut output);
        let stopped = app.midi_pass_stopped_at(Some(pass)).unwrap();
        let (clips, problem) = app.finish_midi_take(range, false, true, MidiPass::Loop { stopped: Some(stopped), marked: true });
        assert_eq!((clips, problem), (2, None));
        let mut onsets = Vec::new();
        let mut audible_blocks = Vec::new();
        for (index, pitch) in [(0, 55), (1, 71)] {
            app.run("track.playlist_select", json!({"track": track.0, "index": index})).unwrap();
            let clip = &app.engine.session().track(track).unwrap().clips()[0];
            assert_eq!(clip.range(), range);
            let ClipContent::Midi { sequence } = &clip.content else { panic!("expected a MIDI clip") };
            assert_eq!(sequence.notes.iter().map(|note| note.pitch).collect::<Vec<_>>(), [pitch]);
            onsets.push(sequence.notes[0].start);
            let (player, mut render) = Player::callback_fixture(app.engine.session_arc());
            player.play(range.start, Some(range.end), None);
            let audible = (0..16).find(|_| {
                render(&mut output);
                output.iter().any(|sample| sample.abs() > 0.003)
            });
            audible_blocks.push(audible.expect("the selected take plays"));
        }
        assert!(onsets[0] < onsets[1], "onsets are relative to each round's start");
        assert!(audible_blocks[0] < audible_blocks[1], "playback follows the selected take's timing");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_expressive_take_replays_equal_pitches_as_independent_member_voices() {
        use soundcraft_midi::CtrlKind;
        use soundcraft_model::{ChannelFormat, ClipContent, Insert, Session, TrackKind};
        use soundcraft_playback::midi::MidiInputs;

        let mut session = Session::default();
        let id = session.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Expression fixture"));
        let track = session.track_mut(id).unwrap();
        track.mixer.record_arm = true;
        let mut synth = Insert::new("subtractive_synth");
        synth.params.extend([
            ("osc1_wave".into(), 2.0),
            ("osc_mix".into(), 0.0),
            ("filter_env_amount".into(), 0.0),
            ("cutoff".into(), 12_000.0),
            ("amp_attack".into(), 1.0),
            ("amp_release".into(), 3.0),
        ]);
        track.instrument = Some(synth);
        session.edit.selected_tracks.push(id);
        let mut engine = crate::Engine::new(session);
        engine.execute("track.midi_expression", &json!({"track": id.0, "enabled": true})).unwrap();
        let (player, mut callback) = crate::Player::callback_fixture(engine.session_arc());
        let mut app = SoundApp::new(engine, Some(player), crate::Services::default());
        let ports = MidiInputs::with_port_names(Vec::new(), vec!["Expressive fixture keys".into()]);
        let feed = ports.feed().clone();
        let port = feed.ports().assign("Expressive fixture keys");
        app.midi_inputs = Some(ports);
        app.attach_midi(app.player.as_ref().unwrap());
        app.run("transport.record", json!({})).unwrap();
        app.handle_transport(0.0);
        assert!(app.engine.transport.recording);
        let mut output = vec![0.0; 1024];
        callback(&mut output);

        // Original fixture: the same pitch on two members. Member 2 bends up one octave,
        // while member 3 keeps its own pressure and timbre at the unbent frequency.
        for message in [[0x91, 65, 105], [0x92, 65, 97], [0xE1, 0, 80], [0xD2, 92, 0], [0xB2, 74, 84]] {
            feed.receive(port, &message);
        }
        for _ in 0..28 {
            callback(&mut output);
        }
        assert!(output.iter().any(|sample| sample.abs() > 0.003));
        feed.receive(port, &[0x81, 65, 41]);
        for _ in 0..20 {
            callback(&mut output);
        }
        assert!(output.iter().any(|sample| sample.abs() > 0.003), "releasing member 2 leaves member 3 audible");
        feed.receive(port, &[0x82, 65, 38]);
        for _ in 0..12 {
            callback(&mut output);
        }
        assert!(output.iter().all(|sample| sample.abs() < 0.003));
        app.run("transport.stop", json!({})).unwrap();
        std::thread::scope(|scope| {
            let (done, completed) = std::sync::mpsc::channel();
            let input = feed.clone();
            scope.spawn(move || {
                while matches!(completed.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)) {
                    if input.pass_owed() {
                        callback(&mut output);
                    }
                    std::thread::yield_now();
                }
            });
            app.handle_transport(0.0);
            let _ = done.send(());
        });
        assert!(feed.captured(1));
        assert!(!app.engine.transport.recording);

        let session = app.engine.session();
        let clip = &session.track(id).unwrap().clips()[0];
        let ClipContent::Midi { sequence } = &clip.content else { panic!("expected a MIDI clip") };
        assert_eq!(sequence.notes.len(), 2);
        let first = sequence.notes.iter().find(|note| note.channel == 1).unwrap();
        let second = sequence.notes.iter().find(|note| note.channel == 2).unwrap();
        assert_eq!((first.pitch, second.pitch), (65, 65));
        assert!(first.end() < second.end());
        for (channel, kind) in [(1, CtrlKind::PitchBend), (2, CtrlKind::ChannelPressure), (2, CtrlKind::Cc(74))] {
            assert!(sequence.ctrls.iter().any(|controller| controller.channel == channel && controller.kind == kind));
        }

        let rate = session.sample_rate.as_f64();
        let sample_at = |tick| {
            let base = session.tempo.samples_to_ticks(clip.start, session.sample_rate);
            session.tempo.tick_to_samples(base + tick, session.sample_rate) as usize
        };
        let overlap = sample_at(first.start.max(second.start)) + 2048..sample_at(first.end()) - 512;
        let remaining = sample_at(first.end()) + 2048..sample_at(second.end()) - 512;
        let audio = soundcraft_mix::render_range(session, Range::new(0, clip.end()), 512);

        let magnitude = |samples: &[f32], hz: f64| {
            let (i, q) = samples.iter().enumerate().fold((0.0, 0.0), |(i, q), (n, &sample)| {
                let (sin, cos) = (std::f64::consts::TAU * hz * n as f64 / rate).sin_cos();
                (i + f64::from(sample) * cos, q + f64::from(sample) * sin)
            });
            i.hypot(q) / samples.len() as f64
        };
        let hz = 440.0 * 2.0f64.powf((65.0 - 69.0) / 12.0);
        let (both, last) = (&audio[0][overlap.clone()], &audio[0][remaining]);
        assert!(magnitude(both, hz) > 0.003 && magnitude(both, hz * 2.0) > 0.003, "both member-channel frequencies survive replay");
        assert!(magnitude(last, hz) > 0.003 && magnitude(last, hz * 2.0) < magnitude(both, hz * 2.0) * 0.1);

        let mut no_pressure = session.clone();
        let rendered_clip = no_pressure.find_clip_mut(clip.id).unwrap();
        let ClipContent::Midi { sequence } = &mut rendered_clip.content else { panic!("expected a MIDI clip") };
        sequence.ctrls.retain(|controller| controller.kind != CtrlKind::ChannelPressure);
        let neutral = soundcraft_mix::render_range(&no_pressure, Range::new(0, clip.end()), 512);
        let neutral = &neutral[0][overlap];
        assert!(magnitude(both, hz) < magnitude(neutral, hz) * 0.94, "pressure changes only the unbent member's level");
        assert!((magnitude(both, hz * 2.0) / magnitude(neutral, hz * 2.0) - 1.0).abs() < 0.02);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn online_transport_waits_for_its_midi_timecode_and_starts_at_the_decoded_position() {
        use soundcraft_midi::{Note, Sequence};
        use soundcraft_model::{ChannelFormat, Clip, Insert, Session, TrackKind};
        use soundcraft_playback::midi::MidiInputs;

        let mut session = Session { timecode_start: 48_000, ..Session::default() };
        let target = 48_000 * 2 + 4_800;
        let track = session.add_track(TrackKind::Instrument, ChannelFormat::Stereo, None);
        let clip = session.new_clip_id();
        let instrument = session.track_mut(track).unwrap();
        instrument.instrument = Some(Insert::new("subtractive_synth"));
        let sequence = Sequence {
            notes: vec![Note { pitch: 53, velocity: 112, release_velocity: 60, muted: false, channel: 0, start: 0, length: 960 }],
            ..Sequence::default()
        };
        instrument.playlist_mut().unwrap().clips.push(Clip::midi(clip, "Timecode cue fixture", target, 24_000, sequence));

        let engine = crate::Engine::new(session);
        let (player, mut callback) = crate::Player::callback_fixture(engine.session_arc());
        let mut app = SoundApp::new(engine, Some(player), crate::Services::default());
        let inputs = MidiInputs::with_port_names(Vec::new(), vec!["Fixture timecode".into(), "Other timecode".into()]);
        let feed = inputs.feed().clone();
        let selected = feed.ports().assign("Fixture timecode");
        let other = feed.ports().assign("Other timecode");
        app.midi_inputs = Some(inputs);
        app.attach_midi(app.player.as_ref().unwrap());
        app.run("setup.midi_timecode_input", json!({"source": "Fixture timecode"})).unwrap();
        app.run("options.transport_online", json!({"value": true})).unwrap();
        app.run("setup.external_timecode_offset", json!({"samples": 960})).unwrap();
        app.run("transport.play", json!({})).unwrap();
        app.receive_midi_timecode();
        app.handle_transport(0.0);
        assert!(!app.is_playing());

        // 00:00:03:00 at 25 fps. After two frames of quarter-frame transmission,
        // the position is 3 s + 3,840 samples, adjusted by the session start and offset.
        let qf = [0x00, 0x10, 0x23, 0x30, 0x40, 0x50, 0x60, 0x72];
        for data in qf {
            feed.receive(other, &[0xF1, data]);
        }
        for data in &qf[..7] {
            feed.receive(selected, &[0xF1, *data]);
        }
        app.receive_midi_timecode();
        app.handle_transport(0.0);
        assert!(!app.is_playing());
        feed.receive(selected, &[0xF1, qf[7]]);
        app.receive_midi_timecode();
        assert_eq!(app.engine.transport.position, target);
        let mut audio = vec![0.0; 1024];
        callback(&mut audio);
        callback(&mut audio);
        assert!(app.is_playing());
        assert!(audio.iter().any(|sample| sample.abs() > 0.003));
        assert_eq!(feed.activity(), (0, None));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn external_timecode_offset_rebases_the_same_incoming_frame_in_both_directions() {
        use soundcraft_model::Session;
        use soundcraft_playback::midi::MidiInputs;
        use soundcraft_time::FrameRate;

        // Original MTC full-frame message for 00:00:03:10 at 25 fps.
        let full_frame = [0xF0, 0x7E, 0x7F, 0x01, 0x01, 0x20, 0, 3, 10, 0xF7];
        for (setting, correction) in [(json!({}), 0), (json!({"samples":960}), 960), (json!({"frames":-2}), -3840)] {
            let session = Session { timecode_start: 48_000, frame_rate: FrameRate::Fps25, ..Session::default() };
            let engine = crate::Engine::new(session);
            let (player, mut callback) = crate::Player::callback_fixture(engine.session_arc());
            let mut app = SoundApp::new(engine, Some(player), crate::Services::default());
            let inputs = MidiInputs::with_port_names(Vec::new(), vec!["Generated timecode".into()]);
            let feed = inputs.feed().clone();
            let port = feed.ports().assign("Generated timecode");
            app.midi_inputs = Some(inputs);
            let result = app.run("setup.external_timecode_offset", setting).unwrap();
            assert_eq!(result["samples"].as_f64(), Some(correction as f64));
            app.run("setup.midi_timecode_input", json!({"source":"Generated timecode"})).unwrap();
            app.run("options.transport_online", json!({"value":true})).unwrap();
            app.receive_midi_timecode();
            feed.receive(port, &full_frame);
            app.receive_midi_timecode();
            app.handle_transport(0.0);
            let expected = 85 * 1920 - 48_000 + correction;
            assert_eq!(app.engine.transport.position, expected);
            assert_eq!(app.external_spot_position(), Some(expected));
            let source = feed.stationary_timecode(port).unwrap();
            assert_eq!((source.frame, source.rate), (85, FrameRate::Fps25));
            callback(&mut [0.0; 128]);
            assert!(app.is_playing());
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_delayed_picture_buffer_prepares_frames_before_aligned_audio_starts() {
        use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};

        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let file = Fixture(std::env::temp_dir().join(format!("sc-picture-prime-{}.mp4", std::process::id())));
        // Original individually identifiable frames from the in-tree generator.
        std::fs::write(&file.0, soundcraft_video::synth::h264_mp4(12, 1).unwrap()).unwrap();
        let cue = 24_000;
        for frames in [1, 7] {
            let mut engine = crate::Engine::default();
            engine.execute("file.import_video", &json!({"path":file.0,"at":20_000,"import_audio":false})).unwrap();
            let session = engine.session_mut();
            let audio = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Audio cue"));
            let source = soundcraft_engine::io::add_source(
                session,
                "Cue",
                craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.3; 64]] },
                None,
                FileFormat::Wav,
            );
            let clip = session.new_clip_id();
            soundcraft_engine::edit::place_clip(session, audio, Clip::audio(clip, "Cue", source, 0, cue, 64));
            engine.execute("edit.select", &json!({"start":cue})).unwrap();
            engine.execute("video.start_buffer", &json!({"frames":frames})).unwrap();

            let (player, mut callback) = crate::Player::callback_fixture(engine.session_arc());
            let mut app = SoundApp::new(engine, Some(player), crate::Services::default());
            app.ui.show_video = true;
            app.video.hold_prime_for_test();
            let ctx = egui::Context::default();
            app.run("transport.play", json!({})).unwrap();
            app.handle_transport(0.0);
            app.advance_picture_start(&ctx);
            app.uptime = 0.1;
            app.advance_picture_start(&ctx);
            let mut sound = vec![0.0; 1024];
            callback(&mut sound);
            assert!(!app.is_playing());
            assert!(sound.iter().all(|v| v.abs() < 0.001));
            let (prepared, index, secs) = app.video.deliver_prime_for_test(&ctx);
            assert_eq!((prepared, index), (frames, 2));
            assert!((secs - 2.0 / 24.0).abs() < 1e-9);
            app.advance_picture_start(&ctx);
            assert!(app.is_playing());
            assert_eq!(app.engine.transport.position, cue);
            assert_eq!(app.engine.session().track(audio).unwrap().clips()[0].start, cue);
            callback(&mut sound);
            assert!(sound.iter().any(|v| v.abs() > 0.01));
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn midi_timecode_freewheels_through_a_short_gap_and_follows_its_loss_policy() {
        use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};
        use soundcraft_playback::midi::MidiInputs;
        use soundcraft_time::{FrameRate, Timecode};

        for (loss, stops) in [("stop", true), ("disengage", false)] {
            let mut engine = crate::Engine::default();
            let session = engine.session_mut();
            let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Freewheel reference"));
            // Original continuous audio makes any premature transport stop audible.
            let source = soundcraft_engine::io::add_source(
                session,
                "Reference",
                craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.15; 48_000]] },
                None,
                FileFormat::Wav,
            );
            let clip = session.new_clip_id();
            soundcraft_engine::edit::place_clip(session, track, Clip::audio(clip, "Reference", source, 0, 0, 48_000));
            let (player, mut audio_callback) = crate::Player::callback_fixture(engine.session_arc());
            let mut app = SoundApp::new(engine, Some(player), crate::Services::default());
            let inputs = MidiInputs::with_port_names(Vec::new(), vec!["Generated clock".into()]);
            let feed = inputs.feed().clone();
            let port = feed.ports().assign("Generated clock");
            app.midi_inputs = Some(inputs);
            app.run("setup.midi_timecode_input", json!({"source":"Generated clock"})).unwrap();
            app.run("setup.midi_timecode_freewheel", json!({"frames":6,"on_loss":loss})).unwrap();
            app.run("options.transport_online", json!({"value":true})).unwrap();
            app.receive_midi_timecode();

            let send = |frame| {
                let tc = Timecode::from_frames(frame, FrameRate::Fps24);
                let components = [tc.frames as u8, tc.seconds as u8, tc.minutes as u8, tc.hours as u8];
                for (i, component) in components.into_iter().enumerate() {
                    feed.receive(port, &[0xF1, ((2 * i) as u8) << 4 | (component & 0x0F)]);
                    feed.receive(port, &[0xF1, ((2 * i + 1) as u8) << 4 | (component >> 4)]);
                }
            };
            send(0);
            app.receive_midi_timecode();
            assert!(app.is_playing());
            let mut audio = vec![0.0; 1024];
            audio_callback(&mut audio);
            audio_callback(&mut audio);
            let before = app.engine.transport.position;
            app.uptime = 0.15; // More than one address interval, inside the six-frame allowance.
            app.receive_midi_timecode();
            audio_callback(&mut audio);
            app.handle_transport(0.0);
            assert!(app.is_playing() && app.midi_freewheeling);
            assert!(app.engine.transport.position > before);
            assert!(audio.iter().any(|sample| sample.abs() > 0.01));

            send(4);
            app.uptime = 0.20;
            let before_recovery = app.engine.transport.position;
            app.receive_midi_timecode();
            assert!(app.is_playing() && !app.midi_freewheeling);
            assert_eq!(app.engine.transport.position, before_recovery);
            app.uptime = 0.60;
            app.receive_midi_timecode();
            assert!(!app.midi_chase_started && !app.midi_freewheeling);
            assert_eq!(app.is_playing(), !stops);
            assert_eq!(app.online_timecode_source().is_some(), stops);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn online_transport_requires_the_configured_stable_frames_at_two_reference_rates() {
        use soundcraft_playback::midi::MidiInputs;
        use soundcraft_time::{FrameRate, Timecode};
        for (format_bits, rate) in [(0, FrameRate::Fps24), (0x20, FrameRate::Fps25)] {
            let engine = crate::Engine::default();
            let (player, _callback) = crate::Player::callback_fixture(engine.session_arc());
            let mut app = SoundApp::new(engine, Some(player), crate::Services::default());
            let inputs = MidiInputs::with_port_names(Vec::new(), vec!["Generated clock".into()]);
            let feed = inputs.feed().clone();
            let port = feed.ports().assign("Generated clock");
            app.midi_inputs = Some(inputs);
            app.run("setup.midi_timecode_input", json!({"source":"Generated clock"})).unwrap();
            app.run("setup.midi_timecode_stability", json!({"frames":4})).unwrap();
            app.run("options.transport_online", json!({"value":true})).unwrap();
            app.receive_midi_timecode();
            let send = |app: &mut SoundApp, frame| {
                let label = Timecode::from_frames(frame, rate);
                let hour = label.hours as u8 | format_bits;
                let components = [label.frames as u8, label.seconds as u8, label.minutes as u8, hour];
                for (slot, component) in components.into_iter().enumerate() {
                    feed.receive(port, &[0xF1, (slot as u8 * 2) << 4 | (component & 15)]);
                    feed.receive(port, &[0xF1, (slot as u8 * 2 + 1) << 4 | (component >> 4)]);
                }
                app.receive_midi_timecode();
            };
            for frame in [20, 22, 27, 29] {
                send(&mut app, frame);
                assert!(!app.is_playing(), "the discontinuity must restart acquisition");
                assert_eq!(app.engine.transport.position, 0);
            }
            assert!(app.ui.status.contains("2/4"));
            send(&mut app, 31);
            assert!(app.is_playing());
            assert_eq!(app.engine.transport.position, rate.samples_at_frame(33, app.engine.session().sample_rate));
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn external_timecode_span_admits_only_in_range_locates_across_midnight() {
        use soundcraft_model::Session;
        use soundcraft_playback::midi::MidiInputs;
        let sr = soundcraft_time::SampleRate::HZ_48000;
        let session = Session { timecode_start: sr.samples(86_399.0), frame_rate: soundcraft_time::FrameRate::Fps24, ..Session::default() };
        let engine = crate::Engine::new(session);
        let (player, mut callback) = crate::Player::callback_fixture(engine.session_arc());
        let mut app = SoundApp::new(engine, Some(player), crate::Services::default());
        let inputs = MidiInputs::with_port_names(Vec::new(), vec!["Fixture clock".into()]);
        let feed = inputs.feed().clone();
        let port = feed.ports().assign("Fixture clock");
        app.midi_inputs = Some(inputs);
        app.run("setup.midi_timecode_input", json!({"source":"Fixture clock"})).unwrap();
        app.run("options.transport_online", json!({"value":true})).unwrap();
        app.run("setup.external_timecode_span", json!({"start":"23:59:59:08","end":"00:00:00:18"})).unwrap();
        app.receive_midi_timecode();
        let send = |app: &mut SoundApp, h, m, s, f| {
            feed.receive(port, &[0xF0, 0x7E, 0x7F, 0x01, 0x01, h, m, s, f, 0xF7]);
            app.receive_midi_timecode();
            app.handle_transport(0.0);
        };
        send(&mut app, 23, 59, 58, 0);
        assert_eq!(app.engine.transport.position, 0);
        assert!(app.ui.status.contains("outside"));
        send(&mut app, 23, 59, 59, 12);
        let mut buffer = [0.0; 128];
        callback(&mut buffer);
        assert_eq!(app.engine.transport.position, 24_000);
        send(&mut app, 0, 0, 0, 12);
        assert_eq!(app.engine.transport.position, 72_000);
        send(&mut app, 0, 0, 1, 0);
        assert_eq!(app.engine.transport.position, 72_000);
        assert!(app.ui.status.contains("outside"));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn machine_control_plays_and_stops_only_from_the_selected_source_and_device() {
        use soundcraft_midi::{Note, Sequence};
        use soundcraft_model::{ChannelFormat, Clip, Insert, Session, TrackKind};
        use soundcraft_playback::midi::MidiInputs;

        let mut session = Session::default();
        let track = session.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("MMC sound fixture"));
        let clip = session.new_clip_id();
        let instrument = session.track_mut(track).unwrap();
        instrument.instrument = Some(Insert::new("subtractive_synth"));
        let sequence = Sequence {
            notes: vec![Note { pitch: 59, velocity: 114, release_velocity: 60, muted: false, channel: 0, start: 0, length: 1920 }],
            ..Sequence::default()
        };
        instrument.playlist_mut().unwrap().clips.push(Clip::midi(clip, "Generated tone", 0, 48_000, sequence));
        let engine = crate::Engine::new(session);
        let (player, mut callback) = crate::Player::callback_fixture(engine.session_arc());
        let mut app = SoundApp::new(engine, Some(player), crate::Services::default());
        let inputs = MidiInputs::with_port_names(Vec::new(), vec!["Fixture deck".into(), "Second fixture deck".into()]);
        let feed = inputs.feed().clone();
        let chosen = feed.ports().assign("Fixture deck");
        let other = feed.ports().assign("Second fixture deck");
        app.midi_inputs = Some(inputs);
        app.attach_midi(app.player.as_ref().unwrap());
        let mut audio = vec![0.0; 1024];
        let send = |app: &mut SoundApp, port, id, command| {
            feed.receive(port, &[0xF0, 0x7F, id, 0x06, command, 0xF7]);
            app.receive_midi_machine_control();
            app.handle_transport(0.0);
        };

        send(&mut app, chosen, 23, 0x02);
        assert!(!app.is_playing(), "an unconfigured transport ignores the controller");
        app.run("setup.midi_machine_control", json!({"source": "Fixture deck", "device_id": 23})).unwrap();
        send(&mut app, other, 23, 0x02);
        send(&mut app, chosen, 24, 0x02);
        assert!(!app.is_playing());
        send(&mut app, chosen, 23, 0x02);
        callback(&mut audio);
        callback(&mut audio);
        assert!(app.is_playing());
        assert!(audio.iter().any(|sample| sample.abs() > 0.003));

        send(&mut app, chosen, 24, 0x01);
        send(&mut app, other, 23, 0x01);
        callback(&mut audio);
        assert!(app.is_playing());
        assert!(audio.iter().any(|sample| sample.abs() > 0.003));
        send(&mut app, chosen, 23, 0x01);
        callback(&mut audio);
        assert!(!app.is_playing());
        assert!(audio.iter().all(|sample| sample.abs() < 0.003));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_desktop_midi_take_waits_and_places_the_triggering_note_on_the_insertion() {
        use soundcraft_engine::{Engine, io::MidiPass};
        use soundcraft_model::{ChannelFormat, ClipContent, Session, TrackKind};
        use soundcraft_playback::{Player, midi::MidiInputs};

        let mut session = Session::default();
        let start = session.sample_rate.samples(1.0);
        session.edit.selection = Range::point(start);
        let track = session.add_track(TrackKind::Midi, ChannelFormat::Stereo, None);
        session.track_mut(track).unwrap().mixer.record_arm = true;
        let engine = Engine::new(session);
        let (player, mut callback) = Player::callback_fixture(engine.session_arc());
        let mut app = SoundApp::new(engine, Some(player), crate::Services::default());
        // Original fixture: one virtual port with a note and release authored for this test.
        let inputs = MidiInputs::with_port_names(Vec::new(), vec!["Fixture keys".into()]);
        let feed = std::sync::Arc::clone(inputs.feed());
        let port = feed.ports().assign("Fixture keys");
        app.midi_inputs = Some(inputs);
        app.attach_midi(app.player.as_ref().unwrap());
        app.run("options.midi_wait_for_note", json!({"value": true})).unwrap();
        app.run("transport.record", json!({})).unwrap();
        app.handle_transport(0.0);
        let mut output = vec![0.0; 2048];
        for _ in 0..8 {
            callback(&mut output);
        }
        app.handle_transport(0.0);
        assert!(app.waiting_for_midi_note);
        assert!(!app.is_playing());
        assert_eq!(app.position(), start);
        assert!(app.engine.session().track(track).unwrap().playlist().unwrap().clips.is_empty());

        feed.receive(port, &[0x90, 68, 106]);
        callback(&mut output);
        app.handle_transport(0.0);
        assert!(app.is_playing());
        assert!(!app.waiting_for_midi_note);
        feed.receive(port, &[0x80, 68, 0]);
        callback(&mut output);
        let pass = app.end_midi_pass().unwrap();
        let player = app.player.as_ref().unwrap();
        player.stop();
        player.end_recording(pass);
        callback(&mut output);
        let stopped = app.midi_pass_stopped_at(Some(pass)).unwrap();
        let (clips, problem) = app.finish_midi_take(Range::new(start, stopped), false, true, MidiPass::Linear);
        assert_eq!((clips, problem), (1, None));
        let clip = &app.engine.session().track(track).unwrap().playlist().unwrap().clips[0];
        let ClipContent::Midi { sequence } = &clip.content else { panic!("expected a MIDI take") };
        assert_eq!(clip.start, start);
        assert_eq!((sequence.notes[0].pitch, sequence.notes[0].start), (68, 0));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_desktop_midi_take_overdubs_or_replaces_the_original_note_using_the_transport_mode() {
        use soundcraft_engine::Engine;
        use soundcraft_midi::{Note, Sequence};
        use soundcraft_model::{ChannelFormat, Clip, ClipContent, Session, TrackKind};
        use soundcraft_playback::{Player, midi::MidiInputs};

        for (merge, expected) in [(true, vec![57, 72]), (false, vec![72])] {
            let mut session = Session::default();
            let start = session.sample_rate.samples(1.0);
            let end = session.sample_rate.samples(2.0);
            session.edit.selection = Range::new(start, end);
            let track = session.add_track(TrackKind::Midi, ChannelFormat::Stereo, None);
            let id = session.new_clip_id();
            let instrument = session.track_mut(track).unwrap();
            instrument.mixer.record_arm = true;
            // Original MIDI fixture with an existing note at the start of the record range.
            let sequence = Sequence {
                notes: vec![Note { pitch: 57, velocity: 99, release_velocity: 64, muted: false, channel: 0, start: 0, length: 120 }],
                ..Sequence::default()
            };
            instrument.playlist_mut().unwrap().clips.push(Clip::midi(id, "Fixture note", start, end - start, sequence));
            let engine = Engine::new(session);
            let (player, mut callback) = Player::callback_fixture(engine.session_arc());
            let mut app = SoundApp::new(engine, Some(player), crate::Services::default());
            let inputs = MidiInputs::with_port_names(Vec::new(), vec!["Fixture keys".into()]);
            let feed = std::sync::Arc::clone(inputs.feed());
            let port = feed.ports().assign("Fixture keys");
            app.midi_inputs = Some(inputs);
            app.attach_midi(app.player.as_ref().unwrap());

            app.run("options.midi_merge", json!({"value": merge})).unwrap();
            app.run("transport.record", json!({})).unwrap();
            app.handle_transport(0.0);
            let mut output = vec![0.0; 2048];
            callback(&mut output);
            feed.receive(port, &[0x90, 72, 100]);
            callback(&mut output);
            feed.receive(port, &[0x80, 72, 0]);
            callback(&mut output);
            finish_fixture_midi_recording(&mut app, &feed, callback, output);
            let track = app.engine.session().track(track).unwrap();
            let pitches: Vec<_> = track
                .clips()
                .iter()
                .filter_map(|clip| match &clip.content {
                    ClipContent::Midi { sequence } => Some(sequence.notes.iter().map(|n| n.pitch)),
                    _ => None,
                })
                .flatten()
                .collect();
            assert_eq!(pitches, expected);
        }
    }

    #[test]
    fn the_fallback_take_folder_is_made_once_under_the_temporary_folder() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        let a = app.fallback_take_dir().unwrap();
        assert_eq!(a.parent(), Some(std::env::temp_dir().as_path()));
        assert!(a.is_dir());
        assert_eq!(app.fallback_take_dir().unwrap(), a, "the same folder for the rest of the run");
        let _ = std::fs::remove_dir_all(&a);
    }

    #[test]
    fn automation_record_preference_gates_generated_record_passes_but_not_playback() {
        use soundcraft_model::{AutoParam, AutomationMode, ChannelFormat, Session, TrackKind};
        for enabled in [false, true] {
            let mut s = Session::default();
            let t = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Record lane"));
            let track = s.track_mut(t).unwrap();
            track.mixer.automation_mode = AutomationMode::Touch;
            let volume = track.lane_mut(&AutoParam::Volume);
            volume.set_point(2500, -24.0);
            volume.set_point(9000, -18.0);
            let old = volume.clone();
            let mut app = SoundApp::new(soundcraft_engine::Engine::new(s), None, crate::Services::default());
            app.run("ui.set", json!({"enable_automation_in_record": enabled})).unwrap();
            let move_fader = |app: &mut SoundApp, db: f32| {
                let start_db = app.engine.session().track(t).unwrap().mixer.volume_db;
                app.pointer_down = true;
                app.gesture = Some(Gesture::Fader { track: t, start_db });
                app.engine.execute_merged("mix.volume", &json!({"track": t.0, "db": db}), "fader").unwrap();
                app.handle_transport(0.04);
                app.write_automation();
                app.engine.transport.position
            };
            let dir = app.fallback_take_dir().unwrap();
            let path = dir.join("Generated input.wav");
            let rate = app.engine.session().sample_rate.hz();
            let audio = craft_audio::AudioBuffer { sample_rate: rate, channels: vec![vec![0.125; rate as usize / 4]] };
            let opts = craft_audio::EncodeOptions::new(craft_audio::EncodeFormat::Wav);
            std::fs::write(&path, craft_audio::encode(&audio, &opts).unwrap()).unwrap();
            let from = 1000;
            // Simulated input has already armed successfully, as in the headless punch tests.
            app.record_start = from;
            app.take_plan = Some(soundcraft_engine::io::Recording {
                start: from,
                pass: None,
                punch: None,
                rate,
                takes: vec![soundcraft_engine::io::Take { track: t, path, channels: 1, split_mono: false }],
                regions: Vec::new(),
            });
            app.engine.transport.recording = true;
            app.start_play(from, None, None);
            let first = move_fader(&mut app, -8.0);
            let second = move_fader(&mut app, -4.0);
            assert!(app.engine.transport.recording);
            // Stop with the pointer still held. The disabled take must not write a final point.
            app.run("transport.stop", json!({})).unwrap();
            app.handle_transport(0.0);
            let tr = app.engine.session().track(t).unwrap();
            assert_eq!(tr.clips().len(), 1);
            assert_eq!(tr.clips()[0].start, from);
            let recorded = tr.lane(&AutoParam::Volume).unwrap();
            if enabled {
                assert!(recorded.points.iter().any(|p| p.at == first && p.value == -8.0));
                assert!(recorded.points.iter().any(|p| p.at == second && p.value == -4.0));
            } else {
                assert_eq!(recorded, &old);
            }

            app.gesture = None;
            app.pointer_down = false;
            app.start_play(12_000, None, None);
            let playback = move_fader(&mut app, -2.0);
            let played = app.engine.session().track(t).unwrap().lane(&AutoParam::Volume).unwrap();
            assert!(played.points.iter().any(|p| p.at == playback && p.value == -2.0));
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    /// Punching out (Record pressed again mid-take) ends the take and leaves the transport
    /// running, like QuickPunch: the punch clears, the take is placed inside the punch range,
    /// and playback continues from where it was.
    #[test]
    fn quick_punch_records_two_regions_on_one_continuous_take() {
        let mut app = crate::SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        let (player, _) = crate::Player::callback_fixture(app.engine.session_arc());
        app.player = Some(player);
        app.engine.session_mut().edit.set_flag("options.quick_punch", true);
        app.engine.transport.playing = true;
        app.engine.transport.recording = true;
        app.engine.transport.position = 1_000;
        app.toggle_recording();
        assert_eq!(app.quick_punch_start, Some(1_000));
        app.engine.transport.position = 1_400;
        app.toggle_recording();
        assert_eq!(app.quick_punch_start, None);
        assert_eq!(app.quick_punch_spans, [Range::new(1_000, 1_400)]);
        app.engine.transport.position = 2_000;
        app.toggle_recording();
        app.engine.transport.position = 2_600;
        app.toggle_recording();
        assert_eq!(app.quick_punch_spans, [Range::new(1_000, 1_400), Range::new(2_000, 2_600)]);
    }

    #[test]
    fn punching_out_while_playing_keeps_the_transport_running() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        app.run("track.new", json!({"count": 1, "format": "mono"})).unwrap();
        let track = app.engine.session().tracks[0].id;
        // A take already recorded over the punch range, so the punch-out has something to place.
        let take = std::env::temp_dir().join(format!("soundcraft-punch-out-take-{}.wav", std::process::id()));
        let opts = craft_audio::EncodeOptions::new(craft_audio::EncodeFormat::Wav);
        std::fs::write(
            &take,
            craft_audio::encode(&craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.0; 96_000]] }, &opts).unwrap(),
        )
        .unwrap();
        app.record_start = 0;
        app.punch = Some(Range { start: 48_000, end: 96_000 });
        app.take_plan = Some(soundcraft_engine::io::Recording {
            start: 0,
            pass: None,
            punch: app.punch,
            rate: 48_000,
            takes: vec![soundcraft_engine::io::Take { track, path: take.clone(), channels: 1, split_mono: false }],
            regions: Vec::new(),
        });
        // Punch out two seconds in: the playhead must keep its place, not restart from the top.
        app.start_play(96_000, None, None);
        app.engine.transport.recording = true;
        app.engine.transport_requests.push(TransportRequest::Record);
        app.handle_transport(1.0 / 60.0);
        assert!(!app.engine.transport.recording, "the take ends");
        assert!(app.punch.is_none(), "the punch clears");
        assert!(app.is_playing(), "playback continues after the punch-out");
        assert!(app.engine.transport.position >= 96_000, "the playhead keeps its place instead of restarting");
        let clips = app.engine.session().track(track).unwrap().clips().to_vec();
        assert_eq!(clips.len(), 1, "the take is placed");
        assert_eq!(clips[0].start, 48_000, "the take is trimmed to the punch");
        assert_eq!(clips[0].end(), 96_000, "the take covers the punch");
        let _ = std::fs::remove_file(&take);
    }

    /// A Record press while recording but not playing (a player that died mid-take, say)
    /// still stops everything, from where it was.
    #[test]
    fn a_record_press_while_recording_but_stopped_still_stops() {
        let mut app = SoundApp::new(soundcraft_engine::Engine::default(), None, crate::Services::default());
        app.start_play(96_000, None, None);
        app.engine.transport.playing = false;
        app.engine.transport.recording = true;
        app.engine.transport_requests.push(TransportRequest::Record);
        app.handle_transport(1.0 / 60.0);
        assert!(!app.engine.transport.recording);
        assert!(!app.is_playing());
        assert_eq!(app.engine.transport.position, 96_000, "the playhead stays where it stopped");
    }
    fn recording_fixture(name: &str, start: Samples) -> (SoundApp, PathBuf, TrackId, impl FnMut(&mut [f32]), impl FnMut(&[f32])) {
        let root = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), name).unwrap();
        let mut app = SoundApp::new(crate::Engine::default(), None, crate::Services::default());
        app.run("session.new", json!({"name": name, "location": root})).unwrap();
        app.handle_transport(0.0);
        let track = TrackId(app.run("track.new", json!({"name": "Take", "format": "mono"})).unwrap()["tracks"][0].as_u64().unwrap());
        app.run("track.input", json!({"track": track, "input": "In 1"})).unwrap();
        app.run("mix.record_arm", json!({"track": track, "value": true})).unwrap();
        app.run("edit.select", json!({"start": start})).unwrap();
        let (player, output) = crate::Player::callback_fixture(app.engine.session_arc());
        let (recorder, input) = soundcraft_playback::record::Recorder::callback_fixture(48_000, 1);
        app.player = Some(player);
        app.recorder = Some(recorder);
        (app, root, track, output, input)
    }

    #[test]
    fn two_bar_count_in_clicks_first_and_keeps_the_count_out_of_the_take() {
        let start = 480_000;
        let (mut app, root, track, mut output, mut input) = recording_fixture("SoundCraft-CountIn", start);
        let undo = app.engine.undo_history().len();
        app.run("options.click", json!({"value": false})).unwrap();
        app.engine.session_mut().edit.set_flag("click.only_during_record", true);
        app.run("setup.click_countoff", json!({"countoff": true, "countoff_bars": 2})).unwrap();
        app.run("transport.record", json!({})).unwrap();
        app.handle_transport(0.0);
        assert!(!app.engine.transport.recording, "the take waits for the count");
        assert!(app.is_playing(), "the count-in rolls");
        assert_eq!(app.position(), start - 2 * 96_000);
        assert!(app.engine.session().edit.click, "the count is audible");
        assert_eq!(app.take_plan.as_ref().unwrap().start, start);
        let mut peak = 0.0f32;
        let mut blocks = 0;
        while !app.engine.transport.recording && blocks < 400 {
            let mut out = [0.0; 1024];
            output(&mut out);
            peak = peak.max(out.iter().fold(0.0f32, |p, s| p.max(s.abs())));
            app.handle_transport(0.0);
            blocks += 1;
        }
        assert!(app.engine.transport.recording, "the take starts at the count boundary");
        assert!(peak > 0.01, "the count-in plays click");
        assert!(!app.engine.session().edit.click, "the click returns to its prior state");
        assert!(app.engine.session().edit.flag("click.only_during_record"), "the click limit is restored too");
        input(&vec![0.3; 4_800]);
        for _ in 0..8 {
            let mut out = [0.0; 1024];
            output(&mut out);
            app.handle_transport(0.0);
        }
        app.run("transport.stop", json!({})).unwrap();
        app.handle_transport(0.0);
        let clips = app.engine.session().track(track).unwrap().clips().to_vec();
        assert_eq!(clips.len(), 1);
        assert_eq!(clips[0].start, start, "the count-in is outside the captured clip");
        assert_eq!(app.engine.undo_history().len(), undo + 1);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn preparing_a_recording_parks_the_takes_until_record_starts_the_pass() {
        let start = 96_000;
        let (mut app, root, track, mut output, mut input) = recording_fixture("SoundCraft-Prepare", start);
        let undo = app.engine.undo_history().len();
        app.run("transport.prepare_record", json!({})).unwrap();
        app.handle_transport(0.0);
        assert!(!app.is_playing(), "preparation leaves the playhead stopped");
        assert!(!app.engine.transport.recording);
        assert!(app.engine.session().edit.flag("transport.prepared"));
        let plan = app.take_plan.as_ref().unwrap();
        assert_eq!(plan.start, start);
        assert!(!plan.takes.is_empty(), "the armed audio path is ready");
        assert!(app.engine.session().track(track).unwrap().clips().is_empty(), "nothing is committed");
        assert_eq!(app.engine.undo_history().len(), undo);

        app.run("transport.record", json!({})).unwrap();
        app.handle_transport(0.0);
        assert!(app.is_playing() && app.engine.transport.recording, "the prepared pass starts");
        input(&vec![0.25; 4_800]);
        for _ in 0..8 {
            let mut out = [0.0; 1024];
            output(&mut out);
            app.handle_transport(0.0);
        }
        app.run("transport.stop", json!({})).unwrap();
        app.handle_transport(0.0);
        assert_eq!(app.engine.session().track(track).unwrap().clips().len(), 1);
        assert_eq!(app.engine.undo_history().len(), undo + 1);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn canceling_a_take_leaves_the_edit_and_undo_history_untouched() {
        let start = 96_000;
        let (mut app, root, track, mut output, mut input) = recording_fixture("SoundCraft-Cancel", start);
        let undo = app.engine.undo_history().len();
        app.run("transport.record", json!({})).unwrap();
        app.handle_transport(0.0);
        assert!(app.engine.transport.recording);
        input(&vec![0.4; 4_800]);
        for _ in 0..4 {
            let mut out = [0.0; 1024];
            output(&mut out);
            app.handle_transport(0.0);
        }
        assert!(app.take_plan.is_some());
        app.run("transport.cancel_record", json!({})).unwrap();
        app.handle_transport(0.0);
        assert!(!app.engine.transport.recording);
        assert!(app.take_plan.is_none());
        assert!(app.engine.session().track(track).unwrap().clips().is_empty(), "no take is placed");
        assert_eq!(app.engine.undo_history().len(), undo, "cancel adds no undo step");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn independent_roll_enables_change_only_the_active_side_of_the_punch() {
        let selection = Range::new(48_000, 96_000);
        let app_with_rolls = |pre_on: bool, post_on: bool| {
            let mut engine = crate::Engine::default();
            {
                let edit = &mut engine.session_mut().edit;
                edit.selection = selection;
                edit.pre_roll = 1_000;
                edit.post_roll = 2_000;
                edit.pre_post_roll = true;
            }
            if !pre_on {
                engine.execute("options.pre_roll_enabled", &json!({"value": false})).unwrap();
            }
            if !post_on {
                engine.execute("options.post_roll_enabled", &json!({"value": false})).unwrap();
            }
            let mut app = SoundApp::new(engine, None, crate::Services::default());
            app.begin_recording(Vec::new(), false, RecordStart::Local);
            let sim = app.sim.as_ref().unwrap();
            assert_eq!(app.punch, Some(selection), "the punch range never moves");
            (sim.0, sim.1)
        };
        assert_eq!(app_with_rolls(true, true), (47_000, Some(98_000)));
        assert_eq!(app_with_rolls(true, false), (47_000, Some(96_000)), "only the post-roll is off");
        assert_eq!(app_with_rolls(false, true), (48_000, Some(98_000)), "only the pre-roll is off");
        assert_eq!(app_with_rolls(false, false), (48_000, Some(96_000)));
    }
    #[test]
    fn retrospective_capture_places_recent_live_notes_with_performance_timing() {
        use soundcraft_model::{ChannelFormat, Session, TrackKind};
        use soundcraft_playback::midi::MidiInputs;

        let mut session = Session::default();
        let track = session.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Retro keys"));
        session.edit.selection = Range::new(48_000, 48_000);
        let expected_second = session.tempo.samples_to_ticks(24_000, session.sample_rate);
        let engine = crate::Engine::new(session);
        let mut app = SoundApp::new(engine, None, crate::Services::default());
        let inputs = MidiInputs::with_port_names(Vec::new(), vec!["Fixture keys".into()]);
        let feed = std::sync::Arc::clone(inputs.feed());
        feed.set_clock(1_000_000);
        feed.receive(0, &[0x90, 60, 100]);
        feed.set_clock(1_250_000);
        feed.receive(0, &[0x80, 60, 0]);
        feed.set_clock(1_500_000);
        feed.receive(0, &[0x90, 64, 90]);
        feed.set_clock(2_000_000);
        feed.receive(0, &[0x80, 64, 0]);
        app.midi_inputs = Some(inputs);

        let report = app.run("event.retrospective_record", json!({"track": track})).unwrap();
        assert_eq!(report["recorded"], 2);
        let s = app.engine.session();
        let clip = s.track(track).unwrap().clips().first().unwrap();
        let soundcraft_model::ClipContent::Midi { sequence } = &clip.content else { panic!("expected a MIDI clip") };
        assert_eq!(sequence.notes.len(), 2);
        assert_eq!(sequence.notes[0].pitch, 60);
        assert_eq!(sequence.notes[0].start, 0, "the first note keeps its earlier position");
        assert_eq!(sequence.notes[1].pitch, 64);
        assert_eq!(sequence.notes[1].start, expected_second, "the second note starts two beats after the first");
    }

    #[test]
    fn shuttle_renders_only_the_first_two_selected_tracks_forward_and_backward() {
        use craft_audio::AudioBuffer;
        use soundcraft_model::{ChannelFormat, Clip, Session, SourceAudio, SourceId, TrackKind};
        use std::sync::Arc;

        fn add(session: &mut Session, value: f32) -> TrackId {
            let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Shuttle"));
            let source = (900..).map(SourceId).find(|id| session.pool.get(*id).is_none()).unwrap();
            session.pool.insert(source, Arc::new(SourceAudio::new(AudioBuffer { sample_rate: 48_000, channels: vec![vec![value; 4_800]] })));
            let clip = Clip::audio(session.new_clip_id(), "Shuttle", source, 0, 0, 4_800);
            session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
            track
        }

        let mut session = Session::default();
        let tracks = [add(&mut session, 0.1), add(&mut session, 0.2), add(&mut session, 0.4)];
        let range = Range::new(0, 4_800);
        let two = SoundApp::shuttle_selection_frames(&session, &tracks[..2], range, true, 1.0);
        let three = SoundApp::shuttle_selection_frames(&session, &tracks, range, true, 1.0);
        assert_eq!(three, two, "the third selected track never enters the audition mix");
        assert!(two.iter().any(|frame| frame[0].abs() > 0.01), "the first two tracks sound");

        let reverse = SoundApp::shuttle_selection_frames(&session, &tracks, range, false, 1.0);
        let mut expected = two.clone();
        expected.reverse();
        assert_eq!(reverse, expected, "backward shuttle plays the selected span in reverse");
        let fast = SoundApp::shuttle_selection_frames(&session, &tracks, range, true, 2.0);
        assert!((fast.len() as f32 - two.len() as f32 / 2.0).abs() <= 2.0, "2x shuttle shortens the audition");
        assert_eq!(session.edit.selected_tracks.len(), 0, "rendering the audition never changes the selection");
    }

    #[test]
    fn the_shuttle_command_auditions_without_editing_the_selection() {
        use craft_audio::AudioBuffer;
        use soundcraft_model::{ChannelFormat, Clip, Session, SourceAudio, SourceId, TrackKind};
        use std::sync::Arc;

        let mut session = Session::default();
        let mut tracks = Vec::new();
        for value in [0.1, 0.2, 0.4] {
            let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Shuttle"));
            let source = SourceId(900 + tracks.len() as u64);
            session.pool.insert(source, Arc::new(SourceAudio::new(AudioBuffer { sample_rate: 48_000, channels: vec![vec![value; 4_800]] })));
            let clip = Clip::audio(session.new_clip_id(), "Shuttle", source, 0, 0, 4_800);
            session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
            tracks.push(track);
        }
        session.edit.selected_tracks = tracks.clone();
        session.edit.selection = Range::new(0, 4_800);
        let engine = crate::Engine::new(session);
        let mut app = SoundApp::new(engine, None, crate::Services::default());
        let (player, _) = crate::Player::callback_fixture(app.engine.session_arc());
        app.player = Some(player);
        let report = app.shuttle_first_two(false, 2.0).unwrap();
        assert_eq!(report["tracks"], json!([tracks[0].0, tracks[1].0]));
        assert_eq!(report["forward"], false);
        assert!(app.player.as_ref().unwrap().file_preview_active(), "the audition is playing");
        assert_eq!(app.engine.session().edit.selected_tracks, tracks, "stopping or starting the audition keeps the selection");
        app.shuttle_first_two(true, 0.5).unwrap();
        app.stop_play();
        assert_eq!(app.engine.session().edit.selected_tracks, tracks);

        use egui::{Event, Key, Modifiers};
        use egui_kittest::Harness;
        let mut h = Harness::builder().with_context_setup(crate::framework::install_headless).with_size(egui::vec2(1024.0, 768.0)).build_ui_state(
            |ui, app: &mut SoundApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
        h.run_steps(3);
        let key_event = |key, pressed, modifiers| Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers };
        for (chosen, speed) in [(Key::Num6, "0.5x"), (Key::Num7, "1x"), (Key::Num8, "2x")] {
            let modifiers = Modifiers { command: true, alt: true, ..Modifiers::NONE };
            h.event(key_event(chosen, true, modifiers));
            h.event(key_event(chosen, false, modifiers));
            h.run_steps(2);
            assert!(h.state().ui.status.ends_with(speed), "the keyboard shortcut chose {speed}: {}", h.state().ui.status);
        }
        let modifiers = Modifiers { command: true, alt: true, shift: true, ..Modifiers::NONE };
        h.event(key_event(Key::Num6, true, modifiers));
        h.event(key_event(Key::Num6, false, modifiers));
        h.run_steps(2);
        assert!(h.state().ui.status.ends_with("0.5x"), "a shifted shortcut shuttles backward at the chosen speed");
    }
}
