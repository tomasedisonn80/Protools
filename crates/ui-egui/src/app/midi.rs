//! MIDI input devices: opening them, following hotplug, and turning what is played during a
//! record pass into MIDI clips.

use super::{Range, Samples, SoundApp, json};
use soundcraft_engine::io::{MidiPass, MidiTakeEvent};
use soundcraft_model::MidiInput;
use soundcraft_playback::midi::MidiInputs;

const ACTIVITY_PULSE_SECONDS: f64 = 0.25;

#[derive(Default)]
pub(crate) struct SurfaceFeedback {
    ports: std::collections::HashMap<String, Result<soundcraft_playback::SurfaceOutput, String>>,
    last: std::collections::HashMap<(String, u8, u8), (soundcraft_model::TrackId, u8)>,
}

fn feedback_value(session: &soundcraft_model::Session, track: soundcraft_model::TrackId, mapping: &str) -> Option<u8> {
    let track = session.track(track)?;
    let position = if mapping == "pan" {
        (track.mixer.pan.first().copied().unwrap_or(0.0).clamp(-1.0, 1.0) + 1.0) * 0.5
    } else {
        soundcraft_model::fader_db_to_pos(track.mixer.volume_db)
    };
    Some((position * 127.0).round() as u8)
}

#[derive(Default)]
pub(crate) struct MidiActivity {
    input: ActivityPulse,
    playback: ActivityPulse,
}

#[derive(Default)]
struct ActivityPulse {
    count: u32,
    until: f64,
}

impl ActivityPulse {
    fn update(&mut self, count: u32, now: f64, enabled: bool) {
        if !enabled || (count == 0 && count != self.count) {
            self.until = 0.0;
        } else if count != self.count {
            self.until = now + ACTIVITY_PULSE_SECONDS;
        }
        self.count = count;
    }
}

impl SoundApp {
    pub(crate) fn midi_activity_indicators(&self) -> Option<[bool; 2]> {
        self.engine
            .session()
            .edit
            .flag("view.midi_input_display")
            .then_some([self.midi_activity.input.until > self.uptime, self.midi_activity.playback.until > self.uptime])
    }

    pub(crate) fn service_midi_activity(&mut self, ctx: &egui::Context) {
        let enabled = self.engine.session().edit.flag("view.midi_input_display");
        let input = self.midi_inputs.as_ref().map_or(0, |inputs| inputs.feed().activity().0);
        let playback = self.player.as_ref().map_or(0, soundcraft_playback::Player::clip_midi_blocks);
        self.midi_activity.input.update(input, self.uptime, enabled);
        self.midi_activity.playback.update(playback, self.uptime, enabled);
        if enabled && (self.midi_inputs.is_some() || self.player.is_some()) {
            ctx.request_repaint_after_secs(0.06);
        }
    }

    /// Keys routed to an armed or monitored MIDI track, even if MIDI Thru is off.
    pub(crate) fn toolbar_midi_pitches(&self) -> Option<u128> {
        let feed = self.midi_inputs.as_ref()?.feed();
        if feed.connected() == 0 {
            return None;
        }
        let session = self.engine.session();
        let selected = soundcraft_mix::midi_thru_target(session);
        let routes = session
            .tracks
            .iter()
            .filter(|track| track.kind.is_midi() && soundcraft_mix::midi_thru_for(track, selected))
            .map(|track| MidiInput::of(&track.mixer.input));
        routes.clone().next()?;
        Some(feed.held_pitches_where(|device, channel| routes.clone().any(|input| input.accepts(device, channel))))
    }

    /// Whether a MIDI input port is open.
    pub(crate) fn midi_connected(&self) -> bool {
        self.midi_inputs.as_ref().is_some_and(|m| m.feed().connected() > 0)
    }

    /// Hand the MIDI inputs to a (new) audio engine.
    pub(crate) fn attach_midi(&self, player: &soundcraft_playback::Player) {
        if let Some(m) = &self.midi_inputs {
            // A pass the old engine never confirmed is not this one's to answer: it starts idle.
            m.feed().forgive_passes();
            player.set_midi(std::sync::Arc::clone(m.feed()));
        }
    }

    /// Whether the audio engine still owes the confirmation of an earlier record pass
    /// ([`Self::await_midi_capture`] gave up on it): a pass that records MIDI waits for it
    /// (`MidiFeed::pass_owed` says why).
    pub(crate) fn midi_pass_pending(&self) -> bool {
        self.midi_inputs.as_ref().is_some_and(|m| m.feed().pass_owed())
    }

