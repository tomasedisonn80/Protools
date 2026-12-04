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
fn taking_either_external_machine_offline_leaves_the_other_available() {
    let mut engine = Engine::default();
    engine.session_mut().frame_rate = FrameRate::Fps25;
    let deck = DeckEmulator::replying("ACK\nPOSITION 00:00:01:00\n");
    engine.execute("setup.midi_machine_control_output", &json!({"destination":"Deck MIDI bus","device_id":19})).unwrap();
    assert_eq!(engine.execute("setup.external_machine_endpoints", &json!({"serial":false})).unwrap(), json!({"serial":false,"mmc":true}));
    assert!(engine.execute("transport.deck_locate", &json!({"device":deck.device,"at":48_000})).is_err());
    assert!(deck.command.recv_timeout(Duration::from_millis(35)).is_err());
    engine.execute("transport.mmc_send", &json!({"action":"play"})).unwrap();
    let [TransportRequest::MidiMachineControl { destination, device, play }] = engine.transport_requests.as_slice() else {
        panic!("the enabled MMC machine must receive Play");
    };
    assert_eq!((destination.as_str(), *device, *play), ("Deck MIDI bus", 19, true));

    assert_eq!(engine.execute("setup.external_machine_endpoints", &json!({"serial":true,"mmc":false})).unwrap(), json!({"serial":true,"mmc":false}));
    assert!(engine.transport_requests.is_empty(), "a newly disabled endpoint discards an undelivered command");
    assert!(engine.execute("transport.mmc_send", &json!({"action":"stop"})).is_err());
    engine.execute("transport.deck_locate", &json!({"device":deck.device,"at":48_000})).unwrap();
    assert_eq!(deck.verify(&mut engine, "CUE 00:00:01:00\n")["position"], "00:00:01:00");
    assert!(engine.transport_requests.is_empty());

    engine.execute("setup.external_machine_endpoints", &json!({"mmc":true})).unwrap();
    let resumed = engine.execute("transport.mmc_send", &json!({"action":"stop"})).unwrap();
    assert_eq!(resumed["destination"], "Deck MIDI bus");
    assert_eq!(resumed["device_id"], 19);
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
        wait_for_host_request(&mut engine, TransportRequest::DeckPlay { from: at, end: None });
        assert_eq!(engine.execute("transport.deck_status", &json!({})).unwrap(), json!({"state":"playing","position":position}));
        assert!(!engine.transport.recording);
        drop(emulator.join().unwrap());
    }
}

#[test]
fn deck_rehearsal_monitors_only_selected_channels_for_the_bounded_range_without_recording() {
    let (device, master, _slave) = terminals();
    let (out, commands) = mpsc::sync_channel(2);
    let deck = thread::spawn(move || {
        let mut serial = BufReader::new(master);
        let mut line = String::new();
        serial.read_line(&mut line).unwrap();
        out.send(line).unwrap();
        serial.get_mut().write_all(b"ACK\nPOSITION 00:00:03:00\n").unwrap();
        let mut line = String::new();
        serial.read_line(&mut line).unwrap();
        let fields: Vec<_> = line.split_whitespace().collect();
        assert_eq!(&fields[..2], &["REHEARSE", "00:00:03:04"]);
        let mask = u64::from_str_radix(fields[2], 16).unwrap();
        out.send(line).unwrap();
        serial.get_mut().write_all(b"ACK\n").unwrap();

        // The emulated deck's monitor consumes four original input frames. Its
        // independent recording medium is separate from monitor routing.
        let medium = vec![vec![21, 22, 23]; 6];
        let inputs = [[1, 2, 3], [4, 5, 6], [7, 8, 9], [10, 11, 12], [13, 14, 15]];
        let monitor: Vec<Vec<_>> = inputs[..4]
            .iter()
            .map(|frame| frame.iter().enumerate().filter(|(ch, _)| mask & (1 << ch) != 0).map(|(_, &sample)| sample).collect())
            .collect();
        (medium, monitor, serial)
    });
    let mut engine = Engine::default();
    engine.session_mut().frame_rate = FrameRate::Fps25;
    engine.session_mut().timecode_start = 48_000;
    let selection = Range::new(96_000, 103_680);
    engine.session_mut().edit.selection = selection;
    engine.transport.position = 48_000;
    assert!(engine.execute("transport.deck_rehearse", &json!({"device":device,"channels":[]})).is_err());
    let start = engine.execute("transport.deck_rehearse", &json!({"device":device,"channels":[3,1]})).unwrap();
    assert_eq!(start, json!({"state":"synchronizing","start":"00:00:03:00","end":"00:00:03:04","channels":[1,3]}));
    assert_eq!(commands.recv_timeout(Duration::from_secs(10)).unwrap(), "CUE 00:00:03:00\n");
    wait_for_host_request(&mut engine, TransportRequest::Locate(96_000));
    engine.transport.position = 96_000;
    engine.advance_deck_transport(true);
    assert_eq!(commands.recv_timeout(Duration::from_secs(10)).unwrap(), "REHEARSE 00:00:03:04 0000000000000005\n");
    wait_for_host_request(&mut engine, TransportRequest::DeckPlay { from: 96_000, end: Some(103_680) });
    assert_eq!(engine.session().edit.selection, selection);
    assert!(!engine.transport.recording);
    let (medium, monitor, _serial) = deck.join().unwrap();
    assert_eq!(medium, vec![vec![21, 22, 23]; 6]);
    assert_eq!(monitor, vec![vec![1, 3], vec![4, 6], vec![7, 9], vec![10, 12]]);
}

