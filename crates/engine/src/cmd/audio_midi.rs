//! Detect MIDI notes from source audio for the clipboard or a new track at the source timing.
use super::{CommandSpec, always, bad, clip_id, clip_ids_param, has_range, position_param, range_param, track_param, tracks_required};

use crate::{Clipboard, Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_midi::{Note, Sequence};
use soundcraft_model::{ChannelFormat, Clip, ClipId, Insert, Session, TrackId, TrackKind};
use soundcraft_time::{MAX_POSITION, Range, Samples};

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
        cmd!(
            "edit.extract_audio_as_midi",
            "Extract MIDI from Audio...",
            ["Edit"],
            None,
            "{track?, clips?, start?, end?, mode?: pitched|percussive, kind?: instrument|midi, source?: keep|mute, layout?: consolidated|individual} — create a new track aligned to the source audio",
            has_range,
            extract
        ),
        cmd!(
            "edit.drop_audio_as_midi",
            "Drop Audio as MIDI",
            [],
            None,
            "{clip, track, at, mode?: pitched|percussive} — convert one audio clip onto a MIDI or Instrument track",
            always,
            drop_audio
        ),
    ]
}

const PITCHED: &str = "edit.copy_audio_as_midi";
const PERCUSSION: &str = "edit.copy_percussion_as_midi";
const EXTRACT: &str = "edit.extract_audio_as_midi";
const DROP: &str = "edit.drop_audio_as_midi";

#[derive(Clone, Copy)]
enum Detection {
    Pitched,
    Percussive,
}

fn audio_as_midi(e: &mut Engine, p: &Value) -> Result<Value> {
    copy_detected(e, p, PITCHED, detection(p, PITCHED)?)
}

fn detection(p: &Value, command: &str) -> Result<Detection> {
    match p.get("mode") {
        None => Ok(Detection::Pitched),
        Some(value) if value.as_str() == Some("pitched") => Ok(Detection::Pitched),
        Some(value) if value.as_str() == Some("percussive") => Ok(Detection::Percussive),
        Some(_) => Err(bad(command, "choose pitched or percussive detection")),
    }
}

impl Detection {
    fn name(self) -> &'static str {
        match self {
            Self::Pitched => "Audio as MIDI",
            Self::Percussive => "Percussion as MIDI",
        }
    }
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
    let seq = sequence(s, r, audio, mode);
    let count = seq.notes.len();
    let clip = Clip::midi(ClipId(0), mode.name(), 0, r.len(), seq);
    let mut clipboard = Clipboard { automation: vec![Vec::new()], ..Clipboard::of_range(s, r) };
    clipboard.push_clips(s, r.start, vec![clip]);
    e.clipboard = clipboard;
    Ok(json!({"notes": count, "length": r.len()}))
}

fn sequence(s: &Session, r: Range, audio: Vec<Vec<f32>>, mode: Detection) -> Sequence {
    let (detected, channel) = match mode {
        Detection::Pitched => (pitched(&audio, s.sample_rate.hz()), 0),
        Detection::Percussive => (percussive(audio, s.sample_rate.hz()), 9),
    };
    let base = s.tempo.samples_to_ticks(r.start, s.sample_rate);
    let mut seq = Sequence::default();
    for d in &detected {
        let a = s.tempo.samples_to_ticks(r.start + d.start as i64, s.sample_rate) - base;
        let b = s.tempo.samples_to_ticks(r.start + d.end as i64, s.sample_rate) - base;
        seq.notes.push(Note { pitch: d.pitch, velocity: d.velocity, release_velocity: 64, muted: false, channel, start: a.max(0), length: (b - a).max(1) });
    }
    seq.sort();
    seq
}

#[derive(Clone, Copy)]
enum OutputLayout {
    Consolidated,
    Individual,
}

impl OutputLayout {
    fn parse(p: &Value) -> Result<Self> {
        match p.get("layout") {
            None => Ok(Self::Consolidated),
            Some(value) if value.as_str() == Some("consolidated") => Ok(Self::Consolidated),
            Some(value) if value.as_str() == Some("individual") => Ok(Self::Individual),
            Some(_) => Err(bad(EXTRACT, "choose consolidated or individual output clips")),
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Consolidated => "consolidated",
            Self::Individual => "individual",
        }
    }
}

struct SourceRegion<'a> {
    clip: &'a Clip,
    range: Range,
}

