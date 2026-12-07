//! Transport commands. They update the session's stopped playhead and queue requests for the
//! host's audio engine (which may be absent when headless).
use super::{CommandSpec, always, bad, f64_or, position_param};

use crate::{Engine, Result, TransportRequest, cmd};
use serde_json::{Value, json};
use soundcraft_model::{Session, TransportStep};
use soundcraft_time::{BarBeat, MAX_POSITION, Range, Samples, TICKS_PER_QUARTER, Timecode};
use std::path::Path;

mod deck_arm;

const PLAYBACK_START: &str = "transport.dynamic_start";
const SERIAL_OFFLINE: &str = "deck.serial.offline";
const MMC_OFFLINE: &str = "midi.machine_control.output.offline";

pub fn serial_deck_online(session: &Session) -> bool {
    !session.edit.flag(SERIAL_OFFLINE)
}

pub fn midi_machine_control_online(session: &Session) -> bool {
    !session.edit.flag(MMC_OFFLINE)
}

fn external_machine_endpoints(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "setup.external_machine_endpoints";
    let read = |key| p.get(key).map(|v| v.as_bool().ok_or_else(|| bad(ID, format!("{key} must be true or false")))).transpose();
    let (serial, mmc) = (read("serial")?, read("mmc")?);
    for (setting, flag) in [(serial, SERIAL_OFFLINE), (mmc, MMC_OFFLINE)] {
        if let Some(online) = setting
            && e.session().edit.flag(flag) == online
        {
            e.session_mut().edit.set_flag(flag, !online);
        }
    }
    if serial == Some(false) {
        e.take_serial_deck_offline();
    }
    if mmc == Some(false) {
        e.transport_requests.retain(|request| !matches!(request, TransportRequest::MidiMachineControl { .. }));
    }
    Ok(json!({"serial":serial_deck_online(e.session()),"mmc":midi_machine_control_online(e.session())}))
}

pub fn dynamic_playback_range(session: &Session) -> Range {
    let edit = &session.edit;
    if edit.link_timeline_edit { edit.selection } else { edit.timeline_selection }
}

pub fn dynamic_playback_start(session: &Session) -> Samples {
    session
        .edit
        .values
        .get(PLAYBACK_START)
        .copied()
        .filter(|at| at.is_finite())
        .map_or_else(|| dynamic_playback_range(session).start, |at| (at as Samples).clamp(0, MAX_POSITION))
}

fn dynamic_start(e: &mut Engine, p: &Value) -> Result<Value> {
    if let Some(value) = p.get("at") {
        if value.is_null() {
            e.session_mut().edit.values.remove(PLAYBACK_START);
        } else if let Some(at) = position_param(e, "transport.dynamic_start", p, "at")? {
            e.session_mut().edit.values.insert(PLAYBACK_START.into(), at.clamp(0, MAX_POSITION) as f64);
        }
    }
    Ok(json!({"at": dynamic_playback_start(e.session()), "independent": e.session().edit.values.contains_key(PLAYBACK_START)}))
}

fn send_machine_control(e: &mut Engine, p: &Value) -> Result<Value> {
    const COMMAND: &str = "transport.mmc_send";
    if !midi_machine_control_online(e.session()) {
        return Err(bad(COMMAND, "the MIDI Machine Control output is offline"));
    }
    let play = match p["action"].as_str() {
        Some("play") => true,
        Some("stop") => false,
        _ => return Err(bad(COMMAND, "action must be play or stop")),
    };
    let (destination, device) = super::setup_more::midi_machine_control_output(e.session());
    let destination = destination.ok_or_else(|| bad(COMMAND, "choose a MIDI Machine Control output first"))?;
    e.transport_requests.push(TransportRequest::MidiMachineControl { destination: destination.clone(), device, play });
    Ok(json!({"destination": destination,"device_id":device,"action":p["action"],"queued":true}))
}

#[derive(Clone, Copy)]
enum SelectionPreview {
    LeadIn,
    Tail,
    Start,
    End,
}

impl SelectionPreview {
    fn span(self, engine: &Engine) -> std::result::Result<Range, String> {
        if engine.transport.playing || engine.transport.recording {
            return Err("Stop transport before auditioning a selection margin".into());
        }
        let edit = &engine.session().edit;
        let selected = edit.selection;
        let before = edit.pre_roll.max(0);
        let after = edit.post_roll.max(0);
        let span = match self {
            Self::LeadIn => Range::new(selected.start.saturating_sub(before).max(0), selected.start),
            Self::Tail => Range::new(selected.end, selected.end.saturating_add(after).min(MAX_POSITION)),
            Self::Start => Range::new(selected.start, selected.start.saturating_add(after).min(selected.end)),
            Self::End => Range::new(selected.end.saturating_sub(before).max(selected.start), selected.end),
        };
        if selected.is_empty() || span.is_empty() {
            return Err("Set a selection and a positive preview length".into());
        }
        Ok(span)
    }