#[test]
fn a_cancelled_deck_exchange_retires_before_the_port_can_be_reused() {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};

    let (device, master, _slave) = terminals();
    let (out, commands) = mpsc::sync_channel(1);
    let (reply, respond) = mpsc::sync_channel(1);
    let emulator = thread::spawn(move || {
        let mut deck = BufReader::new(master);
        let mut command = String::new();
        deck.read_line(&mut command).unwrap();
        out.send(command).unwrap();
        respond.recv_timeout(Duration::from_secs(10)).unwrap();
        deck.get_mut().write_all(b"ACK\nPOSITION 00:00:04:00\n").unwrap();
        deck
    });
    let mut engine = Engine::default();
    engine.session_mut().frame_rate = FrameRate::Fps25;
    engine.execute("transport.deck_play", &json!({"device":device,"leader":"deck"})).unwrap();
    assert_eq!(commands.recv_timeout(Duration::from_secs(10)).unwrap(), "WHERE\n");
    engine.cancel_deck_transport();
    assert!(engine.execute("transport.deck_locate", &json!({"device":device,"at":96_000})).is_err());

    reply.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while engine.deck_transport_pending() {
        engine.advance_deck_transport(true);
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(2));
    }
    assert!(engine.transport_requests.is_empty());
    let serial = emulator.join().unwrap();
    assert!(serial.buffer().is_empty());
    let mut wait = [PollFd::new(serial.get_ref(), PollFlags::IN)];
    assert_eq!(poll(&mut wait, Some(&Timespec { tv_sec: 0, tv_nsec: 10_000_000 })).unwrap(), 0);
}

