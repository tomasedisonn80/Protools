//! A deterministic broadband burst fixture exercises onset detection without harmonic pitch.

use serde_json::json;
use soundcraft_engine::{Engine, io};
use soundcraft_model::{ChannelFormat, Clip, ClipContent, FileFormat, Session, TrackKind};
use soundcraft_time::Range;

fn pulses(frames: usize, events: &[(usize, f32)]) -> Vec<f32> {
    let mut audio = vec![0.0; frames];
    let mut noise = 0x5678_A1B9_u32;
    for &(at, level) in events {
        audio[at] = level;
        for i in 1..96.min(frames - at) {
            noise ^= noise << 13;
            noise ^= noise >> 17;
            noise ^= noise << 5;
            let sample = (noise as f64 / u32::MAX as f64 * 2.0 - 1.0) as f32;
            audio[at + i] = sample * level * (1.0 - i as f32 / 96.0);
        }
    }
    audio
}

#[test]
fn percussive_extraction_copies_broadband_hits_with_timing_velocity_and_no_stereo_cancellation() {
    let mut s = Session::default();
    let audio_track = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Original pulse recording"));
    let midi_track = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Copied drums"));
    let frames = 29_000;
    let events = [(0, 0.35), (4800, 0.8), (9600, 0.19), (19_200, 0.60), (28_948, 0.5)];
    let left = pulses(frames, &events);
    let stereo = vec![left.clone(), left.iter().map(|sample| -*sample).collect()];
    let rate = s.sample_rate.hz();
    let source = io::add_source(
        &mut s,
        "Original synthetic drum bursts",
        craft_audio::AudioBuffer { sample_rate: rate, channels: stereo.clone() },
        None,
        FileFormat::Wav,
    );
    let source_start = 4321;
    let clip = Clip::audio(s.new_clip_id(), "Pulse recording", source, 0, source_start, frames as i64);
    soundcraft_engine::edit::place_clip(&mut s, audio_track, clip.clone());
    let mut engine = Engine::new(s);
    let original = engine.session_arc();
    let params = json!({"track": audio_track, "start": source_start, "end": source_start + frames as i64});
    let pitched = engine.execute("edit.copy_audio_as_midi", &params).unwrap();
    assert_eq!(pitched["notes"], 0);
    let detected = engine.execute("edit.copy_percussion_as_midi", &params).unwrap();
    assert_eq!(detected["notes"], events.len(), "{detected}");
    assert_eq!(engine.session(), original.as_ref());
    let at = 56_200;
    engine.execute("edit.paste", &json!({"track": midi_track, "at": at})).unwrap();
    let session = engine.session();
    let midi = &session.track(midi_track).unwrap().clips()[0];
    let ClipContent::Midi { ref sequence } = midi.content else { panic!("MIDI output expected") };
    assert_eq!(midi.range(), Range::new(at, at + frames as i64));
    let original_tick = session.tempo.samples_to_ticks(source_start, session.sample_rate);
    for (note, (frame, amplitude)) in sequence.notes.iter().zip(events) {
        let wanted = session.tempo.samples_to_ticks(source_start + frame as i64, session.sample_rate) - original_tick;
        let tolerance = session.tempo.samples_to_ticks(source_start + frame as i64 + 72, session.sample_rate) - original_tick - wanted;
        assert!((note.start - wanted).abs() <= tolerance.max(1), "hit at {frame} appeared at tick {} instead of {wanted}", note.start);
        assert_eq!((note.pitch, note.channel), (36, 9));
        assert!((i16::from(note.velocity) - (amplitude * 127.0).round() as i16).abs() <= 1);
        assert!(note.length > 0);
    }
    assert_eq!(session.find_clip(clip.id).unwrap().1, &clip);
    assert_eq!(session.pool.get(source).unwrap().buffer.channels, stereo);
}