    fn queue(self, engine: &mut Engine, command: &str) -> Result<Value> {
        let span = self.span(engine).map_err(|reason| bad(command, reason))?;
        engine.transport_requests.push(TransportRequest::AuditionSelectionRange(span));
        Ok(json!({"start": span.start, "end": span.end}))
    }
}

const MONITOR_START_FADE_KEY: &str = "transport.monitor_start_fade_ms";
pub const MAX_MONITOR_START_FADE_MS: u32 = 10_000;

pub fn monitor_start_fade_ms(session: &Session) -> u32 {
    session
        .edit
        .values
        .get(MONITOR_START_FADE_KEY)
        .copied()
        .filter(|value| value.is_finite())
        .unwrap_or_default()
        .clamp(0.0, f64::from(MAX_MONITOR_START_FADE_MS)) as u32
}

fn monitor_start_fade(engine: &mut Engine, params: &Value) -> Result<Value> {
    const COMMAND: &str = "transport.monitor_start_fade";
    if let Some(value) = params.get("milliseconds") {
        let milliseconds = value
            .as_u64()
            .filter(|&value| value <= u64::from(MAX_MONITOR_START_FADE_MS))
            .ok_or_else(|| bad(COMMAND, "enter a whole number of milliseconds from 0 to 10,000"))? as u32;
        if milliseconds != monitor_start_fade_ms(engine.session()) {
            let values = &mut engine.session_mut().edit.values;
            if milliseconds == 0 {
                values.remove(MONITOR_START_FADE_KEY);
            } else {
                values.insert(MONITOR_START_FADE_KEY.into(), f64::from(milliseconds));
            }
        }
    }
    Ok(json!({"milliseconds": monitor_start_fade_ms(engine.session())}))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(noundo "setup.external_machine_endpoints", "External Machine Endpoints", [], None,
            "{serial?: bool, mmc?: bool} — enable each external machine independently", always, external_machine_endpoints),
        cmd!(noundo "transport.mmc_send", "Send MIDI Machine Control", [], None,
            "{action: play|stop} — send to the configured MIDI output and device ID", always, send_machine_control),
        cmd!(noundo "transport.play", "Play", [], Some("Space"), "{from?: position}", always, |e, p| {
            if let Some(at) = position_param(e, "transport.play", p, "from")? {
                e.transport_requests.push(TransportRequest::PlayFrom(at.max(0)));
            } else {
                e.transport_requests.push(TransportRequest::Play);
            }
            Ok(json!({}))
        }),
        cmd!(noundo "transport.dynamic_start", "Playback Start (Samples)", [], None,
            "{at?: position|null} — get or set the independent playback start, null uses the timeline start", always, dynamic_start),
        cmd!(noundo "transport.stop", "Stop", [], Some("Space"), "{}", always, |e, _| { e.transport_requests.push(TransportRequest::Stop); Ok(json!({})) }),
        cmd!(noundo "transport.toggle", "Play/Stop", [], Some("Space"), "{}", always, |e, _| { e.transport_requests.push(TransportRequest::TogglePlay); Ok(json!({})) }),
        cmd!(noundo "transport.record", "Record", [], Some("Cmd+Space"), "{}", always, |e, _| { e.transport_requests.push(TransportRequest::Record); Ok(json!({})) }),
        cmd!(
            "transport.destructive_overwrite",
            "Overwrite Audio from Take...",
            ["Edit"],
            None,
            "{clip, take, confirm?: true} — replace the clip's source samples in place; requires Destructive Record mode and explicit confirmation",
            |e| (e.session().edit.record_mode == "destructive").then_some(()).ok_or_else(|| "enable Destructive Record first".into()),
            |e, p| {
                if e.session().edit.record_mode != "destructive" {
                    return Err(bad("transport.destructive_overwrite", "enable Destructive Record first"));
                }
                if p.get("confirm").and_then(Value::as_bool) != Some(true) {
                    return Err(bad(
                        "transport.destructive_overwrite",
                        "this rewrites the clip's audio file; pass confirm: true after warning the user",
                    ));
                }
                let clip = super::clip_id(p, "transport.destructive_overwrite")?;
                let take = crate::cmd::str_param(p, "take")
                    .ok_or_else(|| bad("transport.destructive_overwrite", "`take` (recorded audio path) required"))?;
                let frames = crate::io::destructive_overwrite(e, clip, std::path::Path::new(take))
                    .map_err(|error| bad("transport.destructive_overwrite", error.to_string()))?;
                Ok(json!({"frames": frames, "warning": "The clip's source file was overwritten in place."}))
            }
        ),
        cmd!(noundo "transport.prime_playback", "Prime Playback", [], None, "{}", always, |e, _| {
            if e.transport.playing || e.transport.recording {
                return Err(bad("transport.prime_playback", "stop the transport before priming playback"));
            }
            e.transport_requests.push(TransportRequest::PrimePlayback);
            Ok(json!({"queued": true}))
        }),
        cmd!(noundo "transport.prepare_record", "Prepare Record", [], None, "{}", always, |e, _| {
            e.session_mut().edit.set_flag("transport.prepare_only", true);
            e.session_mut().edit.set_flag("transport.cancel_take", false);
            e.transport_requests.push(TransportRequest::Record);
            Ok(json!({"prepared": true}))
        }),
        cmd!(noundo "transport.cancel_record", "Cancel Take", [], None, "{}", always, |e, _| {
            if !e.transport.recording {
                return Err(bad("transport.cancel_record", "no take is recording"));
            }
            e.session_mut().edit.set_flag("transport.cancel_take", true);
            e.transport_requests.push(TransportRequest::Stop);
            Ok(json!({"canceling": true}))
        }),
        cmd!(noundo "options.pre_roll_enabled", "Pre-Roll Enabled", [], None, "{value?: bool} (toggles when omitted)", always, |e, p| {
            roll_enabled(e, p, "options.pre_roll_enabled", "options.pre_roll_disabled")
        }),
        cmd!(noundo "options.post_roll_enabled", "Post-Roll Enabled", [], None, "{value?: bool} (toggles when omitted)", always, |e, p| {
            roll_enabled(e, p, "options.post_roll_enabled", "options.post_roll_disabled")
        }),
        cmd!(noundo "transport.track_punch", "Punch Audio Tracks", [], None, "{tracks?, value?: bool} — punch these tracks while the transport rolls", always, |e, p| {
            let tracks = crate::cmd::tracks_param(e, "transport.track_punch", p)?;
            let value = p.get("value").map(|value| value.as_bool().ok_or_else(|| bad("transport.track_punch", "value must be a boolean"))).transpose()?;
            e.transport_requests.push(TransportRequest::TrackPunch { tracks, value });
            Ok(json!({"queued":true}))
        }),
        cmd!(noundo "options.midi_wait_for_note", "Record on First MIDI Note", [], None,
            "{value?: bool} (toggles when omitted) — start a stopped MIDI record pass on its first accepted note", always,
            |e, p| super::more_util::toggle_flag(e, p, "options.midi_wait_for_note")),
        cmd!(noundo "transport.pause", "Pause", [], None, "{}", always, |e, _| { e.transport_requests.push(TransportRequest::Pause); Ok(json!({})) }),
        cmd!(noundo "transport.half_speed", "Half-Speed Playback", [], Some("Shift+Space"), "{}", always, |e, _| { e.transport_requests.push(TransportRequest::HalfSpeed); Ok(json!({})) }),
        cmd!(noundo "transport.play_selection", "Play Edit", ["Edit", "Selection"], Some("Alt+["), "{}", always, |e, _| { e.transport_requests.push(TransportRequest::PlaySelection); Ok(json!({})) }),
        cmd!(noundo "transport.audition_lead_in", "Audition Selection Lead-In", ["Edit", "Selection"], None, "{}",
            |e| SelectionPreview::LeadIn.span(e).map(drop), |e, _| SelectionPreview::LeadIn.queue(e, "transport.audition_lead_in")),
        cmd!(noundo "transport.audition_tail", "Audition Selection Tail", ["Edit", "Selection"], None, "{}",
            |e| SelectionPreview::Tail.span(e).map(drop), |e, _| SelectionPreview::Tail.queue(e, "transport.audition_tail")),
        cmd!(noundo "transport.audition_selection_start", "Audition Selection Start", ["Edit", "Selection"], None, "{}",
            |e| SelectionPreview::Start.span(e).map(drop), |e, _| SelectionPreview::Start.queue(e, "transport.audition_selection_start")),
        cmd!(noundo "transport.audition_selection_end", "Audition Selection End", ["Edit", "Selection"], None, "{}",
            |e| SelectionPreview::End.span(e).map(drop), |e, _| SelectionPreview::End.queue(e, "transport.audition_selection_end")),
        cmd!(noundo "transport.rtz", "Return to Zero", [], Some("Home"), "{}", always, |e, _| locate(e, 0)),
        cmd!(noundo "transport.go_to_end", "Go to End", [], Some("End"), "{}", always, |e, _| { let end = e.session().content_end(); locate(e, end) }),
        cmd!(noundo "transport.monitor_start_fade", "Transport Start Fade", [], None, "{milliseconds?: int} — set the monitor ramp or 0 to disable",
            always, monitor_start_fade),
        cmd!(noundo "transport.step", "Back/Forward Amount", [], None, "{seconds? | bars? | quarter_notes?} — get or set the saved transport step", always, transport_step),
        cmd!(noundo "transport.rewind", "Rewind", [], None, "{seconds? | bars? | quarter_notes?} — defaults to the saved transport step", always, |e, p| {
            jump_command(e, p, "transport.rewind", -1)
        }),
        cmd!(noundo "transport.fast_forward", "Fast Forward", [], None, "{seconds? | bars? | quarter_notes?} — defaults to the saved transport step", always, |e, p| {
            jump_command(e, p, "transport.fast_forward", 1)
        }),
        cmd!(noundo "options.quick_punch", "QuickPunch", [], None,
            "{value?: bool} (toggles when omitted) — keep one continuous pass source across punches", always,
            |e, p| super::more_util::toggle_flag(e, p, "options.quick_punch")),
        cmd!(noundo "options.audio_during_fast_forward", "Audio During Fast Forward and Rewind", [], None,
            "{value?: bool} (toggles when omitted) — play the traversed span while fast-forwarding or rewinding", always,
            |e, p| super::more_util::toggle_flag(e, p, "options.audio_during_fast_forward")),
        cmd!(noundo "transport.locate", "Locate", [], None, "{at: position}", always, |e, p| {
            let at = position_param(e, "transport.locate", p, "at")?.ok_or_else(|| bad("transport.locate", "`at` required"))?;
            locate(e, at.max(0))
        }),
        cmd!(noundo "transport.deck_locate", "Cue External Deck", [], None, "{device: absolute serial device path, at?: position} — defaults to the edit insertion", always, deck_locate),
        cmd!(noundo "transport.deck_preroll", "Cue Deck Before Edit", [], None, "{device: absolute serial device path, at?: position} — defaults to the edit insertion and applies local and deck preroll", always, deck_preroll),
        cmd!(noundo "transport.deck_play", "Synchronize Deck Playback", [], None, "{device: absolute serial device path, leader: cursor|deck, at?: cursor position}", always, deck_play),
        cmd!(noundo "transport.deck_rehearse", "Rehearse External Layback", [], None, "{device: absolute serial device path, channels: [1..64], start?: position, end?: position} — defaults to the selected edit range", always, deck_rehearse),
        cmd!(noundo "transport.deck_status", "External Deck Status", [], None, "{}", always, |e, _| Ok(json!(e.deck_status()))),
        cmd!(noundo "setup.deck_servo_preroll", "Deck Servo Preroll", [], None, "{device: absolute serial device path, frames?: nonnegative integer} — get or set the deck's extra preroll", always, deck_servo_preroll),
        cmd!(noundo "setup.deck_transport_role", "Deck Transport Role", [], None, "{role?: local|remote, device?: absolute serial device path} — remote requires a device", always, deck_transport_role),
        cmd!(noundo "setup.deck_remote_arm", "Ignore Remote Deck Arming", [], None, "{ignore?: bool} — protect local record enables from remote deck ARM requests", always, deck_remote_arm),
        cmd!(noundo "setup.deck_auto_edit", "Allow Remote Auto Edit", [], None, "{enabled?: bool} — allow bounded remote takes on locally armed tracks", always, deck_auto_edit),
        cmd!(noundo "setup.deck_channel_profile", "Deck Channel Profile", [], None, "{name, track, channel: 1..64|null} sets a mapping; {select: name|null} selects a profile; {} lists profiles", always, deck_arm::configure),
        cmd!(noundo "transport.deck_arm", "Arm Mapped Deck Channels", [], None, "{device: absolute serial device path, tracks?: [id|name], value: bool} — arm or disarm only mapped deck channels", always, deck_arm::arm),
        cmd!(noundo "transport.status", "Transport Status", [], None, "{}", always, |e, _| Ok(json!(e.transport))),
    ]
}

