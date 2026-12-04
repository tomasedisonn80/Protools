//! Transport commands. They update the session's stopped playhead and queue requests for the
//! host's audio engine (which may be absent when headless).
use super::{CommandSpec, always, bad, f64_or, position_param};

use crate::{Engine, Result, TransportRequest, cmd};
use serde_json::{Value, json};
use soundcraft_model::{Session, TransportStep};
use soundcraft_time::{BarBeat, MAX_POSITION, Range, Samples, TICKS_PER_QUARTER, Timecode};
use std::path::Path;

const PLAYBACK_START: &str = "transport.dynamic_start";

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

pub fn specs() -> Vec<CommandSpec> {
    vec![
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
        cmd!(noundo "options.midi_wait_for_note", "Record on First MIDI Note", [], None,
            "{value?: bool} (toggles when omitted) — start a stopped MIDI record pass on its first accepted note", always,
            |e, p| super::more_util::toggle_flag(e, p, "options.midi_wait_for_note")),
        cmd!(noundo "transport.pause", "Pause", [], None, "{}", always, |e, _| { e.transport_requests.push(TransportRequest::Pause); Ok(json!({})) }),
        cmd!(noundo "transport.half_speed", "Half-Speed Playback", [], Some("Shift+Space"), "{}", always, |e, _| { e.transport_requests.push(TransportRequest::HalfSpeed); Ok(json!({})) }),
        cmd!(noundo "transport.play_selection", "Play Edit", ["Edit", "Selection"], Some("Alt+["), "{}", always, |e, _| { e.transport_requests.push(TransportRequest::PlaySelection); Ok(json!({})) }),
        cmd!(noundo "transport.rtz", "Return to Zero", [], Some("Home"), "{}", always, |e, _| locate(e, 0)),
        cmd!(noundo "transport.go_to_end", "Go to End", [], Some("End"), "{}", always, |e, _| { let end = e.session().content_end(); locate(e, end) }),
        cmd!(noundo "transport.step", "Back/Forward Amount", [], None, "{seconds? | bars? | quarter_notes?} — get or set the saved transport step", always, transport_step),
        cmd!(noundo "transport.rewind", "Rewind", [], None, "{seconds? | bars? | quarter_notes?} — defaults to the saved transport step", always, |e, p| {
            jump(e, p, "transport.rewind", -1)
        }),
        cmd!(noundo "transport.fast_forward", "Fast Forward", [], None, "{seconds? | bars? | quarter_notes?} — defaults to the saved transport step", always, |e, p| {
            jump(e, p, "transport.fast_forward", 1)
        }),
        cmd!(noundo "transport.locate", "Locate", [], None, "{at: position}", always, |e, p| {
            let at = position_param(e, "transport.locate", p, "at")?.ok_or_else(|| bad("transport.locate", "`at` required"))?;
            locate(e, at.max(0))
        }),
        cmd!(noundo "transport.deck_locate", "Cue External Deck", [], None, "{device: absolute serial device path, at?: position} — defaults to the edit insertion", always, deck_locate),
        cmd!(noundo "transport.deck_status", "External Deck Status", [], None, "{}", always, |e, _| Ok(json!(e.deck_status()))),
        cmd!(noundo "transport.status", "Transport Status", [], None, "{}", always, |e, _| Ok(json!(e.transport))),
    ]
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
    let device = params
        .get("device")
        .and_then(Value::as_str)
        .map(Path::new)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| bad(ID, "choose an absolute serial device path"))?;
    let s = e.session();
    let at = position_param(e, ID, params, "at")?.unwrap_or(s.edit.selection.start);
    let label = Timecode::from_samples(at.saturating_add(s.timecode_start), s.frame_rate, s.sample_rate);
    if label.negative || label.hours >= 24 {
        return Err(bad(ID, "cue timecode must lie within one day"));
    }
    let requested = label.format(s.frame_rate);
    e.deck.cue(device.to_owned(), requested.clone(), s.frame_rate)?;
    Ok(json!({"state":"pending", "requested":requested}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use soundcraft_model::SessionPosition;
    use soundcraft_time::TimeFormat;

    #[cfg(target_os = "linux")]
    #[test]
    fn serial_deck_cue_requires_ack_and_reports_the_returned_position_without_recording() {
        use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
        use std::fs::{File, OpenOptions};
        use std::io::{BufRead, BufReader, Write};
        use std::thread;
        use std::time::{Duration, Instant};

        let mut e = Engine::default();
        e.session_mut().frame_rate = soundcraft_time::FrameRate::Fps25;
        e.session_mut().timecode_start = 48_000;
        let selection = soundcraft_time::Range::new(96_000, 120_000);
        e.session_mut().edit.selection = selection;
        let local = e.transport;
        for (wire, expected) in [
            ("ACK\nPOSITION 00:00:03:01\n", json!({"state":"cued","acknowledged":true,"requested":"00:00:03:00","position":"00:00:03:01"})),
            ("POSITION 00:00:03:01\n", json!({"state":"failed","acknowledged":false,"requested":"00:00:03:00","reason":"invalid_reply"})),
        ] {
            // A fresh host PTY and a separate deck implementation with literal wire messages.
            let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
            grantpt(&master).unwrap();
            unlockpt(&master).unwrap();
            let name = ptsname(&master, Vec::new()).unwrap().into_string().unwrap();
            let slave = OpenOptions::new().read(true).write(true).open(&name).unwrap();
            let (sent, bytes) = std::sync::mpsc::sync_channel(1);
            let join = thread::spawn(move || {
                let mut deck = BufReader::new(File::from(master));
                let mut command = String::new();
                deck.read_line(&mut command).unwrap();
                deck.get_mut().write_all(wire.as_bytes()).unwrap();
                sent.send(command).unwrap();
                // Keep the emulated deck open until the controller receives the result.
                deck
            });
            let accepted = e.execute("transport.deck_locate", &json!({"device":name})).unwrap();
            assert_eq!(accepted, json!({"state":"pending","requested":"00:00:03:00"}));
            assert_eq!(bytes.recv_timeout(Duration::from_secs(10)).unwrap(), "CUE 00:00:03:00\n");
            let deadline = Instant::now() + Duration::from_secs(10);
            let result = loop {
                let reply = e.execute("transport.deck_status", &json!({})).unwrap();
                if reply["state"] != "pending" {
                    break reply;
                }
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(2));
            };
            assert_eq!(result, expected);
            assert_eq!(e.session().edit.selection, selection);
            assert_eq!(e.transport, local);
            assert!(e.transport_requests.is_empty());
            drop(join.join().unwrap());
            drop(slave);
        }
        e.execute("transport.locate", &json!({"at":24_000})).unwrap();
        assert_eq!(e.transport_requests, [TransportRequest::Locate(24_000)]);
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
