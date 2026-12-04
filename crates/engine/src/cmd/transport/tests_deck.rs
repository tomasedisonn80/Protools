use crate::{Engine, TransportRequest};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use serde_json::{Value, json};
use soundcraft_time::{FrameRate, Range};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

fn terminals() -> (String, File, File) {
    let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
    grantpt(&master).unwrap();
    unlockpt(&master).unwrap();
    let device = ptsname(&master, Vec::new()).unwrap().into_string().unwrap();
    let slave = OpenOptions::new().read(true).write(true).open(&device).unwrap();
    (device, File::from(master), slave)
}

/// A separate deck implementation on a fresh host PTY, with literal wire replies.
struct DeckEmulator {
    device: String,
    command: Receiver<String>,
    master: JoinHandle<BufReader<File>>,
    _slave: File,
}

impl DeckEmulator {
    fn replying(wire: &'static str) -> Self {
        let (device, master, slave) = terminals();
        let (sent, command) = mpsc::sync_channel(1);
        let master = thread::spawn(move || {
            let mut deck = BufReader::new(master);
            let mut command = String::new();
            deck.read_line(&mut command).unwrap();
            deck.get_mut().write_all(wire.as_bytes()).unwrap();
            sent.send(command).unwrap();
            // Keep the emulated deck open until the controller receives the result.
            deck
        });
        Self { device, command, master, _slave: slave }
    }

    fn verify(self, engine: &mut Engine, expected_wire: &str) -> Value {
        assert_eq!(self.command.recv_timeout(Duration::from_secs(10)).unwrap(), expected_wire);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let reply = engine.execute("transport.deck_status", &json!({})).unwrap();
            if reply["state"] != "pending" {
                drop(self.master.join().unwrap());
                return reply;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(2));
        }
    }
}

#[test]
fn serial_deck_cue_requires_ack_and_reports_the_returned_position_without_recording() {
    let mut engine = Engine::default();
    engine.session_mut().frame_rate = FrameRate::Fps25;
    engine.session_mut().timecode_start = 48_000;
    let selection = Range::new(96_000, 120_000);
    engine.session_mut().edit.selection = selection;
    let local = engine.transport;
    for (wire, expected) in [
        ("ACK\nPOSITION 00:00:03:01\n", json!({"state":"cued","acknowledged":true,"requested":"00:00:03:00","position":"00:00:03:01"})),
        ("POSITION 00:00:03:01\n", json!({"state":"failed","acknowledged":false,"requested":"00:00:03:00","reason":"invalid_reply"})),
    ] {
        let deck = DeckEmulator::replying(wire);
        let accepted = engine.execute("transport.deck_locate", &json!({"device":deck.device})).unwrap();
        assert_eq!(accepted, json!({"state":"pending","requested":"00:00:03:00"}));
        assert_eq!(deck.verify(&mut engine, "CUE 00:00:03:00\n"), expected);
        assert_eq!(engine.session().edit.selection, selection);
        assert_eq!(engine.transport, local);
        assert!(engine.transport_requests.is_empty());
    }
    engine.execute("transport.locate", &json!({"at":24_000})).unwrap();
    assert_eq!(engine.transport_requests, [TransportRequest::Locate(24_000)]);
}