/// Read or set one side's roll enablement without changing the other side or the combined toggle.
fn roll_enabled(e: &mut Engine, p: &Value, command: &str, disabled_flag: &str) -> Result<Value> {
    let disabled = p.get("value").map(|value| value.as_bool().ok_or_else(|| bad(command, "`value` must be a boolean")).map(|on| !on)).transpose()?;
    let session = e.session_mut();
    let enabled = match disabled {
        Some(disabled) => {
            session.edit.set_flag(disabled_flag, disabled);
            !disabled
        }
        None => {
            let next_enabled = session.edit.flag(disabled_flag);
            session.edit.set_flag(disabled_flag, !next_enabled);
            next_enabled
        }
    };
    Ok(json!({"enabled": enabled}))
}

fn requested_step(id: &str, params: &Value) -> Result<Option<TransportStep>> {
    let fields = ["seconds", "bars", "quarter_notes"];
    let mut specified = fields.into_iter().filter_map(|name| params.get(name).map(|value| (name, value)));
    let Some((name, value)) = specified.next() else { return Ok(None) };
    if specified.next().is_some() {
        return Err(bad(id, "choose a single step unit"));
    }
    if name == "seconds" {
        // Keep the original rewind and forward handling for a seconds override.
        let seconds = f64_or(params, "seconds", 1.0).clamp(0.0, TransportStep::MAX_SECONDS);
        if id == "transport.step" && value.as_f64().is_none() {
            return Err(bad(id, "seconds must be a number"));
        }
        return Ok(Some(TransportStep::Seconds(seconds)));
    }
    let amount = value
        .as_u64()
        .filter(|value| (1..=u64::from(TransportStep::MAX_MUSICAL)).contains(value))
        .ok_or_else(|| bad(id, "the musical step must be an integer from 1 to 1024"))? as u32;
    Ok(Some(if name == "bars" { TransportStep::Bars(amount) } else { TransportStep::QuarterNotes(amount) }))
}