    /// A record pass starts: whatever was played before is not part of it.
    pub(crate) fn begin_midi_take(&mut self, wait_for_note: bool) {
        if let Some(m) = &self.midi_inputs {
            m.feed().take_recorded(&mut self.midi_take);
            m.feed().take_recorded_lost();
        }
        self.midi_take.clear();
        self.midi.recorded_pitches.clear();
        self.midi_take_lost = 0;
        self.midi_take_inputs = soundcraft_engine::io::midi_record_inputs(&self.engine);
        // From here on what is played belongs to the pass (punching in while playing: also what
        // the audio engine takes in before it hears of the pass).
        if !wait_for_note && let Some(m) = &self.midi_inputs {
            m.feed().begin_pass();
        }
    }

    /// A record pass is about to be stopped: its number on the MIDI feed, when there is MIDI to
    /// wait for. The audio engine is told to stop recording with it
    /// (`Player::end_recording`) and answers for that pass alone ([`Self::await_midi_capture`]).
    ///
    /// That is decided by what the pass set out to record, not by the devices connected now: a
    /// pass whose last device was unplugged before Stop still has its notes on the way to the
    /// take, and the engine still has to say it is done with it before another pass starts.
    pub(crate) fn end_midi_pass(&self) -> Option<u64> {
        let feed = self.midi_inputs.as_ref()?.feed();
        midi_pass_waits(self.player.is_some(), self.midi_take_inputs.len()).then(|| feed.end_pass())
    }

