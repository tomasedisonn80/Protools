use super::*;
use soundcraft_playback::{Player, midi::MidiInputs, record::Recorder};
use soundcraft_time::FrameRate;

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn online_recording_waits_for_lock_or_selected_start_and_captures_exact_audio() {
    let selection = Range::new(8 * 1920 + 960, 11 * 1920 + 960);
    for (mode, start, bounded) in [("at_lock", 4 * 1920 + 960, false), ("selected_range", selection.start, true)] {
        let folder = Fixture(soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Online-Record").unwrap());
        let mut app = SoundApp::new(crate::Engine::default(), None, crate::Services::default());
        app.run("session.new", json!({"name":"Online record","location":folder.0})).unwrap();
        app.handle_transport(0.0);
        let track = TrackId(app.run("track.new", json!({"name":"Original fixture input","format":"mono"})).unwrap()["tracks"][0].as_u64().unwrap());
        app.run("track.input", json!({"track":track,"input":"In 1"})).unwrap();
        app.run("mix.record_arm", json!({"track":track,"value":true})).unwrap();
        let session = app.engine.session_mut();
        session.timecode_start = 2 * 1920;
        session.frame_rate = FrameRate::Fps25;
        session.edit.selection = selection;
        let (player, mut callback) = Player::callback_fixture(app.engine.session_arc());
        // The external start must take over the common clock after local half-speed use.
        player.set_speed(0.5);
        let (recorder, mut input) = Recorder::callback_fixture(48_000, 1);
        app.player = Some(player);
        app.recorder = Some(recorder);
        let inputs = MidiInputs::with_port_names(Vec::new(), vec!["Original MTC fixture".into()]);
        let feed = inputs.feed().clone();
        let port = feed.ports().assign("Original MTC fixture");
        app.midi_inputs = Some(inputs);
        app.run("setup.online_record_policy", json!({"mode":mode})).unwrap();
        app.run("setup.midi_timecode_input", json!({"source":"Original MTC fixture"})).unwrap();
        app.run("setup.midi_timecode_stability", json!({"frames":4})).unwrap();
        app.run("setup.external_timecode_offset", json!({"samples":960})).unwrap();
        app.run("options.transport_online", json!({"value":true})).unwrap();
        app.receive_midi_timecode();

        let moving = |app: &mut SoundApp, frame: u8| {
            let data = [frame & 15, frame >> 4, 0, 0, 0, 0, 0, 2];
            for (slot, nibble) in data.into_iter().enumerate() {
                feed.receive(port, &[0xF1, (slot as u8) << 4 | nibble]);
            }
            app.receive_midi_timecode();
        };
        app.run("transport.record", json!({})).unwrap();
        app.handle_transport(0.0);
        assert!(app.engine.transport.record_ready && !app.engine.transport.recording);
        assert!(app.take_plan.is_none());
        // A full-frame locate is useful for spotting. It must never trigger a take.
        feed.receive(port, &[0xF0, 0x7E, 0x7F, 0x01, 0x01, 0x20, 0, 0, 0, 0xF7]);
        app.receive_midi_timecode();
        assert!(!app.engine.transport.recording);
        for frame in [0, 2] {
            moving(&mut app, frame);
            assert!(!app.engine.transport.recording);
        }
        moving(&mut app, 4);
        if bounded {
            assert!(!app.engine.transport.recording, "lock is earlier than the selected start");
            moving(&mut app, 6);
            assert!(!app.engine.transport.recording);
            moving(&mut app, 8);
        }
        assert!(app.engine.transport.recording);
        assert_eq!(app.engine.transport.position, start);
        assert_eq!(app.punch, bounded.then_some(selection));
        assert_eq!(app.engine.session().edit.selection, selection);

        let length = if bounded { selection.len() as usize } else { 4096 };
        let mut samples = vec![0.25; length];
        if bounded {
            samples.extend(vec![0.5; 512]);
        }
        input(&samples);
        if bounded {
            for _ in 0..24 {
                callback(&mut [0.0; 1024]);
                app.handle_transport(0.0);
                if !app.engine.transport.recording {
                    break;
                }
            }
            assert_eq!(app.engine.transport.position, selection.end);
        } else {
            for _ in 0..8 {
                callback(&mut [0.0; 1024]);
                app.handle_transport(0.0);
            }
            assert!(app.engine.transport.recording, "record on lock runs until Stop");
            app.run("transport.stop", json!({})).unwrap();
            app.handle_transport(0.0);
        }
        assert!(!app.engine.transport.recording);
        let session = app.engine.session();
        let [clip] = session.track(track).unwrap().clips() else { panic!("expected one online take") };
        assert_eq!(clip.range(), Range::new(start, start + length as i64));
        let source = clip.source().and_then(|id| session.source(id)).unwrap();
        let (_, audio) = craft_audio::decode(&std::fs::read(&source.path).unwrap(), None).unwrap();
        assert_eq!(audio.num_channels(), 1);
        let offset = clip.source_offset() as usize;
        assert!(audio.channels[0][offset..offset + length].iter().all(|sample| (*sample - 0.25).abs() < 1e-5));
    }
}