fn transport_step(e: &mut Engine, params: &Value) -> Result<Value> {
    let current = TransportStep::for_session(e.session());
    let step = requested_step("transport.step", params)?.unwrap_or(current);
    if current != step {
        step.store(e.session_mut());
    }
    Ok(match step {
        TransportStep::Seconds(seconds) => json!({"seconds": seconds}),
        TransportStep::Bars(bars) => json!({"bars": bars}),
        TransportStep::QuarterNotes(notes) => json!({"quarter_notes": notes}),
    })
}

fn jump(e: &mut Engine, p: &Value, id: &str, direction: i64) -> Result<Value> {
    let s = e.session();
    let map = &s.tempo;
    let sr = s.sample_rate;
    let now = cur(e);
    let step = requested_step(id, p)?.unwrap_or_else(|| TransportStep::for_session(s));
    let at = match step {
        TransportStep::Seconds(seconds) => {
            let at = now.saturating_add(direction * sr.samples(seconds));
            if direction < 0 { at.max(0) } else { at }
        }
        TransportStep::Bars(bars) => {
            let from = map.bar_beat_at(now, sr);
            let bar = from.bar.saturating_add(direction * i64::from(bars));
            if bar < 1 {
                0
            } else {
                let start = map.bar_start_tick(bar);
                let end = map.bar_start_tick(bar.saturating_add(1)).saturating_sub(1).max(start);
                let meter = map.meter_at_tick(start);
                let beat = from.beat.min(i64::from(meter.numerator));
                let tick = from.tick.min(meter.ticks_per_beat().saturating_sub(1));
                let to = map.tick_at_bar_beat(BarBeat { bar, beat, tick }).min(end);
                map.tick_to_samples(to, sr).clamp(0, MAX_POSITION)
            }
        }
        TransportStep::QuarterNotes(notes) => {
            let from = map.samples_to_ticks(now, sr);
            let to = from.saturating_add(direction * i64::from(notes) * TICKS_PER_QUARTER);
            map.tick_to_samples(to, sr).clamp(0, MAX_POSITION)
        }
    };
    locate(e, at)
}

