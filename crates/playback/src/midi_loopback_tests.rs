use crate::Player;
use serde_json::json;
use soundcraft_engine::Engine;
use soundcraft_midi::{Note, Sequence};
use soundcraft_model::{ChannelFormat, Clip, MidiProgramOutput, TrackKind, set_midi_program_output};
use std::net::UdpSocket;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

struct Peer {
    route: String,
    received: Receiver<(Instant, Vec<u8>)>,
}

impl Peer {
    fn bind() -> Self {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let route = format!("loop-midi:{}", socket.local_addr().unwrap().port());
        let (tx, received) = channel();
        std::thread::spawn(move || {
            let mut bytes = [0; 64];
            while let Ok((length, source)) = socket.recv_from(&mut bytes) {
                assert!(source.ip().is_loopback());
                assert!(length > 4 && bytes.starts_with(b"SCM1"));
                if tx.send((Instant::now(), bytes[4..length].to_vec())).is_err() {
                    break;
                }
            }
        });
        Self { route, received }
    }

    fn message(&self, expect: &[u8]) -> Instant {
        loop {
            let (at, message) = self.received.recv_timeout(Duration::from_secs(1)).expect("a real loopback MIDI datagram");
            if message == expect {
                return at;
            }
        }
    }
}

#[test]
fn loopback_midi_receiver_gets_a_clips_notes_and_releases_on_the_selected_channel_only() {
    let selected = Peer::bind();
    let other = Peer::bind();
    let mut e = Engine::default();
    let s = e.session_mut();
    let track = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Virtual synthesizer"));
    let mut seq = Sequence::default();
    seq.notes.push(Note { start: 0, length: 240, pitch: 64, channel: 0, velocity: 105, release_velocity: 40, muted: false });
    let clip = Clip::midi(s.new_clip_id(), "Original test note", 0, 12000, seq);
    s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
    assert!(set_midi_program_output(
        s,
        track,
        Some(&MidiProgramOutput { destination: selected.route.clone(), channel: 6, bank: [0, 0], program: 12 })
    ));
    let (player, mut callback) = Player::callback_fixture(e.session_arc());
    player.update_session(e.session_arc());
    assert!(player.midi_program_output_error(&selected.route).is_none());
    player.play(0, None, None);
    let mut out = vec![0.0; 10000 * 2];
    callback(&mut out);
    let note = selected.message(&[0x95, 64, 105]);
    let off = selected.message(&[0x85, 64, 0]);
    assert!(off > note);
    assert!(other.received.recv_timeout(Duration::from_millis(60)).is_err());
}

#[test]
fn loopback_clock_outputs_keep_their_offsets_and_remove_the_first_without_restarting_the_second() {
    let early = Peer::bind();
    let late = Peer::bind();
    let mut e = Engine::default();
    e.session_mut().tempo.set_tempo(0, 30.0).unwrap();
    e.execute(
        "setup.midi_beat_clock",
        &json!({"enabled":true,"destinations":[
            {"destination":early.route,"offset":0},{"destination":late.route,"offset":2400}
        ]}),
    )
    .unwrap();
    let (player, mut callback) = Player::callback_fixture(e.session_arc());
    player.update_session(e.session_arc());
    assert!(player.midi_beat_clock_error().is_none());
    player.play(0, None, None);
    let mut out = vec![0.0; 6000 * 2];
    callback(&mut out);
    early.message(&[0xFA]);
    late.message(&[0xFA]);
    let first = early.message(&[0xF8]);
    let second = late.message(&[0xF8]);
    let delta = second.checked_duration_since(first).expect("the 2,400 sample offset delays the second receiver");
    assert!((Duration::from_millis(32)..=Duration::from_millis(78)).contains(&delta), "expected about 50 ms, measured {delta:?}");

    // Only the first delayed pulse was inside the first 6,000 rendered samples.
    e.execute("setup.midi_beat_clock", &json!({"destinations":[{"destination":late.route,"offset":2400}]})).unwrap();
    player.update_session(e.session_arc());
    early.message(&[0xFC]);
    callback(&mut out);
    let cutoff = Instant::now() + Duration::from_millis(170);
    let mut continued = 0;
    while let Ok((_, message)) = late.received.recv_timeout(cutoff.saturating_duration_since(Instant::now())) {
        assert_eq!(message, [0xF8], "a retained output must keep playing without a stop or start");
        continued += 1;
    }
    assert!(continued >= 2, "the retained receiver continues clocking");
    assert!(early.received.try_recv().is_err(), "the removed port gets no further clocks");
    player.stop();
    callback(&mut out);
    late.message(&[0xFC]);
}