#[test]
fn deck_follow_only_uses_remote_play_and_stop_while_connected() {
    use crate::deck::{RemoteAction, RemoteStatus};
    use rustix::termios::{self, OptionalActions};

    let (device, master, slave) = terminals();
    let mut settings = termios::tcgetattr(&slave).unwrap();
    settings.make_raw();
    termios::tcsetattr(&slave, OptionalActions::Now, &settings).unwrap();
    let mut deck = BufReader::new(master);
    let mut engine = Engine::default();
    deck.get_mut().write_all(b"PLAY\n").unwrap();
    engine.advance_deck_transport(true);
    assert!(engine.transport_requests.is_empty(), "local mode ignores unsolicited remote transport");

    let status = engine.execute("setup.deck_transport_role", &json!({"role":"remote","device":device})).unwrap();
    assert_eq!(status, json!({"state":"connecting"}));
    assert_eq!(read_wire(&mut deck), "FOLLOW\n");
    deck.get_mut().write_all(b"ACK\nPL").unwrap();
    engine.advance_deck_transport(true);
    assert!(engine.transport_requests.is_empty());
    deck.get_mut().write_all(b"AY\n").unwrap();
    wait_for_host_request(&mut engine, TransportRequest::RemoteDeck(RemoteAction::Play));
    deck.get_mut().write_all(b"RECORD\nSTOP\n").unwrap();
    wait_for_host_request(&mut engine, TransportRequest::RemoteDeck(RemoteAction::Stop));
    assert!(!engine.transport.recording);

    deck.get_mut().write_all(b"PLAY\n").unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while engine.transport_requests.is_empty() {
        engine.advance_deck_transport(true);
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(2));
    }
    engine.execute("setup.deck_transport_role", &json!({"role":"local"})).unwrap();
    assert!(engine.transport_requests.is_empty(), "going local discards events not yet applied by the host");
    deck.get_mut().write_all(b"STOP\n").unwrap();
    assert_eq!(read_wire(&mut deck), "UNFOLLOW\n");
    let deadline = Instant::now() + Duration::from_secs(1);
    while engine.deck_remote_connected() {
        engine.advance_deck_transport(true);
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(2));
    }
    assert!(matches!(engine.deck_remote_status(), RemoteStatus::Local));
    assert!(engine.transport_requests.is_empty());
}

#[test]
fn deck_channel_profile_arms_only_requested_mapped_channels_and_never_records() {
    use soundcraft_model::{ChannelFormat, Session, TrackKind};
    let (device, master, _slave) = terminals();
    let (records, updates) = mpsc::sync_channel(2);
    let emulator = thread::spawn(move || {
        let mut deck = BufReader::new(master);
        let mut armed = 1u64 << 8 | 1 << 2;
        for _ in 0..2 {
            let mut line = String::new();
            deck.read_line(&mut line).unwrap();
            let fields: Vec<_> = line.split_whitespace().collect();
            assert_eq!(fields[0], "ARM");
            let mask = u64::from_str_radix(fields[2], 16).unwrap();
            match fields[1] {
                "1" => armed |= mask,
                "0" => armed &= !mask,
                unexpected => panic!("expected an arm value, got {unexpected}"),
            }
            deck.get_mut().write_all(b"ACK\n").unwrap();
            records.send((line, armed)).unwrap();
        }
        deck
    });

    let mut engine = Engine::default();
    let a = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Dialogue"));
    let b = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Music"));
    let unmapped = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Effects"));
    for (name, track, channel) in [("Mix deck", a, 2), ("Mix deck", b, 9), ("Alternate", a, 4), ("Alternate", b, 12)] {
        engine.execute("setup.deck_channel_profile", &json!({"name":name,"track":track,"channel":channel})).unwrap();
    }
    assert!(engine.execute("setup.deck_channel_profile", &json!({"name":"Mix deck","track":b,"channel":2})).is_err());
    engine.execute("setup.deck_channel_profile", &json!({"select":"Mix deck"})).unwrap();
    let serialized = engine.session().to_json().unwrap();
    let mut engine = Engine::new(Session::from_json(&serialized).unwrap());
    assert_eq!(engine.execute("setup.deck_channel_profile", &json!({})).unwrap()["selected"], "Mix deck");
    assert!(engine.execute("transport.deck_arm", &json!({"device":device,"tracks":[a,unmapped],"value":true})).is_err());
    assert!(engine.execute("transport.deck_arm", &json!({"device":device,"tracks":true,"value":true})).is_err());

    for (track, value, channel, wire, armed) in
        [(a, true, 2, "ARM 1 0000000000000002\n", 1 << 8 | 1 << 2 | 1 << 1), (b, false, 9, "ARM 0 0000000000000100\n", 1 << 2 | 1 << 1)]
    {
        let pending = engine.execute("transport.deck_arm", &json!({"device":device,"tracks":[track],"value":value})).unwrap();
        assert_eq!(pending, json!({"state":"arm_pending","armed":value,"channels":[channel]}));
        assert_eq!(updates.recv_timeout(Duration::from_secs(3)).unwrap(), (wire.into(), armed));
        let deadline = Instant::now() + Duration::from_secs(3);
        let acknowledged = loop {
            let status = engine.execute("transport.deck_status", &json!({})).unwrap();
            if status["state"] != "arm_pending" {
                break status;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(2));
        };
        assert_eq!(acknowledged, json!({"state":"arm_acknowledged","armed":value,"channels":[channel]}));
        assert!(!engine.transport.recording && !engine.transport.playing);
        assert!(engine.transport_requests.is_empty());
        assert!(!engine.session().track(track).unwrap().mixer.record_arm);
    }
    drop(emulator.join().unwrap());
}

