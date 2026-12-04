use super::*;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use soundcraft_engine::deck::AutoEditStatus;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn wait_for(app: &mut SoundApp, is_ready: impl Fn(&SoundApp) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !is_ready(app) {
        app.handle_transport(0.0);
        assert!(Instant::now() < deadline, "{}", app.ui.status);
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn remote_auto_edit_records_exact_armed_audio_and_rejects_incomplete_ranges() {
    let root = Fixture(soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Remote-AutoEdit").unwrap());
    let mut app = SoundApp::new(crate::Engine::default(), None, crate::Services::default());
    app.run("session.new", json!({"name":"Auto Edit","location":root.0})).unwrap();
    app.handle_transport(0.0);
    let armed = TrackId(app.run("track.new", json!({"name":"Armed","format":"mono"})).unwrap()["tracks"][0].as_u64().unwrap());
    let unarmed = TrackId(app.run("track.new", json!({"name":"Unarmed","format":"mono"})).unwrap()["tracks"][0].as_u64().unwrap());
    app.run("track.input", json!({"track":armed,"input":"In 1"})).unwrap();
    app.run("track.input", json!({"track":unarmed,"input":"In 2"})).unwrap();
    app.run("mix.record_arm", json!({"track":armed,"value":true})).unwrap();
    let selection = Range::new(1_000, 12_000);
    let session = app.engine.session_mut();
    session.frame_rate = soundcraft_time::FrameRate::Fps25;
    session.timecode_start = 48_000;
    session.edit.selection = selection;
    session.edit.loop_record = true;
    session.edit.pre_post_roll = true;
    session.edit.pre_roll = 10_000;
    session.edit.post_roll = 10_000;
    let (player, mut output) = soundcraft_playback::Player::callback_fixture(app.engine.session_arc());
    let (recorder, mut input) = soundcraft_playback::record::Recorder::callback_fixture(48_000, 2);
    app.player = Some(player);
    app.recorder = Some(recorder);

    let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
    grantpt(&master).unwrap();
    unlockpt(&master).unwrap();
    let device = ptsname(&master, Vec::new()).unwrap().into_string().unwrap();
    let _slave = OpenOptions::new().read(true).write(true).open(&device).unwrap();
    let mut deck = BufReader::new(File::from(master));
    app.run("setup.deck_transport_role", json!({"role":"remote","device":device})).unwrap();
    let mut ready = [PollFd::new(deck.get_ref(), PollFlags::IN)];
    assert_eq!(poll(&mut ready, Some(&Timespec { tv_sec: 3, tv_nsec: 0 })).unwrap(), 1);
    let mut follow = String::new();
    deck.read_line(&mut follow).unwrap();
    assert_eq!(follow, "FOLLOW\n");

    // STOP is an ordering marker for the fixture and has no effect on a stopped transport.
    deck.get_mut().write_all(b"ACK\nIN 00:00:02:03\nOUT 00:00:02:06\nPERFORM\nSTOP\n").unwrap();
    wait_for(&mut app, |app| app.engine.transport_requests.iter().any(|req| matches!(req, TransportRequest::RemoteDeck(_))));
    app.handle_transport(0.0);
    assert!(!app.engine.transport.recording);
    assert!(app.engine.session().track(armed).unwrap().clips().is_empty());

    app.run("setup.deck_auto_edit", json!({"enabled":true})).unwrap();
    deck.get_mut().write_all(b"IN 00:00:02:06\nOUT 00:00:02:03\nPERFORM\n").unwrap();
    wait_for(&mut app, |app| matches!(app.engine.deck_auto_edit_status(), AutoEditStatus::Invalid));
    app.handle_transport(0.0);
    assert!(!app.engine.transport.recording);
    assert!(app.engine.session().track(armed).unwrap().clips().is_empty());

    deck.get_mut().write_all(b"IN 00:00:02:03\nOUT 00:00:02:06\nPERFORM\n").unwrap();
    wait_for(&mut app, |app| app.engine.transport.recording);
    let requested = Range::new(53_760, 59_520);
    assert_eq!(app.punch, Some(requested));
    assert_eq!(app.engine.transport.position, requested.start);
    // Native fixture input with distinct amplitudes for both channels and the surplus tail.
    let mut samples = [0.25, -0.25].repeat(requested.len() as usize);
    samples.extend([0.5, -0.5].repeat(512));
    input(&samples);
    for _ in 0..24 {
        output(&mut [0.0; 1024]);
        app.handle_transport(0.0);
        if !app.engine.transport.recording {
            break;
        }
    }
    assert!(!app.engine.transport.recording);
    let s = app.engine.session();
    let [clip] = s.track(armed).unwrap().clips() else { panic!("expected one armed take") };
    assert_eq!((clip.start, clip.end()), (requested.start, requested.end));
    assert!(s.track(unarmed).unwrap().clips().is_empty());
    assert_eq!(s.edit.selection, selection);
    let source = clip.source().and_then(|source| s.source(source)).unwrap();
    let (_, audio) = craft_audio::decode(&std::fs::read(&source.path).unwrap(), None).unwrap();
    assert_eq!(audio.num_channels(), 1);
    assert_eq!(audio.channels[0].len() as i64, requested.len());
    let offset = clip.source_offset() as usize;
    let captured = &audio.channels[0][offset..offset + requested.len() as usize];
    assert!(captured.iter().all(|&sample| (sample - 0.25).abs() < 1e-5));

    deck.get_mut().write_all(b"PERFORM\n").unwrap();
    wait_for(&mut app, |app| matches!(app.engine.deck_auto_edit_status(), AutoEditStatus::Invalid));
    app.handle_transport(0.0);
    assert_eq!(app.engine.session().track(armed).unwrap().clips().len(), 1);
    assert!(!app.engine.transport.recording);
}
