//! Edit › Copy Special › Audio as MIDI: pitch-track the selected audio into MIDI notes on the
//! clipboard (paste them onto a MIDI or instrument track).
use super::{CommandSpec, bad, has_range, range_param, tracks_required};

use crate::{Clipboard, Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_midi::{Note, Sequence};
use soundcraft_model::{Clip, ClipId};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            noundo "edit.copy_audio_as_midi", "Audio as MIDI", ["Edit", "Copy Special"], None,
            "{track?, start?, end?, mode?: pitched|percussive} — copy detected notes from the selected audio",
            has_range, audio_as_midi
        ),
        cmd!(
            noundo "edit.copy_percussion_as_midi", "Percussion as MIDI", ["Edit", "Copy Special"], None,
            "{track?, start?, end?} — copy percussion attacks with velocities based on their level",
            has_range, percussion_as_midi
        ),
    ]
}

const PITCHED: &str = "edit.copy_audio_as_midi";
const PERCUSSION: &str = "edit.copy_percussion_as_midi";

#[derive(Clone, Copy)]
enum Detection {
    Pitched,
    Percussive,
}

fn audio_as_midi(e: &mut Engine, p: &Value) -> Result<Value> {
    let mode = match p.get("mode") {
        None => Detection::Pitched,
        Some(value) if value.as_str() == Some("pitched") => Detection::Pitched,
        Some(value) if value.as_str() == Some("percussive") => Detection::Percussive,
        Some(_) => return Err(bad(PITCHED, "choose pitched or percussive detection")),
    };
    copy_detected(e, p, PITCHED, mode)
}

fn percussion_as_midi(e: &mut Engine, p: &Value) -> Result<Value> {
    copy_detected(e, p, PERCUSSION, Detection::Percussive)
}

fn copy_detected(e: &mut Engine, p: &Value, id: &str, mode: Detection) -> Result<Value> {
    let t = tracks_required(e, id, p)?.first().copied().ok_or_else(|| bad(id, "no track"))?;
    let r = range_param(e, id, p)?;
    if r.is_empty() {
        return Err(bad(id, "select some audio first"));
    }
    let s = e.session();
    if s.track(t).is_none_or(|x| x.kind != soundcraft_model::TrackKind::Audio) {
        return Err(bad(id, "select audio on an audio track"));
    }
    let r = crate::io::bounded_to_track(s, t, r);
    let audio = soundcraft_mix::render_clips(s, t, r);
    let (detected, channel, name) = match mode {
        Detection::Pitched => (pitched(&audio, s.sample_rate.hz()), 0, "Audio as MIDI"),
        Detection::Percussive => (percussive(audio, s.sample_rate.hz()), 9, "Percussion as MIDI"),
    };
    let base = s.tempo.samples_to_ticks(r.start, s.sample_rate);
    let mut seq = Sequence::default();
    for d in &detected {
        let a = s.tempo.samples_to_ticks(r.start + d.start as i64, s.sample_rate) - base;
        let b = s.tempo.samples_to_ticks(r.start + d.end as i64, s.sample_rate) - base;
        seq.notes.push(Note { pitch: d.pitch, velocity: d.velocity, release_velocity: 64, channel, start: a.max(0), length: (b - a).max(1) });
    }
    seq.sort();
    let count = seq.notes.len();
    let clip = Clip::midi(ClipId(0), name, 0, r.len(), seq);
    e.clipboard = Clipboard { tracks: vec![vec![clip]], automation: vec![Vec::new()], ..Clipboard::of_range(e.session(), r) };
    Ok(json!({"notes": count, "length": r.len()}))
}

fn pitched(audio: &[Vec<f32>], sample_rate: u32) -> Vec<soundcraft_dsp::pitch_detect::DetectedNote> {
    let n = audio.first().map_or(0, Vec::len);
    let k = audio.len().max(1) as f32;
    let mono: Vec<f32> = (0..n).map(|i| audio.iter().map(|c| c.get(i).copied().unwrap_or(0.0)).sum::<f32>() / k).collect();
    soundcraft_dsp::pitch_detect::audio_to_notes(&mono, sample_rate as f32)
}

fn percussive(mut audio: Vec<Vec<f32>>, sample_rate: u32) -> Vec<soundcraft_dsp::pitch_detect::DetectedNote> {
    let frames = audio.first().map_or(0, Vec::len);
    if frames == 0 {
        return Vec::new();
    }

    let sample_rate = sample_rate as usize;
    // Give the onset detector room to compare energy before and after either selection boundary.
    let padding = (sample_rate / 40).max(1);
    for channel in &mut audio {
        channel.splice(0..0, std::iter::repeat_n(0.0, padding));
        channel.resize(channel.len() + padding, 0.0);
    }
    let attacks = soundcraft_dsp::offline::detect_transients(&audio, sample_rate as f32, 0.65);
    let end = padding + frames;
    let level_window = (sample_rate / 100).max(1);
    let gate = (sample_rate * 35 / 1000).max(1);
    attacks
        .iter()
        .enumerate()
        .filter(|(_, at)| **at < end)
        .filter_map(|(index, &at)| {
            let attack = at.max(padding);
            let next = attacks.get(index + 1).copied().unwrap_or(end).min(end);
            let level_end = next.min(attack + level_window);
            let peak = audio
                .iter()
                .filter_map(|channel| channel.get(attack..level_end))
                .flatten()
                .filter(|sample| sample.is_finite())
                .map(|sample| sample.abs())
                .fold(0.0_f32, f32::max);
            (peak > 0.0 && next > attack).then(|| soundcraft_dsp::pitch_detect::DetectedNote {
                start: attack - padding,
                end: next.min(attack + gate) - padding,
                pitch: 36,
                velocity: (peak.min(1.0) * 127.0).round().clamp(1.0, 127.0) as u8,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_audio::AudioBuffer;
    use soundcraft_model::{ChannelFormat, TrackKind};

    #[test]
    fn copies_a_melody_as_midi_and_pastes_it() {
        let mut e = Engine::default();
        let sr = 48_000.0f32;
        let tone = |f: f32| -> Vec<f32> { (0..(0.4 * sr) as usize).map(|i| (i as f32 * f * std::f32::consts::TAU / sr).sin() * 0.5).collect() };
        let mut a = tone(220.0);
        a.extend(tone(330.0));
        let frames = a.len() as i64;
        let s = e.session_mut();
        let src = crate::io::add_source(s, "mel", AudioBuffer { sample_rate: 48_000, channels: vec![a] }, None, soundcraft_model::FileFormat::Wav);
        let t = s.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
        let cid = s.new_clip_id();
        crate::edit::place_clip(s, t, Clip::audio(cid, "mel", src, 0, 0, frames));
        let r = e.execute("edit.copy_audio_as_midi", &json!({"track": t.0, "start": 0, "end": frames})).unwrap();
        assert_eq!(r["notes"], 2, "{r}");
        let m = e.session_mut().add_track(TrackKind::Midi, ChannelFormat::Mono, None);
        e.execute("edit.paste", &json!({"track": m.0, "at": 0})).unwrap();
        let clip = e.session().track(m).unwrap().clips()[0].clone();
        match clip.content {
            soundcraft_model::ClipContent::Midi { sequence } => assert_eq!(sequence.notes.iter().map(|n| n.pitch).collect::<Vec<_>>(), vec![57, 64]),
            _ => panic!("expected MIDI"),
        }
    }
}