#[test]
fn deck_servo_preroll_adds_to_local_preroll_without_moving_edit_boundaries() {
    let mut engine = Engine::default();
    engine.session_mut().frame_rate = FrameRate::Fps25;
    engine.session_mut().timecode_start = 48_000;
    let selection = Range::new(192_000, 240_000);
    engine.session_mut().edit.selection = selection;
    engine.execute("options.pre_roll", &json!({"length":38_400})).unwrap();
    let local = engine.transport;
    let configured_deck = DeckEmulator::replying("ACK\nPOSITION 00:00:03:00\n");
    let other_deck = DeckEmulator::replying("ACK\nPOSITION 00:00:04:05\n");
    let configured = &configured_deck.device;
    let other = &other_deck.device;
    assert_eq!(engine.execute("setup.deck_servo_preroll", &json!({"device":configured,"frames":30})).unwrap(), json!({"frames":30}));
    assert_eq!(engine.execute("setup.deck_servo_preroll", &json!({"device":other})).unwrap(), json!({"frames":0}));
    engine.execute("options.pre_post_roll", &json!({"value":true})).unwrap();
    let queued = engine.execute("transport.deck_preroll", &json!({"device":configured})).unwrap();
    assert_eq!(
        queued,
        json!({"state":"pending","requested":"00:00:03:00","edit_at":192_000,"local_preroll_samples":38_400,"deck_preroll_frames":30})
    );
    assert_eq!(configured_deck.verify(&mut engine, "CUE 00:00:03:00\n")["position"], "00:00:03:00");
    let queued = engine.execute("transport.deck_preroll", &json!({"device":other})).unwrap();
    assert_eq!(queued["deck_preroll_frames"], 0);
    assert_eq!(other_deck.verify(&mut engine, "CUE 00:00:04:05\n")["position"], "00:00:04:05");
    assert_eq!(engine.session().edit.selection, selection);
    assert_eq!(engine.session().edit.pre_roll, 38_400);
    assert_eq!(engine.transport, local);
    assert!(engine.transport_requests.is_empty());
}

#[test]
fn deck_playback_honors_both_leaders_and_waits_for_both_acknowledgments() {
    for (leader, initial, position, at) in [("cursor", "CUE 00:00:03:00\n", "00:00:03:00", 96_000), ("deck", "WHERE\n", "00:00:04:00", 144_000)] {
        let (device, master, _slave) = terminals();
        let (out, commands) = mpsc::sync_channel(2);
        let (reply, replies) = mpsc::sync_channel::<String>(2);
        let emulator = thread::spawn(move || {
            let mut deck = BufReader::new(master);
            for _ in 0..2 {
                let mut line = String::new();
                deck.read_line(&mut line).unwrap();
                out.send(line).unwrap();
                let response = replies.recv_timeout(Duration::from_secs(10)).unwrap();
                deck.get_mut().write_all(response.as_bytes()).unwrap();
            }
            deck
        });
        let mut engine = Engine::default();
        engine.session_mut().frame_rate = FrameRate::Fps25;
        engine.session_mut().timecode_start = 48_000;
        engine.session_mut().edit.selection = Range::point(96_000);
        engine.transport.position = 96_000;
        engine.execute("transport.deck_play", &json!({"device":device,"leader":leader})).unwrap();
        assert_eq!(commands.recv_timeout(Duration::from_secs(10)).unwrap(), initial);
        engine.advance_deck_transport(true);
        assert!(engine.transport_requests.is_empty());
        assert_eq!(engine.transport.position, 96_000);

        reply.send(format!("ACK\nPOSITION {position}\n")).unwrap();
        wait_for_host_request(&mut engine, TransportRequest::Locate(at));
        assert!(commands.recv_timeout(Duration::from_millis(35)).is_err());
        engine.transport.position = at; // The transport host applies the locate.
        engine.advance_deck_transport(true);
        assert_eq!(commands.recv_timeout(Duration::from_secs(10)).unwrap(), "PLAY\n");
        assert!(!engine.transport.playing);
        assert!(engine.transport_requests.is_empty());

        reply.send("ACK\n".into()).unwrap();
        wait_for_host_request(&mut engine, TransportRequest::DeckPlay(at));
        assert_eq!(engine.execute("transport.deck_status", &json!({})).unwrap(), json!({"state":"playing","position":position}));
        assert!(!engine.transport.recording);
        drop(emulator.join().unwrap());
    }
}

fn wait_for_host_request(engine: &mut Engine, expected: TransportRequest) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while engine.transport_requests.is_empty() {
        engine.advance_deck_transport(true);
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(std::mem::take(&mut engine.transport_requests), [expected]);
}