/// Jump, but when the audible-navigation preference is on and the transport is stopped, play
/// the traversed span instead of moving silently.
fn jump_command(e: &mut Engine, p: &Value, id: &str, direction: i64) -> Result<Value> {
    let before = cur(e);
    let result = jump(e, p, id, direction)?;
    let at = result["at"].as_i64().unwrap_or(before);
    if before != at && !e.transport.playing && e.session().edit.flag("options.audio_during_fast_forward") {
        if matches!(e.transport_requests.last(), Some(TransportRequest::Locate(position)) if *position == at) {
            e.transport_requests.pop();
        }
        e.transport_requests.push(TransportRequest::AuditionRange { from: before.min(at), to: before.max(at) });
        return Ok(json!({"at": at, "audition": true}));
    }
    Ok(result)
}

fn cur(e: &Engine) -> i64 {
    if e.transport.playing { e.transport.position } else { e.session().edit.selection.start }
}

fn locate(e: &mut Engine, at: i64) -> Result<Value> {
    let s = e.session_mut();
    s.edit.playhead = at;
    if s.edit.selection.is_empty() || !s.edit.selection.contains(at) {
        s.edit.selection = soundcraft_time::Range::point(at);
    }
    e.transport_requests.push(TransportRequest::Locate(at));
    Ok(json!({"at": at}))
}