    /// After the audio engine was told to stop recording: wait until it has written down the MIDI
    /// played up to the stop of `pass`, so that a note pressed just before Stop is in the clip.
    /// That takes one audio callback (milliseconds). An audio device that has stopped calling
    /// back never answers; the wait gives up after a tenth of a second and the take is built
    /// from what is there. False when it gave up: the take may lack its last notes. The answer
    /// to an earlier pass that comes in late does not count for this one.
    pub(crate) fn await_midi_capture(&self, pass: Option<u64>) -> bool {
        let (Some(pass), Some(m)) = (pass, &self.midi_inputs) else { return true };
        #[cfg(not(target_arch = "wasm32"))]
        {
            let start = std::time::Instant::now();
            while !m.feed().captured(pass) && start.elapsed() < std::time::Duration::from_millis(100) {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            m.feed().captured(pass)
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (pass, m);
            true
        }
    }

    /// Where the audio engine's playhead stood when it confirmed the end of `pass`
    /// ([`Self::await_midi_capture`]): the stop position that goes with the take it wrote.
    /// `None` when it did not confirm, or there was no MIDI to wait for.
    pub(crate) fn midi_pass_stopped_at(&self, pass: Option<u64>) -> Option<Samples> {
        self.midi_inputs.as_ref()?.feed().stopped_at(pass?)
    }

    /// Turn the MIDI played during the pass into clips on the MIDI and instrument tracks that
    /// were record-enabled when it started, and on those only: the same tracks the end of the
    /// pass waited for ([`Self::end_midi_pass`]). `with_audio`: audio takes of this pass already
    /// made its undo step. `confirmed`: the audio engine said it had written down everything
    /// played up to the stop ([`Self::await_midi_capture`]). `pass`: whether it was a loop pass,
    /// and where that stopped inside the loop; keys still down end there. Returns how many
    /// clips, and what to tell the user when the take is not complete.
    pub(crate) fn finish_midi_take(&mut self, range: Range, with_audio: bool, confirmed: bool, pass: MidiPass) -> (usize, Option<String>) {
        self.midi.recorded_pitches.clear();
        let Some(m) = &self.midi_inputs else { return (0, None) };
        let feed = m.feed();
        feed.take_recorded(&mut self.midi_take);
        // Events the audio thread could not hand over (this thread fell behind).
        let uncollected = self.midi_take_lost.saturating_add(u64::from(feed.take_recorded_lost()));
        self.midi_take_lost = 0;
        let events: Vec<MidiTakeEvent> = self
            .midi_take
            .drain(..)
            .map(|e| MidiTakeEvent {
                at: e.at,
                device: e.port,
                status: if e.is_lost() {
                    MidiTakeEvent::LOST
                } else if e.is_wrap() {
                    MidiTakeEvent::WRAP
                } else {
                    e.status
                },
                data1: e.data1,
                data2: e.data2,
            })
            .collect();
        let devices: Vec<String> = (0..soundcraft_mix::MAX_MIDI_PORTS)
            .map(|i| u8::try_from(i).ok().and_then(|i| feed.ports().name(i)).unwrap_or_default().to_string())
            .collect();
        let pass = pass_with_known_stop(pass, uncollected);
        let inputs = std::mem::take(&mut self.midi_take_inputs);
        let take = soundcraft_engine::io::add_midi_recording_from(&mut self.engine, range, pass, &events, &devices, &inputs, with_audio);
        (take.clips.len(), midi_take_problem(take.gaps, uncollected, confirmed))
    }

    /// Translate MIDI Machine Control from the selected port and device ID into regular
    /// transport requests before the desktop consumes them.
    pub(crate) fn receive_midi_machine_control(&mut self) {
        use soundcraft_playback::midi::MachineCommand;

        let Some(inputs) = &self.midi_inputs else { return };
        let messages = inputs.feed().take_machine_control();
        if messages.is_empty() {
            return;
        }
        let (source, device_id) = soundcraft_engine::cmd::midi_machine_control(self.engine.session());
        let Some(source) = source.filter(|name| inputs.ports().iter().any(|port| port.open && port.name == *name)) else { return };
        let source = inputs.feed().ports().assign(source);
        let mut playing = self.is_playing();
        for message in messages {
            if source == u8::MAX || message.port != source || message.device != device_id {
                continue;
            }
            let request = match message.command {
                MachineCommand::Play if playing => continue,
                MachineCommand::Play => {
                    playing = true;
                    soundcraft_engine::TransportRequest::Play
                }
                MachineCommand::Stop => {
                    playing = false;
                    soundcraft_engine::TransportRequest::Stop
                }
            };
            self.engine.transport_requests.push(request);
        }
    }

    pub(crate) fn midi_surface_source(&self) -> Option<(&str, u8)> {
        let inputs = self.midi_inputs.as_ref()?;
        let (source, channel) = soundcraft_engine::cmd::midi_surface(self.engine.session());
        let source = source.filter(|name| inputs.ports().iter().any(|port| port.open && port.name == *name))?;
        Some((source, channel))
    }

    pub(crate) fn receive_midi_surface(&mut self) {
        use soundcraft_playback::midi::SurfaceAction;

        let Some(inputs) = &self.midi_inputs else { return };
        let surfaces = soundcraft_engine::cmd::midi_surfaces(self.engine.session());
        let routes: Vec<(u8, u8)> = surfaces
            .iter()
            .filter_map(|surface| {
                let port = inputs.feed().ports().assign(&surface.source);
                (port != u8::MAX && (1..=16).contains(&surface.channel)).then_some((port, surface.channel.saturating_sub(1)))
            })
            .collect();
        let mut events = Vec::new();
        for event in inputs.feed().take_surface_events(&routes) {
            if let Some(name) = inputs.feed().ports().name(event.port) {
                events.push((name.to_owned(), event));
            }
        }
        for (name, event) in events {
            let Some(surface) = surfaces.iter().find(|surface| surface.source == name && surface.channel.saturating_sub(1) == event.channel) else {
                continue;
            };
            match event.action {
                SurfaceAction::Play => {
                    let _ = self.run("transport.play", json!({}));
                }
                SurfaceAction::Stop => {
                    let _ = self.run("transport.stop", json!({}));
                }
                SurfaceAction::Parameter { cc, value } => {
                    if let Some(binding) = soundcraft_engine::cmd::midi_surface_parameter(self.engine.session(), cc) {
                        let parameter = binding.parameter;
                        let value = parameter.from_normalized(f32::from(value) / 127.0);
                        self.move_insert_parameter(binding.track, binding.slot, parameter.id, value, false);
                    }
                }
                SurfaceAction::Fader { strip, value } => {
                    if let Some(track) = soundcraft_engine::cmd::surface_fader_track(self.engine.session(), surface, strip) {
                        let feedback = surface.feedback_port.as_ref().map(|port| (port.clone(), surface.channel, strip));
                        if let Some(key) = &feedback
                            && self.surface_feedback.last.get(key) == Some(&(track, value))
                            && feedback_value(self.engine.session(), track, &surface.mapping) == Some(value)
                        {
                            continue; // A looped-back CC must not quantize a software fader.
                        }
                        if surface.mapping == "pan" {
                            let _ = self.run("mix.pan", json!({"tracks": [track.0], "pan": f32::from(value) / 63.5 - 1.0}));
                        } else {
                            self.move_track_fader(track, soundcraft_model::fader_pos_to_db(f32::from(value) / 127.0), false);
                        }
                        if let Some(key) = feedback
                            && let Some(applied) = feedback_value(self.engine.session(), track, &surface.mapping)
                        {
                            self.surface_feedback.last.insert(key, (track, applied));
                        }
                    }
                }
            }
        }
    }

    pub(crate) fn send_midi_surface_feedback(&mut self) {
        let session = self.engine.session();
        let bindings = soundcraft_engine::cmd::midi_surfaces(session);
        let configured =
            |port: &str, channel: u8| bindings.iter().any(|binding| binding.feedback_port.as_deref() == Some(port) && binding.channel == channel);
        self.surface_feedback.ports.retain(|port, _| bindings.iter().any(|binding| binding.feedback_port.as_deref() == Some(port)));
        self.surface_feedback.last.retain(|(port, channel, strip), _| {
            configured(port, *channel)
                && bindings
                    .iter()
                    .any(|binding| binding.feedback_port.as_deref() == Some(port) && binding.channel == *channel && *strip < binding.strips)
        });
        for binding in &bindings {
            let Some(port) = &binding.feedback_port else { continue };
            let connection = self.surface_feedback.ports.entry(port.clone()).or_insert_with(|| soundcraft_playback::SurfaceOutput::open(port));
            let Ok(connection) = connection else { continue };
            for strip in 0..binding.strips.min(8) {
                let key = (port.clone(), binding.channel, strip);
                let Some(track) = soundcraft_engine::cmd::surface_fader_track(session, binding, strip) else {
                    self.surface_feedback.last.remove(&key);
                    continue;
                };
                let Some(value) = feedback_value(session, track, &binding.mapping) else { continue };
                if self.surface_feedback.last.get(&key) != Some(&(track, value)) && connection.send_cc(binding.channel, 16 + strip, value) {
                    self.surface_feedback.last.insert(key, (track, value));
                }
            }
        }
    }

    pub(crate) fn surface_feedback_error(&self, port: &str) -> Option<&str> {
        self.surface_feedback.ports.get(port)?.as_ref().err().map(String::as_str)
    }

    pub(crate) fn begin_instrument_midi_learn(&mut self, track: soundcraft_model::TrackId, plugin: &'static str, param: &'static str) {
        self.instrument_midi_learning = Some((track, plugin, param));
        if let Some(inputs) = &self.midi_inputs {
            inputs.feed().instrument_controls(true, true);
        }
    }

    pub(crate) fn receive_instrument_midi(&mut self) {
        use soundcraft_engine::cmd::{has_instrument_midi_bindings, instrument_midi_bindings};
        use soundcraft_model::MidiInput;

        let Some(inputs) = &self.midi_inputs else { return };
        let session = self.engine.session();
        let learning = self.instrument_midi_learning.filter(|&(track, plugin, _)| {
            session.track(track).and_then(|track| track.instrument.as_ref()).is_some_and(|insert| insert.plugin == plugin)
        });
        self.instrument_midi_learning = learning;
        let events = inputs.feed().instrument_controls(learning.is_some() || has_instrument_midi_bindings(session), false);
        if events.is_empty() {
            return;
        }
        let mut values = std::collections::BTreeMap::new();
        for event in events {
            let Some(port) = inputs.feed().ports().name(event.port) else { continue };
            if !inputs.ports().iter().any(|device| device.open && device.name == port) {
                continue;
            }
            let channel = (event.status & 0x0f) + 1;
            let session = self.engine.session();
            let accepts = |track| session.track(track).is_some_and(|track| MidiInput::of(&track.mixer.input).accepts(Some(port), channel - 1));
            if let Some((track, _, param)) = self.instrument_midi_learning.filter(|target| accepts(target.0)) {
                let source = json!({"port": port, "channel": channel, "cc": event.data1});
                if self.engine.execute("mix.instrument_midi_learn", &json!({"track": track.0, "param": param, "source": source})).is_ok() {
                    self.instrument_midi_learning = None;
                }
            }
            let session = self.engine.session();
            for binding in instrument_midi_bindings(session) {
                if binding.port == port
                    && binding.channel == channel
                    && binding.cc == event.data1
                    && session.track(binding.track).is_some_and(|track| MidiInput::of(&track.mixer.input).accepts(Some(port), channel - 1))
                {
                    let value = binding.parameter.from_normalized(f32::from(event.data2) / 127.0);
                    values.insert((binding.track, binding.parameter.id), value);
                }
            }
        }
        for ((track, param), value) in values {
            let _ = self.engine.execute_merged(
                "mix.instrument_param",
                &json!({"track": track.0, "param": param, "value": value}),
                &format!("instrument_param:{}:{param}", track.0),
            );
        }
    }

    /// Open the MIDI inputs once, hand them to the audio engine, and keep following devices that
    /// are plugged in or removed. Collects what is played while recording.
    pub(crate) fn service_midi(&mut self, now: f64, ctx: &egui::Context) {
        let Some(p) = &self.player else { return };
        match &mut self.midi_inputs {
            None => {
                let m = MidiInputs::open(self.ui.midi_inputs_off.clone());
                let ctx = ctx.clone();
                m.feed().set_transport_wakeup(std::sync::Arc::new(move || ctx.request_repaint()));
                p.set_midi(std::sync::Arc::clone(m.feed()));
                self.midi_inputs = Some(m);
                self.midi_scan_at = now;
            }
            Some(m) => {
                if (now - self.midi_scan_at).abs() >= 2.0 {
                    self.midi_scan_at = now;
                    m.rescan();
                }
                if self.engine.transport.recording {
                    let count = self.midi_take.len();
                    m.feed().take_recorded(&mut self.midi_take);
                    if !self.engine.session().edit.flag("midi.filter.notes") {
                        collect_recorded_pitches(&mut self.midi.recorded_pitches, &self.midi_take_inputs, &self.midi_take[count..], |port| {
                            m.feed().ports().name(port)
                        });
                    }
                    self.midi_take_lost = self.midi_take_lost.saturating_add(u64::from(m.feed().take_recorded_lost()));
                    // A take longer than the engine keeps: say so instead of growing without end.
                    let most = soundcraft_engine::io::MAX_MIDI_TAKE_EVENTS;
                    if self.midi_take.len() > most {
                        self.midi_take_lost = self.midi_take_lost.saturating_add((self.midi_take.len() - most) as u64);
                        self.midi_take.truncate(most);
                    }
                }
            }
        }
    }

    /// Use or ignore a MIDI input port. Remembered in the UI prefs.
    pub fn set_midi_input_enabled(&mut self, name: &str, on: bool) {
        if let Some(m) = &mut self.midi_inputs {
            m.set_enabled(name, on);
            self.ui.midi_inputs_off = m.disabled().to_vec();
        }
        // The session's own record of the devices in use follows the switch.
        let _ = self.run("setup.midi_input_devices", json!({ if on { "enable" } else { "disable" }: [name] }));
    }
}

/// Retain the pitches heard by each recording track so the editor can add rows during the take.
fn collect_recorded_pitches<'a>(
    pitches: &mut std::collections::HashMap<soundcraft_model::TrackId, [bool; 128]>,
    inputs: &[(soundcraft_model::TrackId, soundcraft_model::Route)],
    events: &[soundcraft_playback::midi::RecordedMidi],
    port_name: impl Fn(u8) -> Option<&'a str>,
) {
    for event in events {
        if event.status & 0xF0 == 0x90 && event.data2 & 0x7F > 0 {
            let port = port_name(event.port);
            let channel = event.status & 0x0F;
            for (track, route) in inputs {
                if soundcraft_model::MidiInput::of(route).accepts(port, channel) {
                    pitches.entry(*track).or_insert([false; 128])[usize::from(event.data1 & 0x7F)] = true;
                }
            }
        }
    }
}

