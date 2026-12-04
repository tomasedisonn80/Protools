use craft_audio::{AudioBuffer, BitDepth, EncodeOptions};
use serde_json::json;
use soundcraft_engine::{Engine, io};
use soundcraft_model::FileFormat;
use soundcraft_model::{ChannelFormat, Clip, ClipContent, Insert, Route, SendSlot, Session, TrackId, TrackKind};
use soundcraft_time::{Range, SampleRate};
use std::sync::Arc;

const SIGNAL_FRAMES: usize = 128;

fn fixture(format: ChannelFormat) -> (Engine, TrackId, Vec<Vec<f32>>) {
    let mut session = Session::new("Commit layout", SampleRate::new(8_000).unwrap());
    session.outputs[0].format = format;
    let track = session.add_track(TrackKind::Audio, format, Some("Distinct channels"));
    // Each channel has a different bipolar waveform: swapping, summing or dropping channels
    // cannot pass a width-only assertion or an identical-signal comparison.
    let channels: Vec<Vec<f32>> = (0..format.channels())
        .map(|ch| (0..SIGNAL_FRAMES).map(|frame| (((frame * (ch + 3)) % 31) as f32 - 15.0) * (ch + 1) as f32 / 3_200.0).collect())
        .collect();
    let source =
        io::add_source(&mut session, "Distinct channels", AudioBuffer { sample_rate: 8_000, channels: channels.clone() }, None, FileFormat::Wav);
    let clip = session.new_clip_id();
    let tr = session.track_mut(track).unwrap();
    tr.playlist_mut().unwrap().clips.push(Clip::audio(clip, "Signal", source, 0, 0, SIGNAL_FRAMES as i64));
    tr.mixer.inserts[0] = Some(Insert::new("invert"));
    session.edit.selected_tracks = vec![track];
    (Engine::new(session), track, channels)
}

fn commit(e: &mut Engine, track: TrackId) -> TrackId {
    TrackId(e.execute("track.commit", &json!({"tracks": [track.0]})).unwrap()["tracks"][0].as_u64().unwrap())
}

fn committed_audio(e: &Engine, track: TrackId) -> &AudioBuffer {
    let ClipContent::Audio { source, .. } = e.session().track(track).unwrap().clips()[0].content else { panic!("commit must create audio") };
    &e.session().pool.get(source).unwrap().buffer
}

fn assert_audio_eq(actual: &[Vec<f32>], expected: &[Vec<f32>]) {
    assert_eq!(actual.len(), expected.len());
    for (ch, (actual, expected)) in actual.iter().zip(expected).enumerate() {
        assert_eq!(actual.len(), expected.len(), "channel {ch} length");
        for (frame, (actual, expected)) in actual.iter().zip(expected).enumerate() {
            assert!((actual - expected).abs() < 1e-6, "channel {ch}, frame {frame}: {actual} != {expected}");
        }
    }
}

#[test]
fn commit_keeps_every_renderable_exact_format_and_processed_channel_order() {
    for format in ChannelFormat::ALL.into_iter().filter(|format| format.channels() <= soundcraft_mix::MAX_CHANNELS) {
        let (mut e, track, signal) = fixture(format);
        let committed = commit(&mut e, track);
        assert_eq!(e.session().track(committed).unwrap().format, format, "{}", format.label());
        let audio = committed_audio(&e, committed);
        assert_eq!(audio.channels.len(), format.channels(), "{}", format.label());
        assert_eq!(audio.frames(), SIGNAL_FRAMES + 16_000);
        // Existing mono rendering uses a -3 dB center pan followed by SQRT_2 compensation.
        // Model that small baseline gain explicitly, retaining the same strict signal tolerance.
        let gain = if format == ChannelFormat::Mono { 10.0_f32.powf(-3.0 / 20.0) * std::f32::consts::SQRT_2 } else { 1.0 };
        let expected: Vec<Vec<f32>> = signal.iter().map(|ch| ch.iter().map(|sample| -sample * gain).collect()).collect();
        let head: Vec<Vec<f32>> = audio.channels.iter().map(|ch| ch[..SIGNAL_FRAMES].to_vec()).collect();
        assert_audio_eq(&head, &expected);
        assert!(audio.channels.iter().all(|ch| ch[SIGNAL_FRAMES..].iter().all(|sample| sample.abs() < 1e-6)));
        assert!(e.session().track(track).unwrap().inactive && e.session().track(track).unwrap().hidden);
        assert_eq!(e.session().track_index(committed), e.session().track_index(track).map(|index| index + 1));
    }
}