fn deck_locate(e: &mut Engine, params: &Value) -> Result<Value> {
    const ID: &str = "transport.deck_locate";
    let device = deck_device(ID, params)?;
    let s = e.session();
    let at = position_param(e, ID, params, "at")?.unwrap_or(s.edit.selection.start);
    let frame = s.frame_rate.frames_at(at.saturating_add(s.timecode_start), s.sample_rate);
    let requested = queue_deck_cue(e, ID, device, frame)?;
    Ok(json!({"state":"pending", "requested":requested}))
}

fn deck_preroll(e: &mut Engine, params: &Value) -> Result<Value> {
    const ID: &str = "transport.deck_preroll";
    let device = deck_device(ID, params)?;
    let s = e.session();
    let edit_at = position_param(e, ID, params, "at")?.unwrap_or(s.edit.selection.start);
    let local = if s.edit.pre_post_roll { s.edit.pre_roll.max(0) } else { 0 };
    let servo = e.deck_servo_preroll(device);
    let before_edit = edit_at.saturating_add(s.timecode_start).saturating_sub(local);
    let frame = s.frame_rate.frames_at(before_edit, s.sample_rate).saturating_sub(i64::from(servo));
    let requested = queue_deck_cue(e, ID, device, frame)?;
    Ok(json!({"state":"pending", "requested":requested, "edit_at":edit_at, "local_preroll_samples":local, "deck_preroll_frames":servo}))
}

fn deck_play(e: &mut Engine, params: &Value) -> Result<Value> {
    use crate::deck::{DeckClock, Leader};
    const ID: &str = "transport.deck_play";
    let device = deck_device(ID, params)?;
    require_stopped_deck_host(e, ID)?;
    let s = e.session();
    let clock = DeckClock::from(s);
    let (leader, target) = match params.get("leader").and_then(Value::as_str) {
        Some("cursor") => {
            let at = position_param(e, ID, params, "at")?.unwrap_or(s.edit.selection.start);
            let target = clock.label_at(at).ok_or_else(|| bad(ID, "cursor timecode must lie within one day"))?;
            (Leader::Cursor, Some(target))
        }
        Some("deck") if params.get("at").is_none() => (Leader::Deck, None),
        _ => return Err(bad(ID, "choose cursor with an optional position, or deck with its own position")),
    };
    e.deck.start(device.to_owned(), leader, target, clock, None)?;
    Ok(json!({"state":"synchronizing", "leader":leader}))
}

fn deck_rehearse(e: &mut Engine, params: &Value) -> Result<Value> {
    use crate::deck::{DeckClock, Leader, Rehearsal};
    const ID: &str = "transport.deck_rehearse";
    let device = deck_device(ID, params)?;
    require_stopped_deck_host(e, ID)?;
    let channels = rehearsal_channels(params).ok_or_else(|| bad(ID, "select at least one deck channel from 1 to 64"))?;
    let s = e.session();
    let clock = DeckClock::from(s);
    let start = position_param(e, ID, params, "start")?.unwrap_or(s.edit.selection.start);
    let end = position_param(e, ID, params, "end")?.unwrap_or(s.edit.selection.end);
    let error = || bad(ID, "choose a rehearsal range containing at least one full frame within the local timeline");
    let (start, start_at) = clock.rehearsal_boundary(start, true).ok_or_else(error)?;
    let (end, end_at) = clock.rehearsal_boundary(end, false).filter(|(_, at)| *at > start_at).ok_or_else(error)?;
    let plan = Rehearsal { end: end.clone(), end_at, channels };
    let channel_numbers = plan.channel_numbers();
    e.deck.start(device.to_owned(), Leader::Cursor, Some(start.clone()), clock, Some(plan))?;
    Ok(json!({"state":"synchronizing","start":start,"end":end,"channels":channel_numbers}))
}