/// Whether the end of a record pass waits for the audio engine's answer: there is an engine
/// (without one nothing takes MIDI in), and `tracks` MIDI or instrument tracks were
/// record-enabled when the pass started. How many devices are connected at Stop does not count.
fn midi_pass_waits(engine: bool, tracks: usize) -> bool {
    engine && tracks > 0
}

/// `pass` without the stop position of a loop pass when `uncollected` recorded entries never
/// reached the take. One of them may be the mark of the loop going round: the stop position
/// would then be read in the wrong round, and a key held to the stop would end early. Without
/// it the keys still down are held to the end of the loop.
fn pass_with_known_stop(pass: MidiPass, uncollected: u64) -> MidiPass {
    match pass {
        MidiPass::Loop { marked, .. } if uncollected > 0 => MidiPass::Loop { stopped: None, marked },
        pass => pass,
    }
}

/// Where the MIDI of a record pass goes and how the pass ran over that range. `looped` is the
/// loop the pass recorded over: the loop of loop recording, or the loop that was playing when
/// recording was punched in (the playhead goes on round it, so the take is a loop take though
/// the audio is laid out in a line). `stopped` is where the audio engine said a loop pass
/// stopped. Otherwise the pass ran in a line, over the punch range or from where it started to
/// where it stopped.
pub(crate) fn midi_take_span(
    looped: Option<Range>,
    punch: Option<Range>,
    started: Samples,
    stopped_at: Samples,
    stopped: Option<Samples>,
) -> (Range, MidiPass) {
    match looped {
        Some(l) => (l, MidiPass::Loop { stopped, marked: true }),
        None => (punch.unwrap_or(Range::new(started, stopped_at)), MidiPass::Linear),
    }
}