#[test]
fn commit_preserves_bus_and_send_audio_after_undo_reopen_and_wav_export() {
    for format in [ChannelFormat::Surround60, ChannelFormat::Atmos504, ChannelFormat::Ambisonics(1)] {
        let (mut e, track, _) = fixture(format);
        let s = e.session_mut();
        let bus = s.add_bus("Same-layout bus", format);
        let aux = s.add_track(TrackKind::Aux, format, Some("Bus return"));
        s.track_mut(aux).unwrap().mixer.input = Route::Bus(bus);
        let tr = s.track_mut(track).unwrap();
        tr.mixer.output = Route::Bus(bus);
        tr.mixer.volume_db = -4.5;
        let mut send = SendSlot::new(Route::Main);
        send.level_db = -9.0;
        tr.mixer.sends[0] = Some(send);
        let mixer = tr.mixer.clone();
        let range = Range::new(0, SIGNAL_FRAMES as i64);
        let before = soundcraft_mix::render_range(e.session(), range, 64);
        let committed = commit(&mut e, track);
        let tr = e.session().track(committed).unwrap();
        assert_eq!(tr.mixer.output, mixer.output);
        assert_eq!(tr.mixer.sends, mixer.sends);
        assert_eq!(tr.mixer.volume_db, mixer.volume_db);
        assert!(tr.mixer.inserts.iter().all(Option::is_none), "processing is baked once");
        assert_audio_eq(&soundcraft_mix::render_range(e.session(), range, 64), &before);
        assert!(e.undo());
        assert!(e.session().track(committed).is_none());
        assert!(!e.session().track(track).unwrap().inactive);
        assert_audio_eq(&soundcraft_mix::render_range(e.session(), range, 64), &before);
        assert!(e.redo());

        let dir = std::env::temp_dir().join(format!("soundcraft-commit-layout-{}-{}", std::process::id(), format.channels()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("Commit.scraft").to_string_lossy().into_owned();
        io::save_session(&mut e, &path).unwrap();
        let mut reopened = Engine::default();
        assert!(io::open_session(&mut reopened, &path).unwrap().is_empty());
        assert_eq!(reopened.session().track(committed).unwrap().format, format);
        assert_audio_eq(&committed_audio(&reopened, committed).channels, &committed_audio(&e, committed).channels);
        assert_audio_eq(&soundcraft_mix::render_range(reopened.session(), range, 64), &before);

        let opts = EncodeOptions::new(craft_audio::EncodeFormat::Wav).with_bit_depth(BitDepth::Float32);
        let wav_path = dir.join("mix.wav");
        io::Bounce::new(reopened.session_arc(), &wav_path, range, &opts, None, false, false).unwrap().run().unwrap();
        let wav = std::fs::read(&wav_path).unwrap();
        let (_, decoded) = craft_audio::decode(&wav, Some("wav")).unwrap();
        assert_audio_eq(&decoded.channels, &before);
        // The WAV extensible mask must describe this layout, not another layout of equal width.
        let fmt_at = wav.windows(4).position(|tag| tag == b"fmt ").unwrap();
        let mask = u32::from_le_bytes(wav[fmt_at + 28..fmt_at + 32].try_into().unwrap());
        assert_eq!(mask, format.channel_mask());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[test]
fn oversized_or_overflowing_commit_rolls_back_all_selected_tracks() {
    for (format, length) in [
        (ChannelFormat::Mono, (soundcraft_mix::MAX_RENDER_SAMPLES / 2 + 1) as i64),
        (ChannelFormat::Surround51, (soundcraft_mix::MAX_RENDER_SAMPLES / 6 + 1) as i64),
        (ChannelFormat::Ambisonics(3), (soundcraft_mix::MAX_RENDER_SAMPLES / 16 + 1) as i64),
        (ChannelFormat::Surround51, i64::MAX),
    ] {
        let (mut e, first, _) = fixture(format);
        let s = e.session_mut();
        let second = s.add_track(TrackKind::Audio, format, Some("Too long"));
        let mut clip = s.track(first).unwrap().clips()[0].clone();
        clip.id = s.new_clip_id();
        clip.length = length;
        s.track_mut(second).unwrap().playlist_mut().unwrap().clips.push(clip);
        let before = e.session_arc();
        let dirty = e.is_dirty();
        let result = e.execute("track.commit", &json!({"tracks": [first.0, second.0]}));
        assert!(result.unwrap_err().to_string().contains("offline render limit"));
        assert!(Arc::ptr_eq(&before, &e.session_arc()), "no hidden track, truncated source or partially committed first track");
        assert_eq!(e.is_dirty(), dirty);
        assert!(!e.can_undo(), "failed commit must not add an undo step");
    }
}

#[test]
fn commit_rejects_formats_wider_than_the_renderer_without_replacing_tracks() {
    for format in ChannelFormat::ALL.into_iter().filter(|format| format.channels() > soundcraft_mix::MAX_CHANNELS) {
        let (mut e, track, _) = fixture(format);
        let before = e.session_arc();
        let result = e.execute("track.commit", &json!({"tracks": [track.0]}));
        assert!(result.unwrap_err().to_string().contains("at most 16 channels"));
        assert!(Arc::ptr_eq(&before, &e.session_arc()));
        assert!(!e.session().track(track).unwrap().inactive);
        assert!(!e.session().track(track).unwrap().hidden);
        assert!(!e.can_undo());
    }
}

#[test]
fn commit_as_separate_clips_keeps_the_original_gap_and_audible_delay_tails() {
    let mut session = Session::new("Original impulse fixture", SampleRate::new(8_000).unwrap());
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Echoes"));
    let mut pcm = vec![vec![0.0; 64]; 2];
    pcm[0][8] = 0.7;
    pcm[1][8] = -0.55;
    let source = io::add_source(&mut session, "Generated stereo impulses", AudioBuffer { sample_rate: 8_000, channels: pcm }, None, FileFormat::Wav);
    let first_at = 8_000;
    let second_at = 15_000;
    for (start, label) in [(first_at, "First"), (second_at, "Second")] {
        let id = session.new_clip_id();
        soundcraft_engine::edit::place_clip(&mut session, track, Clip::audio(id, label, source, 0, start, 64));
    }
    let mut delay = Insert::new("mod_delay");
    delay.params.extend([("feedback".to_owned(), 0.0), ("mix".to_owned(), 50.0)]);
    session.track_mut(track).unwrap().mixer.inserts[0] = Some(delay);
    session.edit.selected_tracks = vec![track];
    let mut engine = Engine::new(session);
    let before = engine.session_arc();
    let area = Range::new(0, 19_000);
    let continuous = soundcraft_mix::render_track_pre_fader(&before, track, area);

    let result = engine.execute("track.commit", &json!({"track": track.0, "preserve_clips": true})).unwrap();
    let output = TrackId(result["tracks"][0].as_u64().unwrap());
    let [first, second] = engine.session().track(output).unwrap().clips() else { panic!("expected two independent committed regions") };
    assert_eq!((first.start, second.start), (first_at, second_at));
    assert_ne!(first.id, second.id);
    assert!(first.end() > first_at + 2_008);
    assert!(first.end() < second.start);
    assert!(second.end() > second_at + 2_008);
    assert_eq!(first.source_offset(), first_at);
    assert_eq!(second.source_offset(), second_at);

    let rendered = soundcraft_mix::render_clips(engine.session(), output, area);
    for start in [first_at, second_at] {
        let echo = (start + 2_008) as usize;
        assert!(rendered[0][echo] > 0.25 && rendered[1][echo] < -0.2, "the echoes must survive beyond the source clips");
    }
    for (wet, expected) in rendered.iter().flatten().zip(continuous.iter().flatten()) {
        assert!((wet - expected).abs() < 0.000_04, "reconstructed track changed a rendered sample");
    }
    assert!(engine.undo());
    assert_eq!(engine.session(), before.as_ref());
}

#[test]
fn commit_merges_bridging_tails_and_captures_the_full_reported_insert_chain() {
    let mut session = Session::new("Original long-tail fixture", SampleRate::new(8_000).unwrap());
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Delayed impulses"));
    let mut pcm = vec![vec![0.0; 64]; 2];
    pcm[0][8] = 0.7;
    pcm[1][8] = -0.55;
    let source = io::add_source(&mut session, "Generated stereo impulses", AudioBuffer { sample_rate: 8_000, channels: pcm }, None, FileFormat::Wav);
    let starts = [8_000, 14_000, 52_000];
    for (start, label) in starts.into_iter().zip(["First", "Second", "Detached"]) {
        let id = session.new_clip_id();
        soundcraft_engine::edit::place_clip(&mut session, track, Clip::audio(id, label, source, 0, start, 64));
    }
    for (index, time) in [250.0, 2_000.0].into_iter().enumerate() {
        let mut delay = Insert::new("mod_delay");
        delay.params.extend([("time".to_owned(), time), ("feedback".to_owned(), 0.0), ("mix".to_owned(), 100.0)]);
        session.track_mut(track).unwrap().mixer.inserts[index] = Some(delay);
    }
    session.edit.selected_tracks = vec![track];
    let mut engine = Engine::new(session);
    let before = engine.session_arc();
    let area = Range::new(0, 73_000);
    let continuous = soundcraft_mix::render_track_pre_fader(&before, track, area);

    let result = engine.execute("track.commit", &json!({"tracks": [track.0], "merge_tails": true})).unwrap();
    let output = TrackId(result["tracks"][0].as_u64().unwrap());
    let [merged, detached] = engine.session().track(output).unwrap().clips() else { panic!("expected one merged region and one detached region") };
    assert_eq!((merged.start, detached.start), (starts[0], starts[2]));
    assert!(merged.end() > starts[1] + 18_008 && merged.end() < detached.start);
    assert!(detached.end() > starts[2] + 18_008);
    assert_eq!(detached.source_offset(), starts[2]);

    let rendered = soundcraft_mix::render_clips(engine.session(), output, area);
    for start in starts {
        let echo = (start + 18_008) as usize;
        let local_peak = |audio: &[Vec<f32>], channel: usize, sign: f32| {
            audio[channel][echo - 5..=echo + 5].iter().map(|sample| sample * sign).fold(0.0_f32, f32::max)
        };
        for (channel, sign) in [(0, 1.0), (1, -1.0)] {
            let peak = local_peak(&rendered, channel, sign);
            let reference = local_peak(&continuous, channel, sign);
            assert!(peak > 0.2 && (peak - reference).abs() < 0.000_04, "channel {channel} impulse near {echo}: {peak} (reference {reference})");
        }
    }
    for (wet, expected) in rendered.iter().flatten().zip(continuous.iter().flatten()) {
        assert!((wet - expected).abs() < 0.000_04, "the committed waveform changed a rendered sample");
    }
    assert!(engine.undo());
    assert_eq!(engine.session(), before.as_ref());
}

#[test]
fn full_freeze_replaces_insert_work_and_reopens_with_the_same_signal() {
    let (mut e, track, _) = fixture(ChannelFormat::Mono);
    let t = e.session_mut().track_mut(track).unwrap();
    t.mixer.trim_db = 7.0;
    t.mixer.volume_db = -5.0;
    t.mixer.pan[0] = 0.35;
    let mut compressor = Insert::new("compressor");
    compressor.params.insert("lookahead".into(), 5.0);
    t.mixer.inserts[1] = Some(compressor);
    let range = Range::new(0, 1_024);
    let before = e.session_arc();
    let live_pcm = soundcraft_mix::render_range(&before, range, 1024);
    assert!(live_pcm.iter().flatten().any(|sample| sample.abs() > 0.005));
    let mut mix = soundcraft_mix::MixEngine::new(8_000.0, 1024);
    assert_eq!(mix.reported_path_latency(&before, 0), 40);

    e.execute("track.freeze", &json!({"tracks": [track.0]})).unwrap();
    let t = e.session().track(track).unwrap();
    let cache = soundcraft_model::freeze::cache(e.session(), t).unwrap();
    assert!(e.session().pool.contains(cache.source));
    assert_eq!(t.playlists, before.track(track).unwrap().playlists);
    assert_eq!(t.mixer, before.track(track).unwrap().mixer);
    assert_eq!(mix.reported_path_latency(e.session(), 0), 0, "the existing render stream must release the cached insert instances");
    assert_audio_eq(&soundcraft_mix::render_range(e.session(), range, 1024), &live_pcm);
    assert!(e.undo());
    assert_eq!(e.session(), before.as_ref());
    assert!(e.redo());

    let dir = std::env::temp_dir().join(format!("soundcraft-freeze-{}", std::process::id()));
    let path = dir.join("Frozen.scraft").to_string_lossy().into_owned();
    io::save_session(&mut e, &path).unwrap();
    let mut reopened = Engine::default();
    assert!(io::open_session(&mut reopened, &path).unwrap().is_empty());
    assert!(reopened.session().track(track).unwrap().frozen);
    assert_audio_eq(&soundcraft_mix::render_range(reopened.session(), range, 1024), &live_pcm);
    reopened.execute("track.freeze", &json!({"tracks": [track.0], "value": false})).unwrap();
    assert_eq!(reopened.session().track(track).unwrap(), before.track(track).unwrap());
    assert!(!reopened.session().pool.contains(cache.source));
    assert_eq!(mix.reported_path_latency(reopened.session(), 0), 40);
    assert_audio_eq(&soundcraft_mix::render_range(reopened.session(), range, 1024), &live_pcm);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn instrument_freeze_keeps_midi_and_insert_automation() {
    use soundcraft_midi::{Note, Sequence};
    use soundcraft_model::{AutoParam, AutomationMode};

    let mut session = Session::new("Original freeze MIDI fixture", SampleRate::new(8_000).unwrap());
    let track = session.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Freeze synth"));
    let clip = session.new_clip_id();
    let mut sequence = Sequence::default();
    sequence.notes.push(Note { start: 0, length: 480, pitch: 64, velocity: 100, release_velocity: 64, muted: false, channel: 0 });
    let t = session.track_mut(track).unwrap();
    t.instrument = Some(Insert::new("subtractive_synth"));
    t.playlist_mut().unwrap().clips.push(Clip::midi(clip, "Original note", 0, 4_000, sequence));
    t.mixer.inserts[0] = Some(Insert::new("mod_delay"));
    t.mixer.inserts[0].as_mut().unwrap().params.insert("mix".into(), 30.0);
    t.mixer.automation_mode = AutomationMode::Read;
    let lane = t.lane_mut(&AutoParam::Plugin { slot: 0, param: "mix".into() });
    lane.set_point(0, 15.0);
    lane.set_point(3_000, 70.0);
    let original = t.clone();
    let mut e = Engine::new(session);
    let range = Range::new(0, 8_192);
    let before = soundcraft_mix::render_range(e.session(), range, 1024);
    assert!(before.iter().flatten().any(|sample| sample.abs() > 0.01));
    e.execute("track.freeze", &json!({"track": track.0})).unwrap();
    let frozen = e.session().track(track).unwrap();
    assert!(frozen.frozen);
    assert_eq!((&frozen.instrument, &frozen.automation, &frozen.playlists), (&original.instrument, &original.automation, &original.playlists));
    assert_audio_eq(&soundcraft_mix::render_range(e.session(), range, 1024), &before);
    e.execute("track.freeze", &json!({"track": track.0})).unwrap();
    assert_eq!(e.session().track(track).unwrap(), &original);
    assert_audio_eq(&soundcraft_mix::render_range(e.session(), range, 1024), &before);
}

#[test]
fn freeze_through_first_insert_keeps_later_insert_live_and_preserves_its_edits() {
    let (mut e, track, _) = fixture(ChannelFormat::Stereo);
    let t = e.session_mut().track_mut(track).unwrap();
    let mut first = Insert::new("compressor");
    first.params.insert("lookahead".into(), 10.0);
    t.mixer.inserts[0] = Some(first);
    t.mixer.inserts[1] = Some(Insert::new("invert"));
    let range = Range::new(0, 1_024);
    let before = e.session_arc();
    let live_pcm = soundcraft_mix::render_range(&before, range, 1024);
    let mut prefix = before.as_ref().clone();
    prefix.track_mut(track).unwrap().mixer.inserts[1].as_mut().unwrap().bypass = true;
    let prefix_pcm = soundcraft_mix::render_range(&prefix, range, 1024);
    assert!(prefix_pcm.iter().flatten().zip(live_pcm.iter().flatten()).any(|(prefix, live)| (prefix - live).abs() > 0.005));
    let mut mix = soundcraft_mix::MixEngine::new(8_000.0, 1024);
    assert_eq!(mix.reported_path_latency(&before, 0), 80);

    let invalid = e.execute("track.freeze", &json!({"track": track.0, "through_slot": 2}));
    assert!(invalid.unwrap_err().to_string().contains("no insert in slot"));
    assert_eq!(e.session(), before.as_ref());
    e.execute("track.freeze", &json!({"track": track.0, "through_slot": 0})).unwrap();
    let cache = soundcraft_model::freeze::cache(e.session(), e.session().track(track).unwrap()).unwrap();
    assert_eq!(cache.through, 0);
    assert_eq!(mix.reported_path_latency(e.session(), 0), 0);
    assert_audio_eq(&soundcraft_mix::render_range(e.session(), range, 1024), &live_pcm);

    e.execute("mix.insert_bypass", &json!({"track": track.0, "slot": 1, "value": true})).unwrap();
    let cached = &e.session().pool.get(cache.source).unwrap().buffer;
    let cache_head: Vec<_> = cached.channels.iter().map(|channel| channel[..range.len() as usize].to_vec()).collect();
    assert_audio_eq(&cache_head, &prefix_pcm);
    assert_audio_eq(&soundcraft_mix::render_range(e.session(), range, 1024), &prefix_pcm);
    e.execute("track.freeze", &json!({"track": track.0})).unwrap();
    assert_eq!(e.session().track(track), prefix.track(track));
    assert_eq!(mix.reported_path_latency(e.session(), 0), 80);
    assert_audio_eq(&soundcraft_mix::render_range(e.session(), range, 1024), &prefix_pcm);
    e.execute("mix.insert_bypass", &json!({"track": track.0, "slot": 1, "value": false})).unwrap();
    assert_eq!(e.session().track(track), before.track(track));
    assert_audio_eq(&soundcraft_mix::render_range(e.session(), range, 1024), &live_pcm);
}

#[test]
fn frozen_cache_rejects_baked_edits_but_allows_live_faders_later_inserts_and_unrelated_clips() {
    let (mut e, track, _) = fixture(ChannelFormat::Stereo);
    let clip = e.session().track(track).unwrap().clips()[0].id;
    let s = e.session_mut();
    let other = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Editable"));
    let source = s.track(track).unwrap().clips()[0].source().unwrap();
    let other_clip = s.new_clip_id();
    soundcraft_engine::edit::place_clip(s, other, Clip::audio(other_clip, "Other take", source, 0, 10_000, SIGNAL_FRAMES as i64));
    s.track_mut(track).unwrap().mixer.inserts[1] = Some(Insert::new("invert"));
    let range = Range::new(0, 1_024);
    let live = soundcraft_mix::render_range(e.session(), range, 1024);

    e.execute("track.freeze", &json!({"track": track, "through_slot": 0})).unwrap();
    let frozen = e.session_arc();
    let history = e.undo_history().len();
    for (command, args, reason) in [
        ("clip.gain", json!({"clips": [clip], "db": -6.0}), "clips on its active playlist"),
        ("mix.insert_bypass", json!({"track": track, "slot": 0, "value": true}), "cached insert A"),
        ("mix.trim", json!({"track": track, "db": -3.0}), "its input trim or polarity"),
    ] {
        let error = e.execute(command, &args).unwrap_err().to_string();
        assert!(error.contains(&format!("Unfreeze `Distinct channels` before editing {reason}")), "{error}");
        assert!(Arc::ptr_eq(&e.session_arc(), &frozen));
        assert_eq!(e.undo_history().len(), history);
    }
    assert_audio_eq(&soundcraft_mix::render_range(e.session(), range, 1024), &live);

    e.execute("clip.gain", &json!({"clips": [other_clip], "db": -8.0})).unwrap();
    e.execute("clip.rename", &json!({"clip": clip, "name": "New label"})).unwrap();
    e.execute("mix.volume", &json!({"track": track, "db": -6.0})).unwrap();
    e.execute("mix.insert_bypass", &json!({"track": track, "slot": 1, "value": true})).unwrap();
    assert_eq!(e.session().find_clip(other_clip).unwrap().1.gain_db, -8.0);
    let with_live_changes = soundcraft_mix::render_range(e.session(), range, 1024);
    assert!(with_live_changes.iter().flatten().zip(live.iter().flatten()).any(|(new, old)| (new - old).abs() > 0.005));
    e.execute("track.freeze", &json!({"track": track, "value": false})).unwrap();
    assert_audio_eq(&soundcraft_mix::render_range(e.session(), range, 1024), &with_live_changes);

    e.execute("track.freeze", &json!({"track": track, "value": true})).unwrap();
    let error = e.execute("mix.insert_bypass", &json!({"track": track, "slot": 1, "value": false})).unwrap_err().to_string();
    assert!(error.contains("Unfreeze `Distinct channels` before editing cached insert B"), "{error}");
    e.execute("track.freeze", &json!({"track": track, "value": false})).unwrap();
    e.execute("clip.gain", &json!({"clips": [clip], "db": -6.0})).unwrap();
    assert_eq!(e.session().find_clip(clip).unwrap().1.gain_db, -6.0);
}

#[test]
fn auxiliary_freeze_caches_routed_impulses_and_insert_tails_with_live_mix_alignment() {
    let mut session = Session::new("Auxiliary freeze fixture", SampleRate::new(8_000).unwrap());
    let bus = session.add_bus("Routed impulse", ChannelFormat::Stereo);
    let source_track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Transient"));
    let aux = session.add_track(TrackKind::Aux, ChannelFormat::Stereo, Some("Echo return"));
    let mut pcm = vec![vec![0.0; 64]; 2];
    pcm[0][8] = 0.5;
    pcm[1][8] = -0.4;
    let audio = io::add_source(&mut session, "Synthesized transient", AudioBuffer { sample_rate: 8_000, channels: pcm }, None, FileFormat::Wav);
    let clip = session.new_clip_id();
    let start = 4_096;
    soundcraft_engine::edit::place_clip(&mut session, source_track, Clip::audio(clip, "Transient", audio, 0, start, 64));
    let source = session.track_mut(source_track).unwrap();
    source.mixer.output = Route::Bus(bus);
    let mut upstream = Insert::new("compressor");
    upstream.params.insert("lookahead".into(), 5.0);
    source.mixer.inserts[0] = Some(upstream);
    let returned = session.track_mut(aux).unwrap();
    returned.mixer.input = Route::Bus(bus);
    let mut lookahead = Insert::new("compressor");
    lookahead.params.insert("lookahead".into(), 10.0);
    returned.mixer.inserts[0] = Some(lookahead);
    let mut delay = Insert::new("mod_delay");
    delay.params.extend([("mix".into(), 50.0), ("feedback".into(), 0.0)]);
    returned.mixer.inserts[1] = Some(delay);
    assert!(returned.clips().is_empty());

    let mut e = Engine::new(session);
    let range = Range::new(0, 8_192);
    let original = e.session_arc();
    let live_pcm = soundcraft_mix::render_range(&original, range, 1_024);
    for index in [start + 8, start + 2_008] {
        assert!(live_pcm[0][index as usize] > 0.15 && live_pcm[1][index as usize] < -0.1, "routed dry signal and tail must both exist");
    }
    let mut mix = soundcraft_mix::MixEngine::new(8_000.0, 1024);
    assert_eq!(mix.reported_path_latency(&original, 0), 120);
    e.execute("track.freeze", &json!({"track": aux})).unwrap();
    let frozen = e.session_arc();
    let track = frozen.track(aux).unwrap();
    let cache = soundcraft_model::freeze::cache(&frozen, track).unwrap();
    assert!(frozen.pool.contains(cache.source));
    assert_eq!(track.mixer, original.track(aux).unwrap().mixer);
    assert_eq!(mix.reported_path_latency(e.session(), 0), 40);
    assert_audio_eq(&soundcraft_mix::render_range(e.session(), range, 1024), &live_pcm);

    let error = e.execute("clip.gain", &json!({"clips": [clip], "db": -8.0})).unwrap_err().to_string();
    assert!(error.contains("Unfreeze `Echo return` before editing its routed input audio"), "{error}");
    assert!(Arc::ptr_eq(&e.session_arc(), &frozen));
    e.execute("mix.volume", &json!({"track": aux, "db": -6.0})).unwrap();
    let attenuated = soundcraft_mix::render_range(e.session(), range, 1024);
    assert!(attenuated[0][(start + 2_008) as usize] < live_pcm[0][(start + 2_008) as usize] * 0.55);
    e.execute("track.freeze", &json!({"track": aux, "value": false})).unwrap();
    let unfrozen = e.session().track(aux).unwrap();
    assert_eq!(unfrozen.mixer.input, Route::Bus(bus));
    assert_eq!(unfrozen.mixer.inserts, original.track(aux).unwrap().mixer.inserts);
    assert_eq!(mix.reported_path_latency(e.session(), 0), 120);
    assert_audio_eq(&soundcraft_mix::render_range(e.session(), range, 1024), &attenuated);
}

#[test]
fn commit_selection_preserves_its_project_position_and_wet_preceding_context() {
    let mut s = Session::new("Selected wet impulse fixture", SampleRate::new(8_000).unwrap());
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Selected echoes"));
    let mut stereo = vec![vec![0.0f32; 64]; 2];
    stereo[0][8] = 0.7;
    stereo[1][8] = -0.4;
    let source = io::add_source(&mut s, "Original impulse", AudioBuffer { sample_rate: 8_000, channels: stereo }, None, FileFormat::Wav);
    for (at, name) in [(8_000, "Before"), (10_064, "Inside"), (14_000, "After")] {
        let clip = s.new_clip_id();
        soundcraft_engine::edit::place_clip(&mut s, track, Clip::audio(clip, name, source, 0, at, 64));
    }
    let mut delay = Insert::new("mod_delay");
    delay.params.extend([("feedback".into(), 0.0), ("mix".into(), 50.0)]);
    s.track_mut(track).unwrap().mixer.inserts[0] = Some(delay);
    let selected = Range::new(10_000, 11_000);
    s.edit.selection = selected;
    s.edit.selected_tracks = vec![track];
    let mut e = Engine::new(s);
    let before = e.session_arc();
    let full_range = Range::new(0, 16_256);
    let continuous = soundcraft_mix::render_track_pre_fader(&before, track, full_range);
    let expected: Vec<_> = continuous.iter().map(|channel| channel[selected.start as usize..selected.end as usize].to_vec()).collect();
    assert!(continuous[0][8_008] > 0.3 && continuous[0][14_008] > 0.3, "the fixture has content outside the selection");
    assert!(expected[0][8] > 0.3, "the pre-selection impulse spills into the selection");

    let result = e.execute("track.commit", &json!({"selection": true})).unwrap();
    let output = TrackId(result["tracks"][0].as_u64().unwrap());
    let [clip] = e.session().track(output).unwrap().clips() else { panic!("expected one selected region") };
    assert_eq!(clip.range(), selected);
    assert_eq!(clip.source_offset(), 0);
    assert_audio_eq(&committed_audio(&e, output).channels, &expected);
    let projected = soundcraft_mix::render_clips(e.session(), output, full_range);
    assert!(projected[0][..selected.start as usize].iter().chain(&projected[0][selected.end as usize..]).all(|sample| *sample == 0.0));
    assert!(e.undo());
    assert_eq!(e.session(), before.as_ref());

    let result =
        e.execute("track.commit", &json!({"track": track, "start": selected.start, "length": selected.len(), "preserve_clips": true})).unwrap();
    let output = TrackId(result["tracks"][0].as_u64().unwrap());
    let clips = e.session().track(output).unwrap().clips();
    assert_eq!(clips.len(), 2, "the leading delay and the chosen source are distinct edits");
    assert!(clips.iter().all(|clip| clip.start >= selected.start && clip.end() <= selected.end));
    assert_audio_eq(&committed_audio(&e, output).channels, &expected);
    let visible = soundcraft_mix::render_clips(e.session(), output, selected);
    for (sample, expected) in visible.iter().flatten().zip(expected.iter().flatten()) {
        assert!((sample - expected).abs() <= 0.000_032, "separate clips retain every sample above the tail noise floor");
    }
}

#[test]
fn commit_through_insert_bakes_only_the_prefix_with_live_suffix_at_its_original_slot() {
    use soundcraft_model::{AutoParam, AutomationMode};

    let (mut e, track, input) = fixture(ChannelFormat::Stereo);
    let t = e.session_mut().track_mut(track).unwrap();
    let mut suffix = Insert::new("compressor");
    suffix.params.insert("makeup".into(), 4.0);
    t.mixer.inserts[3] = Some(suffix);
    t.mixer.volume_db = -5.0;
    t.mixer.pan = vec![-0.5, 0.65];
    t.mixer.phase_invert = true;
    t.mixer.trim_db = -3.0;
    t.mixer.automation_mode = AutomationMode::Read;
    let param = AutoParam::Plugin { slot: 3, param: "makeup".into() };
    t.lane_mut(&param).set_point(0, 12.0);
    t.lane_mut(&param).set_point(1_024, 5.0);
    let original = e.session_arc();
    let range = Range::new(0, 2_048);
    let live_pcm = soundcraft_mix::render_range(&original, range, 1024);
    let mut no_suffix = original.as_ref().clone();
    no_suffix.track_mut(track).unwrap().mixer.inserts[3].as_mut().unwrap().bypass = true;
    let prefix_pcm = soundcraft_mix::render_range(&no_suffix, range, 1024);
    assert!(prefix_pcm.iter().flatten().zip(live_pcm.iter().flatten()).any(|(prefix, live)| (prefix - live).abs() > 0.001));

    let invalid = e.execute("track.commit", &json!({"track": track, "through_slot": 2}));
    assert!(invalid.unwrap_err().to_string().contains("there is no insert in slot 3"));
    assert!(Arc::ptr_eq(&e.session_arc(), &original));
    let result = e.execute("track.commit", &json!({"track": track, "through_slot": 0})).unwrap();
    let output = TrackId(result["tracks"][0].as_u64().unwrap());
    let committed = e.session().track(output).unwrap();
    let source = original.track(track).unwrap();
    assert!(committed.mixer.inserts[..3].iter().all(Option::is_none));
    assert_eq!(committed.mixer.inserts[3], source.mixer.inserts[3]);
    assert_eq!(committed.lane(&param), source.lane(&param));
    assert_eq!(committed.mixer.pan, source.mixer.pan);
    assert_eq!(committed.mixer.volume_db, source.mixer.volume_db);
    let rendered: Vec<_> = committed_audio(&e, output).channels.iter().map(|channel| channel[..SIGNAL_FRAMES].to_vec()).collect();
    let input_trim = 10.0_f32.powf(-3.0 / 20.0);
    let expected: Vec<_> = input.iter().map(|channel| channel.iter().map(|sample| sample * input_trim).collect()).collect();
    assert_audio_eq(&rendered, &expected);
    assert_audio_eq(&soundcraft_mix::render_range(e.session(), range, 1024), &live_pcm);

    e.execute("mix.insert_bypass", &json!({"track": output, "slot": 3, "value": true})).unwrap();
    assert_audio_eq(&soundcraft_mix::render_range(e.session(), range, 1024), &prefix_pcm);
    assert!(e.undo());
    assert!(e.undo());
    assert_eq!(e.session(), original.as_ref());

    let selected = Range::new(26, 106);
    let result = e.execute("track.commit", &json!({"track": track, "start": selected.start, "end": selected.end, "through_slot": 0})).unwrap();
    let output = TrackId(result["tracks"][0].as_u64().unwrap());
    assert_eq!(e.session().track(output).unwrap().clips()[0].range(), selected);
    let expected: Vec<_> = expected.iter().map(|channel| channel[selected.start as usize..selected.end as usize].to_vec()).collect();
    assert_audio_eq(&committed_audio(&e, output).channels, &expected);
}

#[test]
fn commit_source_disposition_preserves_requested_visibility_and_identical_generated_pcm() {
    let (mut e, track, pcm) = fixture(ChannelFormat::Stereo);
    let original = e.session_arc();
    let input = original.track(track).unwrap();
    let mut reference = None;
    for (action, inactive, hidden) in [("keep", false, false), ("inactive", true, false), ("hide_inactive", true, true)] {
        let result = e.execute("track.commit", &json!({"track": track, "source_action": action})).unwrap();
        let output = TrackId(result["tracks"][0].as_u64().unwrap());
        let mut expected_source = input.clone();
        expected_source.inactive = inactive;
        expected_source.hidden = hidden;
        assert_eq!(e.session().track(track), Some(&expected_source));
        let generated = &committed_audio(&e, output).channels;
        for (rendered, input) in generated.iter().zip(&pcm) {
            assert!(rendered.iter().zip(input).all(|(out, original)| (*out + *original).abs() < 0.000_001));
            assert!(rendered[SIGNAL_FRAMES..].iter().all(|sample| *sample == 0.0));
        }
        let same = reference.get_or_insert_with(|| generated.clone());
        assert_audio_eq(generated, same);
        assert!(e.undo());
        assert_eq!(e.session(), original.as_ref());
    }
    let invalid = e.execute("track.commit", &json!({"track": track, "source_action": "delete"}));
    assert!(invalid.unwrap_err().to_string().contains("`source_action` must be"));
    assert_eq!(e.session(), original.as_ref());
}

#[test]
fn grouped_commit_places_nonadjacent_sources_in_project_order_after_the_last_source() {
    let (mut e, first, first_input) = fixture(ChannelFormat::Stereo);
    let s = e.session_mut();
    let between = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Between"));
    let second = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Second source"));
    let after = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("After"));
    s.track_mut(after).unwrap().mixer.volume_db = -3.5;
    let second_input = vec![vec![0.0, 0.44, 0.03], vec![0.17, 0.0, -0.25]];
    let id = io::add_source(s, "Second generated PCM", AudioBuffer { sample_rate: 8_000, channels: second_input.clone() }, None, FileFormat::Wav);
    let clip = s.new_clip_id();
    soundcraft_engine::edit::place_clip(s, second, Clip::audio(clip, "Second impulse", id, 0, 80, 3));
    let before = e.session_arc();
    let initial_history = e.undo_history().len();
    let result = e.execute("track.commit", &json!({"tracks": [second, first], "placement": "grouped", "source_action": "keep"})).unwrap();
    let output: Vec<_> = result["tracks"].as_array().unwrap().iter().map(|item| TrackId(item.as_u64().unwrap())).collect();
    let [first_commit, second_commit] = output.as_slice() else { panic!("expected exactly two results") };
    let ids: Vec<_> = e.session().tracks.iter().map(|track| track.id).collect();
    assert_eq!(ids, [first, between, second, *first_commit, *second_commit, after]);
    for track in [first, between, second, after] {
        assert_eq!(e.session().track(track), before.track(track));
    }
    let first_audio = &committed_audio(&e, *first_commit).channels;
    for (printed, original) in first_audio.iter().zip(first_input) {
        assert!(printed.iter().zip(original).all(|(value, input)| (*value + input).abs() < 0.000_001));
    }
    let second_audio: Vec<_> = committed_audio(&e, *second_commit).channels.iter().map(|channel| channel[80..83].to_vec()).collect();
    assert_audio_eq(&second_audio, &second_input);
    assert_eq!(e.undo_history().len(), initial_history + 1);
    assert!(e.undo());
    assert_eq!(e.session(), before.as_ref());
}

#[test]
fn track_bounce_writes_only_the_frozen_track_and_leaves_project_and_linked_media_untouched() {
    let (mut e, target, original_pcm) = fixture(ChannelFormat::Stereo);
    let s = e.session_mut();
    let decoy = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Do not bounce"));
    let loud = io::add_source(
        s,
        "Unrelated generated signal",
        AudioBuffer { sample_rate: 8_000, channels: vec![vec![0.65; 256], vec![-0.7; 256]] },
        None,
        FileFormat::Wav,
    );
    let clip = s.new_clip_id();
    soundcraft_engine::edit::place_clip(s, decoy, Clip::audio(clip, "Unrelated", loud, 0, 0, 256));
    s.track_mut(target).unwrap().mixer.volume_db = -12.0;
    s.track_mut(target).unwrap().hidden = true;
    e.execute("track.freeze", &json!({"track": target})).unwrap();

    let temp = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-track-bounce").unwrap();
    let document = temp.join("Project.scraft");
    io::save_session(&mut e, document.to_str().unwrap()).unwrap();
    let original = e.session_arc();
    let source = original.track(target).unwrap().clips()[0].source().unwrap();
    let location = io::stored_path(&original.source(source).unwrap().path, &document).unwrap();
    let unchanged_input = std::fs::read(&location).unwrap();
    let depth = e.undo_history().len();
    let bounce = temp.join("One Track.wav");
    let result = e.execute("track.bounce", &json!({"track": target, "path": bounce, "start": 0, "end": 256, "bit_depth": "32f"})).unwrap();
    assert_eq!(result["frames"], 256);
    let bytes = std::fs::read(&bounce).unwrap();
    assert_eq!(result["bytes"].as_u64().unwrap(), bytes.len() as u64);
    let (_, decoded) = craft_audio::decode(&bytes, Some("wav")).unwrap();
    let expected: Vec<Vec<_>> =
        original_pcm.iter().map(|samples| samples.iter().map(|sample| -*sample).chain(std::iter::repeat_n(0.0, 128)).collect()).collect();
    assert_audio_eq(&decoded.channels, &expected);
    assert!(Arc::ptr_eq(&e.session_arc(), &original));
    assert_eq!(e.undo_history().len(), depth);
    assert!(!e.is_dirty());
    assert_eq!(std::fs::read(&location).unwrap(), unchanged_input);

    let error = e.execute("track.bounce", &json!({"track": target, "path": location, "replace": true})).unwrap_err().to_string();
    assert!(error.contains("source files"), "{error}");
    assert_eq!(std::fs::read(&location).unwrap(), unchanged_input);
    let exists = e.execute("track.bounce", &json!({"track": target, "path": bounce})).unwrap_err().to_string();
    assert!(exists.contains("already exists"), "{exists}");
    assert_eq!(std::fs::read(&bounce).unwrap(), bytes);
    assert!(Arc::ptr_eq(&e.session_arc(), &original));
    std::fs::remove_dir_all(temp).unwrap();
}

#[test]
fn track_bounce_can_include_or_omit_live_volume_and_pan_automation() {
    use soundcraft_model::{AutoParam, AutomationMode};

    const FRAMES: usize = 4_096;
    let mut s = Session::new("Frozen mix automation", SampleRate::new(8_000).unwrap());
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Panning tone"));
    let signal: Vec<_> = (0..FRAMES).map(|frame| if frame % 2 == 0 { 0.4 } else { -0.4 }).collect();
    let source =
        io::add_source(&mut s, "Generated bipolar signal", AudioBuffer { sample_rate: 8_000, channels: vec![signal.clone()] }, None, FileFormat::Wav);
    let clip = s.new_clip_id();
    soundcraft_engine::edit::place_clip(&mut s, track, Clip::audio(clip, "Original mono signal", source, 0, 0, FRAMES as i64));
    let t = s.track_mut(track).unwrap();
    t.mixer.automation_mode = AutomationMode::Read;
    let volume = t.lane_mut(&AutoParam::Volume);
    volume.set_point(0, -12.0);
    volume.set_point(3_072, 0.0);
    let pan = t.lane_mut(&AutoParam::Pan(0));
    pan.set_point(0, -1.0);
    pan.set_point(3_072, 1.0);
    let mut e = Engine::new(s);
    e.execute("track.freeze", &json!({"track": track})).unwrap();
    let before = e.session_arc();
    let range = Range::new(0, FRAMES as i64);
    let heard = soundcraft_mix::render_range(&before, range, 1024);
    assert!(heard[0][0] > 0.09 && heard[0][0] < 0.11 && heard[1][0].abs() < 0.000_001);
    assert!(heard[0][3_100].abs() < 0.000_001 && heard[1][3_100] > 0.39);

    let temp = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-track-bounce-mix-controls").unwrap();
    for include_mix_controls in [false, true] {
        let path = temp.join(if include_mix_controls { "Post.wav" } else { "Pre.wav" });
        e.execute(
            "track.bounce",
            &json!({"track": track, "path": path, "start": range.start, "end": range.end,
            "bit_depth": "32f", "include_mix_controls": include_mix_controls}),
        )
        .unwrap();
        let (_, bounce) = craft_audio::decode(&std::fs::read(&path).unwrap(), Some("wav")).unwrap();
        if include_mix_controls {
            assert_audio_eq(&bounce.channels, &heard);
        } else {
            assert_audio_eq(&bounce.channels, std::slice::from_ref(&signal));
        }
        assert!(Arc::ptr_eq(&e.session_arc(), &before));
    }
    std::fs::remove_dir_all(temp).unwrap();
}

#[test]
fn commit_can_bake_or_retain_volume_pan_and_mute_automation_with_equivalent_pcm() {
    use soundcraft_model::{AutoParam, AutomationMode};

    let span = Range::new(0, 4_096);
    let mut s = Session::new("Generated mix automation", SampleRate::new(8_000).unwrap());
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Moving track"));
    let signal: Vec<_> = (0..span.len()).map(|frame| if frame % 2 == 0 { 0.4 } else { -0.4 }).collect();
    let source =
        io::add_source(&mut s, "Original bipolar signal", AudioBuffer { sample_rate: 8_000, channels: vec![signal.clone()] }, None, FileFormat::Wav);
    let clip = s.new_clip_id();
    soundcraft_engine::edit::place_clip(&mut s, track, Clip::audio(clip, "Original mono", source, 0, 0, span.len()));
    s.edit.values.insert(soundcraft_model::STEREO_PAN_DEPTH.into(), -6.0);
    let t = s.track_mut(track).unwrap();
    t.mixer.inserts[0] = Some(Insert::new("invert"));
    t.mixer.automation_mode = AutomationMode::Read;
    for (param, points) in [
        (AutoParam::Volume, [(0, -12.0), (1_024, -9.0), (2_048, -3.0), (3_072, 0.0)]),
        (AutoParam::Pan(0), [(0, -1.0), (1_024, -0.3), (2_048, 0.3), (3_072, 1.0)]),
        (AutoParam::Mute, [(0, 0.0), (1_024, 1.0), (2_048, 1.0), (3_072, 0.0)]),
    ] {
        let lane = t.lane_mut(&param);
        for (at, value) in points {
            lane.set_point(at, value);
        }
    }
    let mut e = Engine::new(s);
    e.execute("track.freeze", &json!({"track": track})).unwrap();
    let before = e.session_arc();
    let heard = soundcraft_mix::render_range(&before, span, 1024);
    assert!(heard[0][0] < -0.09 && heard[1][0].abs() < 0.000_001);
    assert!(heard.iter().all(|channel| channel[1_500] == 0.0));
    assert!(heard[0][3_200].abs() < 0.000_001 && heard[1][3_200] < -0.39);

    for mode in ["editable", "bake"] {
        let result = e.execute("track.commit", &json!({"track": track, "mix_automation": mode, "start": span.start, "end": span.end})).unwrap();
        let output = TrackId(result["tracks"][0].as_u64().unwrap());
        let committed = e.session().track(output).unwrap();
        let printed = &committed_audio(&e, output).channels;
        if mode == "bake" {
            assert_eq!(committed.format, ChannelFormat::Stereo);
            assert_eq!(committed.mixer.volume_db, 0.0);
            assert!(!committed.mixer.mute && committed.automation.is_empty());
            assert_eq!(committed.mixer.pan, [-1.0, 1.0]);
            assert_audio_eq(printed, &heard);
        } else {
            assert_eq!(committed.format, ChannelFormat::Mono);
            assert_eq!(committed.automation, before.track(track).unwrap().automation);
            let expected = vec![signal.iter().map(|sample| -*sample).collect()];
            assert_audio_eq(printed, &expected);
        }
        assert_audio_eq(&soundcraft_mix::render_range(e.session(), span, 1024), &heard);
        assert!(e.session().track(track).unwrap().frozen);
        assert!(e.undo());
        assert_eq!(e.session(), before.as_ref());
    }
}

#[test]
fn commit_independently_copies_send_routing_and_group_memberships() {
    use soundcraft_model::{AutoParam, AutomationMode, inactive_send_flag};

    let (mut e, track, signal) = fixture(ChannelFormat::Stereo);
    let s = e.session_mut();
    let peer = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Linked peer"));
    let unrelated = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Unrelated"));
    let main = s.add_bus("Primary path", ChannelFormat::Stereo);
    let reverb = s.add_bus("Return", ChannelFormat::Stereo);
    let t = s.track_mut(track).unwrap();
    t.mixer.output = Route::Bus(main);
    let mut send = SendSlot::new(Route::Bus(reverb));
    send.level_db = -9.0;
    send.pre_fader = true;
    t.mixer.sends[0] = Some(send.clone());
    send.level_db = -15.0;
    t.mixer.sends[2] = Some(send);
    t.mixer.automation_mode = AutomationMode::Read;
    let send_level = AutoParam::SendLevel(0);
    t.lane_mut(&send_level).set_point(0, -10.0);
    t.lane_mut(&send_level).set_point(64, -4.0);
    s.edit.set_flag(&inactive_send_flag(track, 2), true);
    e.execute("track.group", &json!({"tracks": [track, peer], "name": "Linked", "mix_controls": ["volume"]})).unwrap();
    e.execute("track.group", &json!({"tracks": [unrelated], "name": "Separate"})).unwrap();
    let before = e.session_arc();
    let audible = Range::new(0, SIGNAL_FRAMES as i64);
    let input_return = soundcraft_mix::render_bus(&before, reverb, audible, 1024);
    assert!(input_return.iter().flatten().any(|sample| sample.abs() > 0.002));

    for copy_sends in [false, true] {
        for copy_groups in [false, true] {
            let result = e
                .execute("track.commit", &json!({"track": track, "source_action": "keep", "copy_sends": copy_sends, "copy_groups": copy_groups}))
                .unwrap();
            let output = TrackId(result["tracks"][0].as_u64().unwrap());
            let committed = e.session().track(output).unwrap();
            let input = before.track(track).unwrap();
            assert_eq!(committed.mixer.output, Route::Bus(main));
            if copy_sends {
                assert_eq!(committed.mixer.sends, input.mixer.sends);
                assert_eq!(committed.lane(&send_level), input.lane(&send_level));
                assert!(e.session().edit.flag(&inactive_send_flag(output, 2)));
            } else {
                assert!(committed.mixer.sends.iter().all(Option::is_none));
                assert!(committed.lane(&send_level).is_none());
                assert!(!e.session().edit.flag(&inactive_send_flag(output, 2)));
            }
            let mut groups = before.groups.clone();
            if copy_groups {
                groups[0].members.insert(1, output);
            }
            assert_eq!(e.session().groups, groups);
            assert_eq!(e.session().busses, before.busses);
            for id in [track, peer, unrelated] {
                assert_eq!(e.session().track(id), before.track(id));
            }
            for (actual, input) in committed_audio(&e, output).channels.iter().zip(&signal) {
                assert!(actual.iter().zip(input).all(|(actual, input)| (*actual + input).abs() < 0.000_001));
            }
            let expected_return: Vec<Vec<_>> =
                input_return.iter().map(|samples| samples.iter().map(|sample| if copy_sends { 2.0 * sample } else { *sample }).collect()).collect();
            assert_audio_eq(&soundcraft_mix::render_bus(e.session(), reverb, audible, 1024), &expected_return);
            e.execute("mix.volume", &json!({"track": output, "delta_db": -6.0})).unwrap();
            assert_eq!(e.session().track(peer).unwrap().mixer.volume_db, if copy_groups { -6.0 } else { 0.0 });
            assert_eq!(e.session().track(unrelated), before.track(unrelated));
            assert!(e.undo());
            assert!(e.undo());
            assert_eq!(e.session(), before.as_ref());
        }
    }
}

#[test]
fn commit_retains_track_timebase_input_and_solo_safe_without_running_rendered_inserts_twice() {
    let (mut e, track, _) = fixture(ChannelFormat::Stereo);
    let s = e.session_mut();
    let parked = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Soloed track"));
    s.track_mut(parked).unwrap().mixer.solo = true;
    let live = s.track_mut(track).unwrap();
    live.ticks_timebase = true;
    live.mixer.input = Route::Hardware("In 3-4".into());
    live.mixer.solo_safe = true;
    // Input assignments survive, while record-arm and monitoring stay off on the result.
    live.mixer.input_monitor = true;
    let start = 4_000;
    live.playlist_mut().unwrap().clips[0].start = start;
    let area = Range::new(start, start + SIGNAL_FRAMES as i64);
    let before = e.session_arc();
    let heard = soundcraft_mix::render_range(&before, area, 1_024);
    assert!(heard.iter().flatten().any(|sample| sample.abs() > 0.005));

    for automation in [None, Some("editable"), Some("bake")] {
        let mut request = json!({"track": track, "start": area.start, "end": area.end});
        if let Some(automation) = automation {
            request["mix_automation"] = json!(automation);
        }
        let result = e.execute("track.commit", &request).unwrap();
        let output = TrackId(result["tracks"][0].as_u64().unwrap());
        let committed = e.session().track(output).unwrap();
        assert!(committed.ticks_timebase && committed.mixer.solo_safe);
        assert_eq!(committed.mixer.input, Route::Hardware("In 3-4".into()));
        assert!(!committed.mixer.record_arm && !committed.mixer.input_monitor);
        assert!(committed.mixer.inserts.iter().all(Option::is_none));
        assert_audio_eq(&soundcraft_mix::render_range(e.session(), area, 1024), &heard);
        e.execute("event.move_song_start", &json!({"to": 2_048})).unwrap();
        let moved = e.session().track(output).unwrap().clips()[0].range();
        assert_eq!(moved.start, area.start + 2_048);
        assert_audio_eq(&soundcraft_mix::render_range(e.session(), moved, 1024), &heard);
        assert!(e.undo());
        assert!(e.undo());
        assert_eq!(e.session(), before.as_ref());
    }
}

#[test]
fn freeze_by_type_processes_only_eligible_tracks_and_reverses_as_one_transaction() {
    use soundcraft_midi::{Note, Sequence};

    let (mut e, audio, _) = fixture(ChannelFormat::Stereo);
    let s = e.session_mut();
    let bus = s.add_bus("Offline echo input", ChannelFormat::Stereo);
    s.track_mut(audio).unwrap().mixer.output = Route::Bus(bus);
    let other_audio = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Inactive with content"));
    let empty_audio = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("No media"));
    let source = s.track(audio).unwrap().clips()[0].source().unwrap();
    let clip = s.new_clip_id();
    soundcraft_engine::edit::place_clip(s, other_audio, Clip::audio(clip, "Original source", source, 0, 0, SIGNAL_FRAMES as i64));
    s.track_mut(other_audio).unwrap().inactive = true;
    let aux = s.add_track(TrackKind::Aux, ChannelFormat::Stereo, Some("Echo return"));
    let t = s.track_mut(aux).unwrap();
    t.mixer.input = Route::Bus(bus);
    let mut delay = Insert::new("mod_delay");
    delay.params.extend([("mix".into(), 50.0), ("feedback".into(), 0.0)]);
    t.mixer.inserts[0] = Some(delay);
    let synth = s.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Playable but excluded"));
    let clip = s.new_clip_id();
    let mut notes = Sequence::default();
    notes.notes.push(Note { pitch: 64, velocity: 90, channel: 0, release_velocity: 64, muted: false, start: 0, length: 240 });
    let t = s.track_mut(synth).unwrap();
    t.instrument = Some(Insert::new("subtractive_synth"));
    t.mixer.output = Route::None;
    t.playlist_mut().unwrap().clips.push(Clip::midi(clip, "Generated MIDI", 0, 2_048, notes));
    s.edit.selected_tracks = vec![synth];
    let before = e.session_arc();
    let range = Range::new(0, 4_096);
    let live = soundcraft_mix::render_range(&before, range, 1024);
    assert!(live.iter().flatten().any(|sample| sample.abs() > 0.001));

    let args = json!({"types": ["audio", "aux"], "value": true});
    let result = e.execute("track.freeze_all", &args).unwrap();
    assert_eq!(result["tracks"], json!([audio, aux]));
    assert_eq!(e.run("track.freeze_status").unwrap()["count"], 2);
    for id in [audio, aux] {
        assert!(e.session().track(id).unwrap().frozen);
    }
    for id in [other_audio, empty_audio, synth] {
        assert_eq!(e.session().track(id), before.track(id));
    }
    assert_audio_eq(&soundcraft_mix::render_range(e.session(), range, 1024), &live);
    assert_eq!(e.undo_history().len(), 1);
    assert!(e.undo());
    assert_eq!(e.session(), before.as_ref());
    assert_eq!(e.run("track.freeze_status").unwrap()["count"], 0);
    assert!(e.redo());
    assert_eq!(e.run("track.freeze_status").unwrap()["count"], 2);

    let result = e.execute("track.freeze_all", &json!({"types": ["audio", "aux"], "value": false})).unwrap();
    assert_eq!(result["tracks"], json!([audio, aux]));
    assert_eq!(e.run("track.freeze_status").unwrap()["count"], 0);
    assert_audio_eq(&soundcraft_mix::render_range(e.session(), range, 1024), &live);
    assert!(e.undo());
    assert_eq!(e.run("track.freeze_status").unwrap()["count"], 2);
    assert!(e.undo());
    assert_eq!(e.session(), before.as_ref());

    e.session_mut().track_mut(aux).unwrap().mixer.inserts[0] = Some(Insert::new("fixture_unavailable_insert"));
    let broken = e.session_arc();
    let history = e.undo_history().len();
    let error = e.execute("track.freeze_all", &args).unwrap_err().to_string();
    assert!(error.contains("Echo return"), "{error}");
    assert!(Arc::ptr_eq(&e.session_arc(), &broken));
    assert_eq!(e.undo_history().len(), history);
    assert_eq!(e.run("track.freeze_status").unwrap()["count"], 0);
}

#[test]
fn track_commit_writes_chosen_pcm_precision_and_preserves_float_headroom_after_reopen() {
    let (mut e, source, _) = fixture(ChannelFormat::Stereo);
    let track = e.session_mut().track_mut(source).unwrap();
    track.mixer.trim_db = 20.0;
    let (left, right) = (-1.371_281, 0.123_456_7);
    let signal = io::add_source(
        e.session_mut(),
        "Headroom",
        AudioBuffer { sample_rate: 8_000, channels: vec![vec![left; 128], vec![right; 128]] },
        None,
        FileFormat::Wav,
    );
    let clip = e.session_mut().new_clip_id();
    e.session_mut().track_mut(source).unwrap().playlist_mut().unwrap().clips = vec![Clip::audio(clip, "Headroom", signal, 0, 0, 128)];
    let snapshot = e.session_arc();
    let history = e.undo_history().len();
    assert!(e.execute("track.commit", &json!({"track": source, "bit_depth": 12})).unwrap_err().to_string().contains("bit_depth"));
    assert!(Arc::ptr_eq(&snapshot, &e.session_arc()));
    assert_eq!(e.undo_history().len(), history);

    let commits: Vec<_> = [json!(16), json!("24"), json!("32f")]
        .into_iter()
        .map(|precision| {
            let result = e
                .execute("track.commit", &json!({"track": source, "source_action": "keep", "bit_depth": precision, "start": 0, "end": 128}))
                .unwrap();
            TrackId(result["tracks"][0].as_u64().unwrap())
        })
        .collect();
    assert!(e.undo());
    assert!(e.session().track(commits[2]).is_none());
    assert!(e.redo());
    assert_eq!(e.session().track(source), snapshot.track(source));
    let original = &snapshot.pool.get(signal).unwrap().buffer;
    let dir = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-commit-precision").unwrap();
    let document = dir.join("Precision.scraft");
    io::save_session(&mut e, document.to_str().unwrap()).unwrap();

    let mut reopened = Engine::default();
    assert!(io::open_session(&mut reopened, document.to_str().unwrap()).unwrap().is_empty());
    let copy = dir.join("Copy").join("Copy.scraft");
    io::save_session(&mut reopened, copy.to_str().unwrap()).unwrap();
    assert_audio_eq(&reopened.session().pool.get(signal).unwrap().buffer.channels, &original.channels);
    for (id, width, scale) in [(commits[0], 16, 32_768.0_f32), (commits[1], 24, 8_388_608.0), (commits[2], 32, 0.0)] {
        for (project, path) in [(&e, &document), (&reopened, &copy)] {
            let media = project.session().track(id).unwrap().clips()[0].source().unwrap();
            let desc = project.session().source(media).unwrap();
            let wav = std::fs::read(io::stored_path(&desc.path, path).unwrap()).unwrap();
            let fmt = wav.windows(4).position(|tag| tag == b"fmt ").unwrap() + 8;
            assert_eq!(u16::from_le_bytes(wav[fmt + 14..fmt + 16].try_into().unwrap()), width);
            let (info, decoded) = craft_audio::decode(&wav, Some("wav")).unwrap();
            if scale == 0.0 {
                assert_eq!(info.sample_format, craft_audio::SampleFormat::Float32);
                assert!((decoded.channels[0][42] + left * 10.0).abs() < 1.0e-5);
            } else {
                assert_eq!(decoded.channels[0][42], 1.0 - scale.recip());
                assert!((decoded.channels[1][42] + 1.0).abs() < f32::EPSILON);
            }
            assert_audio_eq(&decoded.channels, &committed_audio(&e, id).channels);
            assert_audio_eq(&decoded.channels, &committed_audio(&reopened, id).channels);
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn render_midi_clip_isolates_one_instrument_region_and_keeps_the_notes_editable() {
    use soundcraft_midi::{Note, Sequence};

    let rate = SampleRate::new(8_000).unwrap();
    let mut session = Session::new("Original MIDI rendering fixture", rate);
    let instrument = session.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Synth"));
    let target = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Print"));
    let wrong = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Wrong layout"));
    let selected = session.new_clip_id();
    let unrelated = session.new_clip_id();
    let sequence = |pitch| Sequence {
        notes: vec![Note { start: 0, length: 480, pitch, velocity: 100, release_velocity: 64, muted: false, channel: 0 }],
        ..Sequence::default()
    };
    let clip = Clip::midi(selected, "Passage", 4_000, 4_000, sequence(60));
    let source = session.track_mut(instrument).unwrap();
    source.instrument = Some(Insert::new("subtractive_synth"));
    source.mixer.inserts[0] = Some(Insert::new("invert"));
    source.playlist_mut().unwrap().clips = vec![clip.clone(), Clip::midi(unrelated, "Other phrase", 4_512, 4_000, sequence(71))];
    let mut isolated = session.clone();
    isolated.track_mut(instrument).unwrap().playlist_mut().unwrap().clips.retain(|clip| clip.id == selected);
    let last = soundcraft_model::INSERT_SLOTS - 1;
    let expected = soundcraft_mix::render_track_insert_prefix(&isolated, instrument, clip.range(), last).unwrap();
    let both = soundcraft_mix::render_track_insert_prefix(&session, instrument, clip.range(), last).unwrap();
    assert!(expected.iter().flatten().any(|pcm| pcm.abs() > 0.01));
    assert!(both.iter().flatten().zip(expected.iter().flatten()).any(|(both, one)| (both - one).abs() > 0.01));
    let mut engine = Engine::new(session);
    let before = engine.session_arc();
    let count = engine.undo_history().len();
    assert!(engine.execute("clip.render_midi", &json!({"clip": selected, "track": wrong, "at": 2_000})).is_err());
    assert_eq!(engine.session(), before.as_ref());
    assert_eq!(engine.undo_history().len(), count);

    let printed = engine.execute("clip.render_midi", &json!({"clip": selected, "track": target, "at": 2_000})).unwrap();
    let printed = soundcraft_model::ClipId(printed["clip"].as_u64().unwrap());
    let rendered = engine.session().find_clip(printed).unwrap().1;
    assert_eq!((rendered.start, rendered.length), (2_000, clip.length));
    assert_eq!(engine.session().track(instrument), before.track(instrument));
    assert_audio_eq(&committed_audio(&engine, target).channels, &expected);
    assert_eq!(engine.undo_history().len(), count + 1);
    assert!(engine.undo());
    assert_eq!(engine.session(), before.as_ref());
    assert!(engine.redo());

    let temp = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-midi-copy").unwrap();
    let doc = temp.join("Rendered MIDI.scraft");
    io::save_session(&mut engine, doc.to_str().unwrap()).unwrap();
    let mut reopened = Engine::default();
    assert!(io::open_session(&mut reopened, doc.to_str().unwrap()).unwrap().is_empty());
    assert_eq!(reopened.session().find_clip(selected).unwrap().1, &clip);
    assert_audio_eq(&committed_audio(&reopened, target).channels, &expected);
    let midi = reopened.execute("midi.notes", &json!({"clip": selected})).unwrap();
    assert_eq!(midi["notes"][0]["pitch"], 60);
    std::fs::remove_dir_all(temp).unwrap();
}