#[test]
fn extraction_creates_an_audible_instrument_at_source_time_and_mutes_only_the_source_clips() {
    let mut s = Session::default();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Original melody"));
    let rate = s.sample_rate.hz();
    let offset = 300;
    let frames = 16_000;
    let input: Vec<_> = (0..offset + frames + 200)
        .map(|i| {
            let time = i as f32 / rate as f32;
            (std::f32::consts::TAU * 220.0 * time).sin() * 0.43
        })
        .collect();
    let source = io::add_source(
        &mut s,
        "Original synthesized melody",
        craft_audio::AudioBuffer { sample_rate: rate, channels: vec![input.clone()] },
        None,
        FileFormat::Wav,
    );
    let clip = Clip::audio(s.new_clip_id(), "Original melody", source, offset, 7300, frames);
    let untouched = Clip::audio(s.new_clip_id(), "Another take", source, offset, 40_000, frames);
    for clip in [&clip, &untouched] {
        soundcraft_engine::edit::place_clip(&mut s, track, clip.clone());
    }
    let mut engine = Engine::new(s);
    let original = engine.session_arc();
    let silence = engine.execute("edit.extract_audio_as_midi", &json!({"track": track, "start": 0, "end": 4000, "source": "mute"})).unwrap_err();
    assert!(silence.to_string().contains("audible passage"));
    assert_eq!(engine.session(), original.as_ref());

    let span = Range::new(clip.start + 2000, clip.end() - 1200);
    let extracted = engine
        .execute(
            "edit.extract_audio_as_midi",
            &json!({
                "track": track, "start": span.start, "end": span.end, "kind": "instrument", "source": "mute"
            }),
        )
        .unwrap();
    let instrument = soundcraft_model::TrackId(extracted["track"].as_u64().unwrap());
    let saved = engine.session_arc();
    let target = saved.track(instrument).unwrap();
    assert_eq!(target.kind, TrackKind::Instrument);
    assert!(target.instrument.is_some());
    let output = &target.clips()[0];
    assert_eq!(output.range(), span);
    let ClipContent::Midi { ref sequence } = output.content else { panic!("MIDI output expected") };
    assert_eq!(sequence.notes.len(), 1);
    assert_eq!(sequence.notes[0].pitch, 57);
    assert_eq!(sequence.notes[0].start, 0);
    assert!(saved.find_clip(clip.id).unwrap().1.muted);
    assert_eq!(saved.find_clip(untouched.id).unwrap().1, &untouched);
    assert_eq!(saved.pool.get(source).unwrap().buffer.channels[0], input);
    let playing = soundcraft_mix::render_range(&saved, Range::new(span.start - 1000, span.end), 256);
    assert!(playing[0][..1000].iter().all(|sample| *sample == 0.0));
    assert!(playing[0][2000..].iter().any(|sample| sample.abs() > 0.01));
    assert!(engine.undo());
    assert_eq!(engine.session(), original.as_ref());
    assert!(engine.redo());
    assert_eq!(engine.session(), saved.as_ref());

    let (bytes, _) = io::session_bundle(engine.session()).unwrap();
    let mut opened = Engine::default();
    io::open_session_bytes(&mut opened, "Instrument extraction", &bytes).unwrap();
    assert_eq!(opened.session().track(instrument).unwrap().clips(), [output.clone()]);
    let reopened = soundcraft_mix::render_range(opened.session(), Range::new(span.start - 1000, span.end), 256);
    assert_eq!(reopened, playing);

    let mut keep = Engine::new(original.as_ref().clone());
    let result = keep.execute("edit.extract_audio_as_midi", &json!({"clip": clip.id, "kind": "midi"})).unwrap();
    let target = keep.session().track(soundcraft_model::TrackId(result["track"].as_u64().unwrap())).unwrap();
    assert_eq!(target.kind, TrackKind::Midi);
    assert_eq!(target.clips()[0].range(), clip.range());
    assert_eq!(keep.session().find_clip(clip.id).unwrap().1, &clip);
}