#[test]
fn protected_remote_deck_arm_requests_leave_local_record_enables_available() {
    use crate::deck::RemoteAction;
    use soundcraft_model::{ChannelFormat, TrackKind};
    let (device, master, _slave) = terminals();
    let mut deck = BufReader::new(master);
    let mut engine = Engine::default();
    let a = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Voice"));
    let b = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Tone"));
    let c = engine.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Local only"));
    for (track, channel) in [(a, 2), (b, 9)] {
        engine.execute("setup.deck_channel_profile", &json!({"name":"Input profile","track":track,"channel":channel})).unwrap();
    }
    engine.execute("setup.deck_channel_profile", &json!({"select":"Input profile"})).unwrap();
    engine.execute("setup.deck_transport_role", &json!({"role":"remote","device":device})).unwrap();
    assert_eq!(read_wire(&mut deck), "FOLLOW\n");
    assert_eq!(engine.execute("setup.deck_remote_arm", &json!({})).unwrap(), json!({"ignore":true}));
    deck.get_mut().write_all(b"ACK\n").unwrap();
    for track in [b, c] {
        engine.execute("mix.record_arm", &json!({"track":track,"value":true})).unwrap();
    }
    let original = engine.transport;
    let states = |e: &Engine| [a, b, c].map(|track| e.session().track(track).unwrap().mixer.record_arm);
    // STOP is an explicit wire barrier. It is drained by the fixture's stopped host.
    // Every ARM request must produce no independently queued transport action.
    let mut request = |engine: &mut Engine, command: &[u8]| {
        deck.get_mut().write_all(command).unwrap();
        deck.get_mut().write_all(b"STOP\n").unwrap();
        wait_for_host_request(engine, TransportRequest::RemoteDeck(RemoteAction::Stop));
        assert_eq!(engine.transport, original);
    };
    request(&mut engine, b"ARM 1 8000000000000002\n");
    assert_eq!(states(&engine), [false, true, true]);

    engine.execute("setup.deck_remote_arm", &json!({"ignore":false})).unwrap();
    request(&mut engine, b"ARM 1 8000000000000002\n");
    assert_eq!(states(&engine), [true, true, true]);
    request(&mut engine, b"ARM 0 0000000000000100\n");
    assert_eq!(states(&engine), [true, false, true]);
    engine.execute("mix.record_arm", &json!({"track":a,"value":false})).unwrap();
    assert_eq!(states(&engine), [false, false, true]);

    engine.execute("setup.deck_remote_arm", &json!({"ignore":true})).unwrap();
    request(&mut engine, b"ARM 1 0000000000000100\n");
    assert_eq!(states(&engine), [false, false, true]);
    assert!(!engine.transport.recording);
    engine.use_local_deck_transport();
    assert_eq!(read_wire(&mut deck), "UNFOLLOW\n");
}

fn read_wire(deck: &mut BufReader<File>) -> String {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    if deck.buffer().is_empty() {
        let mut wait = [PollFd::new(deck.get_ref(), PollFlags::IN)];
        assert_eq!(poll(&mut wait, Some(&Timespec { tv_sec: 3, tv_nsec: 0 })).unwrap(), 1);
    }
    let mut line = String::new();
    deck.read_line(&mut line).unwrap();
    line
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
