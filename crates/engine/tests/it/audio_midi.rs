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
