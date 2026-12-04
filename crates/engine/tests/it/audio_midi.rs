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

#[test]
fn individual_and_consolidated_extraction_preserve_note_timing_and_the_gap_across_a_tempo_change() {
    let mut s = Session::default();
    let rate = s.sample_rate.hz();
    s.tempo.set_tempo(960, 82.0).unwrap();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Two takes"));
    let length = 13_000;
    let originals: Vec<_> = [(6167, 220.0, "Low take"), (43_619, 330.0, "High take")]
        .into_iter()
        .map(|(start, frequency, name)| {
            let frames = (0..length + 250).map(|frame| (std::f32::consts::TAU * frequency * frame as f32 / rate as f32).sin() * 0.43).collect();
            let source = io::add_source(&mut s, name, craft_audio::AudioBuffer { sample_rate: rate, channels: vec![frames] }, None, FileFormat::Wav);
            let clip = Clip::audio(s.new_clip_id(), name, source, 185, start, length);
            soundcraft_engine::edit::place_clip(&mut s, track, clip.clone());
            clip
        })
        .collect();
    let selection = Range::new(originals[0].start + 781, originals[1].end() - 1160);
    let get = |layout| {
        let mut engine = Engine::new(s.clone());
        let result = engine
            .execute(
                "edit.extract_audio_as_midi",
                &json!({
                    "track": track, "start": selection.start, "end": selection.end, "source": "mute", "layout": layout
                }),
            )
            .unwrap();
        assert_eq!(result["notes"], 2);
        assert_eq!(result["layout"], layout);
        let target = soundcraft_model::TrackId(result["track"].as_u64().unwrap());
        let clips = engine.session().track(target).unwrap().clips().to_vec();
        engine.execute("mix.instrument_param", &json!({"track": target, "param": "amp_release", "value": 20})).unwrap();
        (engine, target, clips)
    };
    let (individual, target, separate) = get("individual");
    let (consolidated, _, one) = get("consolidated");
    assert_eq!(
        separate.iter().map(|clip| clip.range()).collect::<Vec<_>>(),
        [Range::new(selection.start, originals[0].end()), Range::new(originals[1].start, selection.end),]
    );
    assert_eq!(separate.iter().map(|clip| clip.name.as_str()).collect::<Vec<_>>(), ["Low take", "High take"]);
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].range(), selection);

    let timeline = |parts: &[Clip]| {
        parts
            .iter()
            .flat_map(|clip| {
                let ClipContent::Midi { ref sequence } = clip.content else { panic!("MIDI output expected") };
                let base = s.tempo.samples_to_ticks(clip.start, s.sample_rate);
                sequence.notes.iter().map(move |note| (base + note.start, note.length, note.pitch, note.velocity))
            })
            .collect::<Vec<_>>()
    };
    let actual = timeline(&separate);
    assert_eq!(actual, timeline(&one));
    assert_eq!([actual[0].2, actual[1].2], [57, 64]);
    assert_eq!(actual[1].0, s.tempo.samples_to_ticks(originals[1].start, s.sample_rate));

    let each = soundcraft_mix::render_range(individual.session(), selection, 256);
    let together = soundcraft_mix::render_range(consolidated.session(), selection, 256);
    assert_eq!(each.iter().map(Vec::len).collect::<Vec<_>>(), together.iter().map(Vec::len).collect::<Vec<_>>());
    let difference = each.iter().zip(&together).flat_map(|(a, b)| a.iter().zip(b)).map(|(a, b)| (a - b).abs()).fold(0.0_f32, f32::max);
    assert!(difference < 1e-5, "rendered layouts differ by {difference}");
    let quiet = (originals[0].end() + 9000 - selection.start) as usize..(originals[1].start - 500 - selection.start) as usize;
    assert!(each[0][quiet].iter().all(|sample| sample.abs() < 1e-5));

    let (bytes, _) = io::session_bundle(individual.session()).unwrap();
    let mut reopened = Engine::default();
    io::open_session_bytes(&mut reopened, "Source boundaries", &bytes).unwrap();
    let regions = reopened.session().track(target).unwrap().clips();
    assert_eq!(regions, separate);
    assert_eq!(timeline(regions), actual);
}