fn rehearsal_channels(params: &Value) -> Option<u64> {
    let channels = params.get("channels")?.as_array()?;
    let mask = channels.iter().try_fold(0, |mask, channel| {
        let channel = channel.as_u64().filter(|channel| (1..=64).contains(channel))?;
        Some(mask | (1u64 << (channel - 1)))
    })?;
    (mask != 0).then_some(mask)
}

fn require_stopped_deck_host(e: &Engine, id: &str) -> Result<()> {
    require_online_serial(e, id)?;
    if e.transport.playing || e.transport.recording || e.online_timecode_configured() {
        return Err(bad(id, "stop the local transport and turn off online MIDI Timecode before starting deck playback"));
    }
    Ok(())
}

fn require_online_serial(e: &Engine, id: &str) -> Result<()> {
    if serial_deck_online(e.session()) { Ok(()) } else { Err(bad(id, "the serial deck is offline")) }
}

fn deck_servo_preroll(e: &mut Engine, params: &Value) -> Result<Value> {
    const ID: &str = "setup.deck_servo_preroll";
    let device = deck_device(ID, params)?;
    if let Some(frames) = params.get("frames") {
        let frames = frames.as_u64().and_then(|value| u32::try_from(value).ok()).ok_or_else(|| bad(ID, "frames must be a nonnegative integer"))?;
        e.deck.set_servo_preroll(device, frames);
    }
    Ok(json!({"frames":e.deck_servo_preroll(device)}))
}

fn deck_transport_role(e: &mut Engine, params: &Value) -> Result<Value> {
    const ID: &str = "setup.deck_transport_role";
    match params.get("role").map(Value::as_str) {
        None => {}
        Some(Some("local")) => e.use_local_deck_transport(),
        Some(Some("remote")) => {
            require_stopped_deck_host(e, ID)?;
            e.deck.follow_remote(deck_device(ID, params)?.to_owned())?;
        }
        _ => return Err(bad(ID, "choose a local or remote deck transport role")),
    }
    Ok(json!(e.deck_remote_status()))
}

fn deck_remote_arm(e: &mut Engine, params: &Value) -> Result<Value> {
    if let Some(ignore) = params.get("ignore") {
        let ignore = ignore.as_bool().ok_or_else(|| bad("setup.deck_remote_arm", "ignore must be true or false"))?;
        e.deck.set_allow_remote_arm(!ignore);
    }
    Ok(json!({"ignore":e.deck_ignores_remote_arm()}))
}

fn deck_auto_edit(e: &mut Engine, p: &Value) -> Result<Value> {
    if let Some(enabled) = p.get("enabled") {
        let enabled = enabled.as_bool().ok_or_else(|| bad("setup.deck_auto_edit", "enabled must be true or false"))?;
        if enabled {
            require_online_serial(e, "setup.deck_auto_edit")?;
        }
        e.deck.set_allow_auto_edit(enabled);
        e.transport_requests.retain(|request| !matches!(request, TransportRequest::RemoteAutoEdit { .. }));
    }
    Ok(json!({"enabled":e.deck_auto_edit_enabled(),"state":e.deck_auto_edit_status()}))
}

fn deck_device<'a>(id: &str, params: &'a Value) -> Result<&'a Path> {
    params
        .get("device")
        .and_then(Value::as_str)
        .map(Path::new)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| bad(id, "choose an absolute serial device path"))
}

fn queue_deck_cue(e: &mut Engine, id: &str, device: &Path, frame: i64) -> Result<String> {
    require_online_serial(e, id)?;
    let rate = e.session().frame_rate;
    let label = Timecode::from_frames(frame, rate);
    if label.negative || label.hours >= 24 {
        return Err(bad(id, "cue timecode must lie within one day"));
    }
    let requested = label.format(rate);
    e.deck.cue(device.to_owned(), requested.clone(), rate)?;
    Ok(requested)
}

#[cfg(all(test, target_os = "linux"))]
mod tests_deck;

#[cfg(test)]
mod tests {
    use super::*;
    use soundcraft_model::SessionPosition;
    use soundcraft_time::TimeFormat;