/// Where a record pass that plays on in a line stopped, from the audio engine's position
/// (`None`: no engine) and the UI's copy of it, which is a frame behind: the later of the two.
/// (A loop pass gets its stop position from the audio engine's confirmation instead:
/// `SoundApp::midi_pass_stopped_at`.)
pub(crate) fn pass_stop(engine: Option<Samples>, ui: Samples) -> Samples {
    engine.map_or(ui, |at| at.max(ui))
}

/// What to tell the user about a MIDI take that is not complete: input was dropped at `gaps`
/// places, `uncollected` recorded events never reached this thread, or the audio engine did not
/// confirm the end of the pass (`confirmed` false). `None` for a complete take.
fn midi_take_problem(gaps: usize, uncollected: u64, confirmed: bool) -> Option<String> {
    let mut problems = Vec::new();
    if gaps > 0 || uncollected > 0 {
        log::warn!("MIDI recording: input was dropped at {gaps} place(s); {uncollected} recorded event(s) were not collected");
        problems.push(crate::localization::text("MIDI input was dropped during the take: it is incomplete, and notes held at that point end there"));
    }
    if !confirmed {
        log::warn!("MIDI recording: the audio engine did not confirm the end of the pass; the last notes may be missing");
        problems.push(crate::localization::text(
            "The audio engine did not answer when the pass ended: the last MIDI notes played may be missing from the take",
        ));
    }
    (!problems.is_empty()).then(|| problems.join("; "))
}