impl SourceRegion<'_> {
    fn sequence_at(&self, s: &Session, track: TrackId, at: Samples, mode: Detection, command: &str) -> Result<Sequence> {
        let clip = self.clip;
        let media =
            clip.source().and_then(|source| s.pool.get(source)).ok_or_else(|| bad(command, format!("audio for `{}` is unavailable", clip.name)))?;
        let width = s.track(track).map_or(1, |track| track.channels()).max(media.buffer.channels.len());
        crate::io::refuse_longer(s, command, &clip.name, "extract MIDI from", self.range.len(), crate::io::render_limit(width))?;
        let audio = soundcraft_mix::render_one_clip(s, track, clip.id, self.range);
        let destination = Range::new(at, at.saturating_add(self.range.len()));
        let mut sequence = sequence(s, destination, audio, mode);
        let tempo = &s.tempo;
        let base = tempo.samples_to_ticks(destination.start, s.sample_rate);
        let end = tempo.samples_to_ticks(destination.end, s.sample_rate);
        // The nearest tick can round outside the source edge. Use the last tick within the
        // region for the note-off so merging the regions keeps the same audible duration.
        let rounded_outside = tempo.tick_to_samples(end, s.sample_rate) > destination.end;
        let end = end.saturating_sub(i64::from(rounded_outside)).saturating_sub(base);
        for note in &mut sequence.notes {
            note.length = note.length.min(end.saturating_sub(note.start).max(1));
        }
        Ok(sequence)
    }
}

/// Whether the current clip and destination can accept a timed audio-to-MIDI drop.
pub fn audio_midi_drop_range(s: &Session, clip: ClipId, track: TrackId, at: Samples) -> Option<Range> {
    let (_, clip) = s.find_clip(clip)?;
    let target = s.track(track)?;
    if !clip.is_audio() || clip.muted || clip.length < 1 || !target.kind.is_midi() || target.inactive || target.frozen {
        return None;
    }
    let end = at.checked_add(clip.length)?;
    if at < 0 || end > MAX_POSITION {
        return None;
    }
    let range = Range::new(at, end);
    (!crate::edit::holds_locked(s, track, range)).then_some(range)
}

fn drop_audio(e: &mut Engine, p: &Value) -> Result<Value> {
    let id = clip_id(p, DROP)?;
    let target = track_param(e, DROP, p, "track")?.ok_or_else(|| bad(DROP, "choose a destination MIDI or Instrument track"))?;
    let at = position_param(e, DROP, p, "at")?.ok_or_else(|| bad(DROP, "enter the drop position"))?;
    let mode = detection(p, DROP)?;
    let s = e.session();
    let range = audio_midi_drop_range(s, id, target, at).ok_or_else(|| {
        bad(DROP, "drop an audible audio clip onto an available MIDI or Instrument track without locked clips in the destination range")
    })?;
    let (source, clip) = s.find_clip(id).ok_or_else(|| bad(DROP, "the source clip is unavailable"))?;
    let region = SourceRegion { clip, range: clip.range() };
    let sequence = region.sequence_at(s, source, at, mode, DROP)?;
    let notes = sequence.notes.len();
    if notes == 0 {
        return Err(bad(DROP, "no notes detected in the source audio"));
    }
    let name = clip.name.clone();
    let s = e.session_mut();
    let new_id = s.new_clip_id();
    crate::edit::place_clip(s, target, Clip::midi(new_id, name, range.start, range.len(), sequence));
    s.edit.selected_tracks = vec![target];
    s.edit.selected_clips = vec![new_id];
    super::tab::set_selection(s, range);
    Ok(json!({"track": target, "clip": new_id, "notes": notes, "start": range.start, "end": range.end}))
}

fn extract(e: &mut Engine, p: &Value) -> Result<Value> {
    let mode = detection(p, EXTRACT)?;
    let kind = match p.get("kind") {
        None => TrackKind::Instrument,
        Some(value) if value.as_str() == Some("instrument") => TrackKind::Instrument,
        Some(value) if value.as_str() == Some("midi") => TrackKind::Midi,
        Some(_) => return Err(bad(EXTRACT, "choose an Instrument or MIDI destination")),
    };
    let mute = match p.get("source") {
        None => false,
        Some(value) if value.as_str() == Some("keep") => false,
        Some(value) if value.as_str() == Some("mute") => true,
        Some(_) => return Err(bad(EXTRACT, "choose whether to keep or mute the source clips")),
    };
    let s = e.session();
    let (source, range, regions) = extraction_selection(e, p)?;
    if mute && regions.iter().any(|region| crate::edit::locked(region.clip)) {
        return Err(bad(EXTRACT, "unlock the source clips before muting them, or choose Keep source clips"));
    }
    let layout = OutputLayout::parse(p)?;
    let (output, count) = extract_regions(s, source, range, &regions, mode, layout)?;
    if count == 0 {
        return Err(bad(EXTRACT, "no notes detected in the source audio"));
    }
    let muted: Vec<_> = regions.iter().filter(|_| mute).map(|region| region.clip.id).collect();
    let name = format!("{} MIDI", s.track(source).map_or("Extracted", |source| source.name.as_str()));

    let s = e.session_mut();
    let format = if kind == TrackKind::Instrument { ChannelFormat::Stereo } else { ChannelFormat::Mono };
    let track = s.add_track(kind, format, Some(&name));
    let clips: Vec<_> =
        output.into_iter().map(|(name, range, sequence)| Clip::midi(s.new_clip_id(), name, range.start, range.len(), sequence)).collect();
    let ids: Vec<_> = clips.iter().map(|clip| clip.id).collect();
    if let Some(destination) = s.track_mut(track) {
        if kind == TrackKind::Instrument {
            destination.instrument = Some(Insert::new("subtractive_synth"));
        }
        if let Some(playlist) = destination.playlist_mut() {
            // This is a new track. Keep overlapping source boundaries rather than overwriting an
            // earlier converted clip with a later one.
            playlist.clips = clips;
            playlist.sort();
        }
    }
    for id in &muted {
        if let Some(clip) = s.find_clip_mut(*id) {
            clip.muted = true;
        }
    }
    s.edit.selected_tracks = vec![track];
    s.edit.selected_clips = ids.clone();
    super::tab::set_selection(s, range);
    Ok(json!({"track": track, "clips": ids, "notes": count, "muted": muted, "layout": layout.id()}))
}