    #[test]
    fn audible_navigation_auditions_the_traversed_span_and_silent_navigation_only_locates() {
        let mut e = Engine::default();
        e.session_mut().edit.selection = soundcraft_time::Range::point(48_000);
        e.transport_requests.clear();
        let silent = e.execute("transport.fast_forward", &json!({"seconds": 1})).unwrap();
        assert_eq!(silent["at"], 96_000);
        assert!(silent.get("audition").is_none());
        assert!(matches!(e.transport_requests.as_slice(), [TransportRequest::Locate(96_000)]));

        e.execute("options.audio_during_fast_forward", &json!({"value": true})).unwrap();
        e.transport_requests.clear();
        e.session_mut().edit.selection = soundcraft_time::Range::point(48_000);
        let audible = e.execute("transport.fast_forward", &json!({"seconds": 1})).unwrap();
        assert_eq!(audible["audition"], true);
        assert!(matches!(e.transport_requests.as_slice(), [TransportRequest::AuditionRange { from: 48_000, to: 96_000 }]));

        e.transport_requests.clear();
        e.session_mut().edit.selection = soundcraft_time::Range::point(96_000);
        let back = e.execute("transport.rewind", &json!({"seconds": 1})).unwrap();
        assert_eq!(back["at"], 48_000);
        assert!(matches!(e.transport_requests.as_slice(), [TransportRequest::AuditionRange { from: 48_000, to: 96_000 }]));
    }

    #[test]
    fn prepare_and_cancel_queue_requests_and_roll_sides_toggle_independently() {
        let mut e = Engine::default();
        assert_eq!(e.execute("options.pre_roll_enabled", &json!({"value": true})).unwrap(), json!({"enabled": true}));
        assert_eq!(e.execute("options.post_roll_enabled", &json!({"value": true})).unwrap(), json!({"enabled": true}));
        assert_eq!(e.execute("options.pre_roll_enabled", &json!({"value": false})).unwrap(), json!({"enabled": false}));
        assert!(!e.session().edit.flag("options.post_roll_disabled"), "the other side keeps its setting");
        assert_eq!(e.execute("options.post_roll_enabled", &json!({})).unwrap(), json!({"enabled": false}), "omitting the value toggles");
        assert_eq!(e.execute("options.post_roll_enabled", &json!({})).unwrap(), json!({"enabled": true}));
        assert!(e.session().edit.flag("options.pre_roll_disabled"));

        e.execute("transport.prepare_record", &json!({})).unwrap();
        assert!(e.session().edit.flag("transport.prepare_only"));
        assert!(matches!(e.transport_requests.as_slice(), [TransportRequest::Record]));

        e.transport.recording = true;
        e.transport_requests.clear();
        e.execute("transport.cancel_record", &json!({})).unwrap();
        assert!(e.session().edit.flag("transport.cancel_take"));
        assert!(matches!(e.transport_requests.as_slice(), [TransportRequest::Stop]));
        e.transport.recording = false;
        assert!(e.execute("transport.cancel_record", &json!({})).is_err(), "a second cancel has no take to discard");
    }

    #[test]
    fn a_saved_two_bar_step_preserves_the_beat_across_a_tempo_change() {
        let mut e = Engine::default();
        assert_eq!(e.execute("transport.step", &json!({})).unwrap(), json!({"seconds": 1.0}));
        e.execute("event.tempo", &json!({"at": 96_000, "bpm": 60})).unwrap();
        e.execute("transport.step", &json!({"bars": 2})).unwrap();
        let saved = e.session().to_json().unwrap();
        e.replace_session(soundcraft_model::Session::from_json(&saved).unwrap());
        let original_map = e.session().tempo.clone();
        let from = e.execute("transport.locate", &json!({"at": "bars_beats:1|3|0"})).unwrap();
        assert_eq!(from["at"], 48_000);
        let forward = e.execute("transport.fast_forward", &json!({})).unwrap()["at"].as_i64().unwrap();
        assert_eq!(forward, 384_000);
        assert_eq!(e.session().format_timeline_position(forward, TimeFormat::BarsBeats), "3| 3| 000");
        assert_eq!(e.execute("transport.rewind", &json!({})).unwrap()["at"], 48_000);
        assert_eq!(e.execute("transport.fast_forward", &json!({"seconds": 1})).unwrap()["at"], 96_000);
        assert_eq!(e.execute("transport.step", &json!({})).unwrap(), json!({"bars": 2}));
        assert_eq!(e.session().tempo, original_map);
    }
}