#[cfg(test)]
mod tests {
    use super::{MidiPass, Range, midi_pass_waits, midi_take_problem, midi_take_span, pass_stop, pass_with_known_stop};

    #[test]
    fn incoming_pitches_follow_each_recording_tracks_device_and_channel() {
        use soundcraft_model::{MidiInput, TrackId};
        use soundcraft_playback::midi::RecordedMidi;

        let keys = TrackId(1);
        let pads = TrackId(2);
        let inputs =
            [(keys, MidiInput { device: Some("Keys"), channel: Some(2) }.route()), (pads, MidiInput { device: Some("Pads"), channel: None }.route())];
        let event = |port, status, data1, data2| RecordedMidi { at: 0, port, status, data1, data2 };
        let events = [event(0, 0x92, 61, 90), event(0, 0x93, 63, 90), event(0, 0x92, 64, 0), event(1, 0x93, 67, 90)];
        let mut pitches = std::collections::HashMap::new();
        super::collect_recorded_pitches(&mut pitches, &inputs, &events, |port| ["Keys", "Pads"].get(usize::from(port)).copied());
        assert!(pitches[&keys][61] && !pitches[&keys][63] && !pitches[&keys][64] && !pitches[&keys][67]);
        assert!(pitches[&pads][67] && !pitches[&pads][61]);
    }

    #[test]
    fn the_stop_of_a_loop_pass_is_not_used_when_entries_of_the_take_went_missing() {
        let pass = MidiPass::Loop { stopped: Some(24_000), marked: true };
        assert_eq!(pass_with_known_stop(pass, 0), pass, "a whole take keeps its stop");
        // One entry never arrived: it may be the mark of a round, so the round of the stop is
        // not known.
        assert_eq!(pass_with_known_stop(pass, 1), MidiPass::Loop { stopped: None, marked: true });
        assert_eq!(pass_with_known_stop(MidiPass::Linear, 3), MidiPass::Linear);
    }

    #[test]
    fn a_pass_punched_in_while_a_loop_plays_is_a_loop_take_over_that_loop() {
        // The loop 0..96 000 plays; Record at 72 000, Stop at 24 000 in the next round. In a
        // line from 72 000 to 24 000 nothing played would be inside the range.
        let l = Range::new(0, 96_000);
        assert_eq!(midi_take_span(Some(l), None, 72_000, 24_000, Some(24_000)), (l, MidiPass::Loop { stopped: Some(24_000), marked: true }));
        // The audio engine did not say where it stopped: still that loop.
        assert_eq!(midi_take_span(Some(l), None, 72_000, 24_000, None), (l, MidiPass::Loop { stopped: None, marked: true }));
        // No loop: the punch range, or from the start of the pass to its stop.
        let punch = Range::new(10, 20);
        assert_eq!(midi_take_span(None, Some(punch), 0, 50, None), (punch, MidiPass::Linear));
        assert_eq!(midi_take_span(None, None, 5, 50, Some(7)), (Range::new(5, 50), MidiPass::Linear));
    }

    #[test]
    fn a_pass_in_a_line_ends_at_the_later_of_the_engines_position_and_the_uis() {
        assert_eq!(pass_stop(Some(1_000), 95_000), 95_000);
        assert_eq!(pass_stop(Some(96_000), 95_000), 96_000);
        assert_eq!(pass_stop(None, 7), 7, "without an engine the UI's is all there is");
    }

    #[test]
    fn a_pass_waits_for_the_engine_whatever_is_connected_when_it_stops() {
        // The last device was unplugged before Stop: the pass still recorded MIDI tracks.
        assert!(midi_pass_waits(true, 1));
        assert!(!midi_pass_waits(true, 0), "no MIDI track was recorded");
        assert!(!midi_pass_waits(false, 2), "no engine takes MIDI in");
    }