type MidiRegion = (String, Range, Sequence);

fn extract_regions(
    s: &Session,
    source: TrackId,
    range: Range,
    regions: &[SourceRegion<'_>],
    mode: Detection,
    layout: OutputLayout,
) -> Result<(Vec<MidiRegion>, usize)> {
    let mut individual = Vec::with_capacity(regions.len());
    let mut count = 0;
    for region in regions {
        let sequence = region.sequence_at(s, source, region.range.start, mode, EXTRACT)?;
        count += sequence.notes.len();
        individual.push((region.clip.name.clone(), region.range, sequence));
    }
    let rendered = match layout {
        OutputLayout::Individual => individual,
        OutputLayout::Consolidated => vec![(mode.name().into(), range, merge_regions(s, range, individual))],
    };
    Ok((rendered, count))
}

fn merge_regions(s: &Session, range: Range, regions: Vec<MidiRegion>) -> Sequence {
    let base = s.tempo.samples_to_ticks(range.start, s.sample_rate);
    let mut merged = Sequence::default();
    for (_, region, sequence) in regions {
        let offset = s.tempo.samples_to_ticks(region.start, s.sample_rate) - base;
        merged.notes.extend(sequence.notes.into_iter().map(|mut note| {
            note.start += offset;
            note
        }));
    }
    merged.sort();
    merged
}

fn extraction_selection<'a>(e: &'a Engine, p: &Value) -> Result<(TrackId, Range, Vec<SourceRegion<'a>>)> {
    let s = e.session();
    let explicit_span = ["start", "end", "length"].iter().any(|key| p.get(key).is_some());
    let explicit_clips = p.get("clip").is_some() || p.get("clips").is_some();
    let selected = p.get("track").is_none() && !explicit_span;
    let clips = if explicit_clips {
        Some(clip_ids_param(e, p))
    } else if selected && !s.edit.selected_clips.is_empty() {
        Some(s.edit.selected_clips.clone())
    } else {
        None
    };
    let track = extraction_track(e, p, clips.as_deref())?;
    let mut range = range_param(e, EXTRACT, p)?;
    let candidates: Vec<_> = s
        .track(track)
        .into_iter()
        .flat_map(|track| track.clips())
        .filter(|c| c.is_audio() && !c.muted && clips.as_ref().is_none_or(|ids| ids.contains(&c.id)))
        .collect();
    if !explicit_span && (explicit_clips || range.is_empty() && clips.is_some()) {
        range = candidates.iter().map(|clip| clip.range()).reduce(|a, b| Range::new(a.start.min(b.start), a.end.max(b.end))).unwrap_or(range);
    }
    let range = crate::io::bounded_to_track(s, track, range);
    let regions: Vec<_> =
        candidates.into_iter().filter_map(|clip| clip.range().intersect(&range).map(|range| SourceRegion { clip, range })).collect();
    if regions.is_empty() {
        return Err(bad(EXTRACT, "select an audible passage on an audio track"));
    }
    Ok((track, range, regions))
}

fn extraction_track(e: &Engine, p: &Value, clips: Option<&[ClipId]>) -> Result<TrackId> {
    let s = e.session();
    let selected = track_param(e, EXTRACT, p, "track")?;
    let source = match clips {
        Some(ids) => {
            let mut resolved = ids.iter().map(|id| s.find_clip(*id).filter(|(_, clip)| clip.is_audio()).map(|(track, _)| track));
            let candidate = resolved.next().flatten();
            if candidate.is_none() || resolved.any(|track| track != candidate) || selected.is_some_and(|track| Some(track) != candidate) {
                return Err(bad(EXTRACT, "select audio clips on one source track"));
            }
            candidate
        }
        None if selected.is_some() => selected,
        None => {
            let mut tracks = e.target_tracks().into_iter().filter(|id| s.track(*id).is_some_and(|track| track.kind == TrackKind::Audio));
            match (tracks.next(), tracks.next()) {
                (Some(track), None) => Some(track),
                _ => None,
            }
        }
    };
    source.filter(|id| s.track(*id).is_some_and(|track| track.kind == TrackKind::Audio)).ok_or_else(|| bad(EXTRACT, "select one source audio track"))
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