#[test]
fn audio_drop_sounds_on_the_existing_instrument_at_the_drop_time_and_keeps_the_source() {
    use soundcraft_model::{Insert, TrackId};

    let mut s = Session::default();
    s.tempo.set_tempo(960, 81.0).unwrap();
    let rate = s.sample_rate.hz();
    let source_track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Recorded melody"));
    let instrument = s.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Existing synthesizer"));
    let audio_track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Ordinary target"));
    s.track_mut(instrument).unwrap().instrument = Some(Insert::new("subtractive_synth"));
    let tone = |frequency: f32| (0..13_000).map(move |frame| (std::f32::consts::TAU * frequency * frame as f32 / rate as f32).sin() * 0.5);
    let audio: Vec<_> = tone(220.0).chain(std::iter::repeat_n(0.0, 4800)).chain(tone(330.0)).collect();
    let length = audio.len() as i64;
    let source = io::add_source(
        &mut s,
        "Generated melody for drop",
        craft_audio::AudioBuffer { sample_rate: rate, channels: vec![audio] },
        None,
        FileFormat::Wav,
    );
    let original = Clip::audio(s.new_clip_id(), "Two notes", source, 0, 4800, length);
    soundcraft_engine::edit::place_clip(&mut s, source_track, original.clone());
    let mut e = Engine::new(s);
    let before = e.session_arc();
    let start = 60_317;
    let attempt_audio = e.execute("edit.drop_audio_as_midi", &json!({"clip": original.id, "track": audio_track, "at": start}));
    assert!(attempt_audio.is_err());
    assert_eq!(e.session(), before.as_ref());

    let done = e.execute("edit.drop_audio_as_midi", &json!({"clip": original.id, "track": instrument, "at": start})).unwrap();
    let result = soundcraft_model::ClipId(done["clip"].as_u64().unwrap());
    let (track, converted) = e.session().find_clip(result).unwrap();
    assert_eq!(track, instrument);
    assert_eq!(converted.range(), Range::new(start, start + length));
    let ClipContent::Midi { ref sequence } = converted.content else { panic!("MIDI output expected") };
    assert_eq!(sequence.notes.iter().map(|note| note.pitch).collect::<Vec<_>>(), [57, 64]);
    let s = e.session();
    let base = s.tempo.samples_to_ticks(start, s.sample_rate);
    let second = s.tempo.tick_to_samples(base + sequence.notes[1].start, s.sample_rate);
    assert!((second - (start + 17_800)).abs() < 2300, "{second}");
    assert_eq!(s.find_clip(original.id).unwrap(), (source_track, &original));
    assert_eq!(s.tracks.len(), 3);
    let span = Range::new(start - 400, start + length);
    let pcm = soundcraft_mix::render_range(s, span, 256);
    assert!(pcm[0][..370].iter().all(|sample| *sample == 0.0));
    assert!(pcm[0][700..10000].iter().any(|sample| sample.abs() > 0.01));
    assert!(pcm[0][(second - span.start) as usize + 1000..].iter().any(|sample| sample.abs() > 0.01));
    assert!(e.undo());
    assert_eq!(e.session(), before.as_ref());
    assert!(e.redo());
    e.execute("edit.move_clips", &json!({"clip": original.id, "track": audio_track, "to": 3000})).unwrap();
    let (track, moved) = e.session().find_clip(original.id).unwrap();
    assert_eq!(track, audio_track);
    assert_eq!(moved.start, 3000);
    assert_eq!(moved.source(), Some(source));
    assert_eq!(e.session().find_clip(result).map(|(track, _)| track), Some(TrackId(instrument.0)));
}