    #[test]
    fn a_take_whose_end_was_not_confirmed_is_reported_as_incomplete() {
        assert_eq!(midi_take_problem(0, 0, true), None, "a complete take has nothing to report");
        // The audio engine never answered: no loss was counted, but the last notes may be missing.
        let unconfirmed = midi_take_problem(0, 0, false).unwrap();
        assert!(unconfirmed.contains("did not answer") && unconfirmed.contains("may be missing"), "{unconfirmed}");
        let dropped = midi_take_problem(1, 0, true).unwrap();
        assert!(dropped.contains("was dropped") && !dropped.contains("did not answer"), "{dropped}");
        assert!(midi_take_problem(0, 3, true).is_some());
        let both = midi_take_problem(2, 0, false).unwrap();
        assert!(both.contains("was dropped") && both.contains("did not answer"), "{both}");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_surface_gets_software_fader_feedback_but_its_echo_and_manual_move_do_not_loop() {
        use super::{MidiInputs, SoundApp, json};
        let mut engine = soundcraft_engine::Engine::default();
        let track = engine.session_mut().add_track(soundcraft_model::TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some("Dialogue"));
        let mut app = crate::SoundApp::new(engine, None, crate::Services::default());
        app.run(
            "setup.midi_surface",
            json!({"surfaces":[
                {"source":"Surface input","channel":3,"strips":1,"feedback_port":"Surface output"}
            ]}),
        )
        .unwrap();
        let inputs = MidiInputs::with_port_names(Vec::new(), vec!["Surface input".into()]);
        let feed = inputs.feed().clone();
        let port = feed.ports().assign("Surface input");
        app.midi_inputs = Some(inputs);
        app.surface_feedback.ports.insert("Surface output".into(), Ok(soundcraft_playback::SurfaceOutput::fixture()));
        let received = |app: &SoundApp| app.surface_feedback.ports["Surface output"].as_ref().unwrap().take_fixture_messages();

        app.send_midi_surface_feedback();
        assert_eq!(received(&app).len(), 1, "the surface first learns the current strip position");
        app.move_track_fader(track, -8.75, true);
        app.send_midi_surface_feedback();
        let packets = received(&app);
        assert_eq!(packets, vec![vec![0xB2, 16, (soundcraft_model::fader_db_to_pos(-8.75) * 127.0).round() as u8]]);
        app.send_midi_surface_feedback();
        assert!(received(&app).is_empty(), "an unchanged fader is not resent every frame");

        feed.receive(port, &packets[0]);
        app.receive_midi_surface();
        app.send_midi_surface_feedback();
        assert_eq!(app.engine.session().track(track).unwrap().mixer.volume_db, -8.75, "echo must not quantize the software fader");
        assert!(received(&app).is_empty());

        feed.receive(port, &[0xB2, 16, 90]);
        app.receive_midi_surface();
        app.send_midi_surface_feedback();
        let expected = soundcraft_model::fader_pos_to_db(90.0 / 127.0);
        assert!((app.engine.session().track(track).unwrap().mixer.volume_db - expected).abs() < 1e-5);
        assert!(received(&app).is_empty(), "the originating surface already knows its own move");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_eight_strip_surface_backfills_its_last_bank_and_moves_only_those_tracks() {
        use soundcraft_playback::midi::MidiInputs;

        let mut engine = soundcraft_engine::Engine::default();
        for index in 0..10 {
            engine.session_mut().add_track(
                soundcraft_model::TrackKind::Audio,
                soundcraft_model::ChannelFormat::Mono,
                Some(&format!("Track {index}")),
            );
        }
        let tracks: Vec<_> = engine.session().tracks.iter().map(|track| track.id).collect();
        let mut app = crate::SoundApp::new(engine, None, crate::Services::default());
        app.run(
            "setup.midi_surface",
            serde_json::json!({"surfaces":[{"source":"Bank panel","channel":1,"first_strip":8,"strips":8,"bank_fill":true}]}),
        )
        .unwrap();
        let inputs = MidiInputs::with_port_names(Vec::new(), vec!["Bank panel".into()]);
        let feed = inputs.feed().clone();
        app.midi_inputs = Some(inputs);
        app.receive_midi_surface();
        let port = feed.ports().assign("Bank panel");
        for strip in 0..8 {
            feed.receive(port, &[0xB0, 16 + strip as u8, 20 + strip as u8 * 10]);
        }
        app.receive_midi_surface();
        let levels: Vec<f32> = app.engine.session().tracks.iter().map(|track| track.mixer.volume_db).collect();
        assert_eq!(levels[..2], [0.0, 0.0], "the bank starts at track 3, not track 1");
        assert!(levels[2..].iter().all(|level| *level != 0.0), "all eight strips reach tracks 3 through 10: {levels:?}");
        assert_ne!(levels[2], levels[9]);
        assert_eq!(tracks.len(), 10);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_eight_strip_surface_without_backfill_leaves_unassigned_strips_silent() {
        use soundcraft_playback::midi::MidiInputs;

        let mut engine = soundcraft_engine::Engine::default();
        for index in 0..10 {
            let track = engine.session_mut().add_track(
                soundcraft_model::TrackKind::Audio,
                soundcraft_model::ChannelFormat::Mono,
                Some(&format!("Track {index}")),
            );
            engine.session_mut().track_mut(track).unwrap().mixer.volume_db = -6.0;
        }
        let mut app = crate::SoundApp::new(engine, None, crate::Services::default());
        app.run(
            "setup.midi_surface",
            serde_json::json!({"surfaces":[{"source":"Bank panel","channel":1,"first_strip":8,"strips":8,"bank_fill":false}]}),
        )
        .unwrap();
        let inputs = MidiInputs::with_port_names(Vec::new(), vec!["Bank panel".into()]);
        let feed = inputs.feed().clone();
        app.midi_inputs = Some(inputs);
        app.receive_midi_surface();
        let port = feed.ports().assign("Bank panel");
        for strip in 0..8 {
            feed.receive(port, &[0xB0, 16 + strip, 20 + strip * 10]);
        }
        app.receive_midi_surface();
        let levels: Vec<f32> = app.engine.session().tracks.iter().map(|track| track.mixer.volume_db).collect();
        assert!(levels[..8].iter().all(|level| *level == -6.0), "tracks 1 through 8 are outside the bank: {levels:?}");
        assert!(levels[8] != -6.0 && levels[9] != -6.0, "the two available strips address tracks 9 and 10: {levels:?}");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn two_surface_charts_apply_the_same_fader_input_to_the_chosen_control() {
        use soundcraft_playback::midi::MidiInputs;

        let mut engine = soundcraft_engine::Engine::default();
        let track = engine.session_mut().add_track(soundcraft_model::TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some("Track"));
        let mut app = crate::SoundApp::new(engine, None, crate::Services::default());
        let inputs = MidiInputs::with_port_names(Vec::new(), vec!["Chart panel".into()]);
        let feed = inputs.feed().clone();
        app.midi_inputs = Some(inputs);
        let port = feed.ports().assign("Chart panel");

        app.run("setup.midi_surface", serde_json::json!({"source":"Chart panel","channel":1,"mapping":"faders"})).unwrap();
        app.receive_midi_surface();
        feed.receive(port, &[0xB0, 16, 64]);
        app.receive_midi_surface();
        let volume = app.engine.session().track(track).unwrap().mixer.volume_db;
        assert!(volume != 0.0, "the fader chart moves volume");

        app.run("setup.midi_surface", serde_json::json!({"source":"Chart panel","channel":1,"mapping":"pan"})).unwrap();
        app.receive_midi_surface();
        feed.receive(port, &[0xB0, 16, 96]);
        app.receive_midi_surface();
        let session = app.engine.session();
        let mixer = &session.track(track).unwrap().mixer;
        assert_ne!(mixer.pan.first().copied().unwrap_or(0.0), 0.0, "the pan chart moves the panner");
        assert_eq!(mixer.volume_db, volume, "the pan chart leaves volume alone");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn two_simulated_surfaces_move_only_the_tracks_in_their_own_strip_ranges() {
        use soundcraft_playback::midi::MidiInputs;

        let mut engine = soundcraft_engine::Engine::default();
        let first_track = engine.session_mut().add_track(soundcraft_model::TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some("First"));
        let second_track = engine.session_mut().add_track(soundcraft_model::TrackKind::Audio, soundcraft_model::ChannelFormat::Mono, Some("Second"));
        let mut app = crate::SoundApp::new(engine, None, crate::Services::default());
        app.run(
            "setup.midi_surface",
            serde_json::json!({"surfaces":[
            {"source":"Left panel","channel":1,"first_strip":0,"strips":1},
            {"source":"Right panel","channel":2,"first_strip":1,"strips":1}]}),
        )
        .unwrap();
        let inputs = MidiInputs::with_port_names(Vec::new(), vec!["Left panel".into(), "Right panel".into()]);
        let feed = inputs.feed().clone();
        app.midi_inputs = Some(inputs);
        app.receive_midi_surface();
        let left = feed.ports().assign("Left panel");
        let right = feed.ports().assign("Right panel");
        feed.receive(left, &[0xB0, 16, 30]);
        feed.receive(right, &[0xB1, 16, 100]);
        app.receive_midi_surface();
        let session = app.engine.session();
        let first = session.track(first_track).unwrap().mixer.volume_db;
        let second = session.track(second_track).unwrap().mixer.volume_db;
        assert!(first != second, "each panel moves only its own strip: {first} vs {second}");
        assert!((first - soundcraft_model::fader_pos_to_db(30.0 / 127.0)).abs() < 0.001);
        assert!((second - soundcraft_model::fader_pos_to_db(100.0 / 127.0)).abs() < 0.001);
    }
}
