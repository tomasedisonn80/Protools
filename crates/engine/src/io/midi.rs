use super::{ChannelFormat, Clip, ClipContent, Engine, EngineError, Result, Samples, TrackId, TrackKind};

use soundcraft_midi::{Sequence, SmfTrack};
use soundcraft_model::{ClipId, MarkerId, MarkerKind};
use std::collections::{BTreeMap, BTreeSet};

/// Most meter changes a MIDI file may bring into the tempo map; scores have a handful.
pub(super) const MAX_MIDI_METERS: usize = 10_000;
/// Most tempo changes a MIDI file may bring into the tempo map: conversions walk the tempo events.
pub(super) const MAX_MIDI_TEMPOS: usize = 10_000;
const MAX_MIDI_KEYS: usize = 10_000;
const MAX_MIDI_MARKERS: usize = 2_048;
/// Most MIDI tracks a MIDI file may create in the session.
pub(super) const MAX_MIDI_TRACKS: usize = 512;

/// Import a Standard MIDI File as MIDI tracks (one per SMF track).
///
/// The file is checked in full before the session changes, so a refused file (too many tempo or
/// meter changes or tracks, a track longer than a day) leaves the session as it was: callers that
/// keep their own undo step, like the web shell, never see a half-applied import.
///
/// A sound file is read strictly. A damaged one is read leniently, as other MIDI readers do: with
/// stray bytes after the last track (#1528), a track length its End of Track contradicts or a
/// track cut short, what can be read is imported and what could not is logged. A file past the
/// reader's event or track limit is still refused, also when other damage comes first: read
/// leniently it would lose the rest without saying so. Something that is not a Standard MIDI File
/// is refused.
pub fn import_midi_bytes(e: &mut Engine, bytes: &[u8], at: Samples, tempo_map: bool) -> Result<Vec<TrackId>> {
    import_midi(e, bytes, at, tempo_map, MidiImportOptions::default()).map(|import| import.tracks)
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct MidiImportOptions {
    pub split_channels: bool,
    pub destination: MidiImportDestination,
    pub key_signatures: bool,
    pub markers: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum MidiImportDestination {
    #[default]
    Instrument,
    Midi,
    ClipList,
}

#[derive(Default)]
pub(crate) struct MidiImport {
    pub tracks: Vec<TrackId>,
    pub clips: Vec<ClipId>,
    pub markers: Vec<MarkerId>,
    pub sysex_packets: usize,
}

pub(crate) fn import_midi(e: &mut Engine, bytes: &[u8], at: Samples, tempo_map: bool, options: MidiImportOptions) -> Result<MidiImport> {
    let mut smf = match soundcraft_midi::read_smf(bytes) {
        Ok(smf) => smf,
        Err(
            err @ (soundcraft_midi::MidiError::TooManyEvents(_)
            | soundcraft_midi::MidiError::TooManyTracks(_)
            | soundcraft_midi::MidiError::SysExTooLarge(_)),
        ) => {
            return Err(EngineError::Io(err.to_string()));
        }
        Err(_) => {
            let read = soundcraft_midi::read_smf_lenient(bytes).map_err(|err| EngineError::Io(err.to_string()))?;
            // The strict reader stops at the first damage, so a limit further on shows only here.
            if read.over_limit {
                return Err(EngineError::Io(format!(
                    "MIDI file exceeds a limit of {} events, {} tracks, or {} bytes of SysEx payload",
                    soundcraft_midi::MAX_EVENTS,
                    soundcraft_midi::MAX_TRACKS,
                    soundcraft_midi::MAX_SYSEX_BYTES
                )));
            }
            for warning in &read.warnings {
                log::warn!("MIDI import: {warning}");
            }
            read.smf
        }
    };
    if tempo_map {
        // Each meter is placed by walking the ones before it.
        if smf.meters.len() > MAX_MIDI_METERS {
            return Err(EngineError::Io(format!("MIDI file: more than {MAX_MIDI_METERS} meter changes")));
        }
        if smf.tempos.len() > MAX_MIDI_TEMPOS {
            return Err(EngineError::Io(format!("MIDI file: more than {MAX_MIDI_TEMPOS} tempo changes")));
        }
    }
    if options.split_channels && smf.format == 0 {
        smf.tracks = smf.tracks.into_iter().flat_map(split_midi_channels).collect();
    }
    let tracks_to_import =
        smf.tracks.iter().filter(|tr| !tr.sequence.notes.is_empty() || !tr.sequence.ctrls.is_empty() || !tr.sequence.sysex.is_empty()).count();
    if tracks_to_import > MAX_MIDI_TRACKS {
        return Err(EngineError::Io(format!("MIDI file: more than {MAX_MIDI_TRACKS} tracks")));
    }
    // Phase 1, read only: the tempo map the clips will be placed with, built apart from the
    // session. `session_mut` would already count as an edit (revision, unsaved mark).
    let s = e.session();
    let mut tempo = s.tempo.clone();
    if tempo_map {
        for (tick, bpm) in &smf.tempos {
            if tempo.tempo_at_tick(*tick) == *bpm {
                continue;
            }
            let _ = tempo.set_tempo(*tick, *bpm);
        }
        for (tick, n, d) in &smf.meters {
            let _ = tempo.set_meter(*tick, u32::from(*n), u32::from(*d));
        }
    }
    let base_tick = tempo.samples_to_ticks(at, s.sample_rate);
    let keys =
        options.key_signatures.then(|| prepare_midi_keys(&smf.key_sigs, &tempo, s.sample_rate, base_tick, at)).transpose()?.unwrap_or_default();
    let markers = options.markers.then(|| prepare_midi_markers(&smf.markers, &tempo, s, base_tick, at)).transpose()?.unwrap_or_default();
    let mut clips = Vec::new();
    for (i, tr) in smf.tracks.iter().enumerate() {
        if tr.sequence.notes.is_empty() && tr.sequence.ctrls.is_empty() && tr.sequence.sysex.is_empty() {
            continue;
        }
        let len = midi_clip_length(&tr.sequence, &tempo, s.sample_rate, at);
        if len > s.sample_rate.samples(86_400.0) {
            return Err(EngineError::Io(format!("MIDI track {}: longer than 24 hours", i + 1)));
        }
        clips.push((i, tr, len));
    }
    // Phase 2: apply the checked import as one command.
    let s = e.session_mut();
    if tempo_map {
        s.tempo = tempo;
    }
    if !keys.is_empty() {
        s.key_signatures.retain(|(start, _)| !keys.contains_key(start));
        s.key_signatures.extend(keys);
        s.key_signatures.sort_by_key(|(start, _)| *start);
    }
    let mut out = MidiImport::default();
    for (start, name) in markers {
        let marker = s.add_marker(&name, MarkerKind::Marker, start, start);
        crate::cmd::set_marker_ticks(s, marker);
        out.markers.push(marker);
    }
    for (i, tr, len) in clips {
        out.sysex_packets += tr.sequence.sysex.len();
        let mut name = if tr.name.trim().is_empty() { format!("MIDI {}", i + 1) } else { tr.name.clone() };
        soundcraft_model::truncate_chars(&mut name, soundcraft_model::MAX_NAME_CHARS);
        if options.destination == MidiImportDestination::ClipList {
            let clip = Clip::midi(s.new_clip_id(), name, 0, len, tr.sequence.clone());
            crate::captured_clips::store(s, &clip, "file.import_midi")?;
            out.clips.push(clip.id);
        } else {
            let kind = if options.destination == MidiImportDestination::Midi { TrackKind::Midi } else { TrackKind::Instrument };
            let track = midi_import_track(s, kind, &name, &tr.sequence);
            let clip = Clip::midi(s.new_clip_id(), name, at, len, tr.sequence.clone());
            crate::edit::place_clip(s, track, clip);
            out.tracks.push(track);
        }
    }
    Ok(out)
}

pub(crate) fn midi_clip_length(
    sequence: &Sequence,
    tempo: &soundcraft_time::TempoMap,
    sample_rate: soundcraft_time::SampleRate,
    at: Samples,
) -> Samples {
    // Controller and SysEx events at the clip's exclusive end need one more tick.
    let after_events =
        sequence.ctrls.iter().map(|event| event.tick).chain(sequence.sysex.iter().map(|event| event.tick)).max().unwrap_or(0).saturating_add(1);
    let base_tick = tempo.samples_to_ticks(at, sample_rate);
    let end_tick = base_tick.saturating_add(sequence.end_tick().max(after_events));
    tempo.tick_to_samples(end_tick, sample_rate).saturating_sub(at).max(1)
}

fn midi_import_track(session: &mut soundcraft_model::Session, kind: TrackKind, name: &str, sequence: &Sequence) -> TrackId {
    let format = if kind == TrackKind::Midi { ChannelFormat::Mono } else { ChannelFormat::Stereo };
    let id = session.add_track(kind, format, Some(name));
    if kind == TrackKind::Instrument
        && let Some(track) = session.track_mut(id)
    {
        let drums = !sequence.notes.is_empty() && sequence.notes.iter().all(|note| note.channel == 9);
        track.instrument = Some(soundcraft_model::Insert::new(if drums { "drum_synth" } else { "subtractive_synth" }));
    }
    id
}

fn prepare_midi_markers(
    events: &[(i64, String)],
    tempo: &soundcraft_time::TempoMap,
    session: &soundcraft_model::Session,
    base_tick: i64,
    at: Samples,
) -> Result<Vec<(Samples, String)>> {
    if events.len() > MAX_MIDI_MARKERS {
        return Err(EngineError::Io(format!("MIDI file: more than {MAX_MIDI_MARKERS} markers")));
    }
    let mut known: BTreeSet<_> = session
        .markers
        .iter()
        .filter(|marker| marker.ruler == 1 && marker.kind == MarkerKind::Marker)
        .map(|marker| (marker.start, marker.name.clone()))
        .collect();
    let mut markers = Vec::new();
    for (tick, name) in events {
        let start = tempo.tick_to_samples(base_tick.saturating_add(*tick), session.sample_rate).max(at);
        if start > soundcraft_time::MAX_POSITION {
            return Err(EngineError::Io("A MIDI marker is beyond the session timeline".into()));
        }
        let mut name = name.trim().to_string();
        soundcraft_model::truncate_chars(&mut name, soundcraft_model::MAX_NAME_CHARS);
        if !name.is_empty() && known.insert((start, name.clone())) {
            markers.push((start, name));
        }
    }
    Ok(markers)
}

fn prepare_midi_keys(
    changes: &[(i64, i8, bool)],
    tempo: &soundcraft_time::TempoMap,
    sample_rate: soundcraft_time::SampleRate,
    base_tick: i64,
    at: Samples,
) -> Result<BTreeMap<Samples, String>> {
    if changes.len() > MAX_MIDI_KEYS {
        return Err(EngineError::Io(format!("MIDI file: more than {MAX_MIDI_KEYS} key changes")));
    }
    Ok(changes
        .iter()
        .filter_map(|&(tick, fifths, minor)| {
            let start = tempo.tick_to_samples(base_tick.saturating_add(tick), sample_rate).max(at);
            midi_key_name(fifths, minor).map(|name| (start, name.to_owned()))
        })
        .collect())
}

fn midi_key_name(fifths: i8, minor: bool) -> Option<&'static str> {
    const MAJOR: [&str; 15] = [
        "Cb major", "Gb major", "Db major", "Ab major", "Eb major", "Bb major", "F major", "C major", "G major", "D major", "A major", "E major",
        "B major", "F# major", "C# major",
    ];
    const MINOR: [&str; 15] = [
        "Ab minor", "Eb minor", "Bb minor", "F minor", "C minor", "G minor", "D minor", "A minor", "E minor", "B minor", "F# minor", "C# minor",
        "G# minor", "D# minor", "A# minor",
    ];
    let index = usize::try_from(i16::from(fifths) + 7).ok()?;
    let keys = if minor { &MINOR } else { &MAJOR };
    keys.get(index).copied()
}

/// Format 0 puts every channel in one track. Leave non-channel packets together on the first channel.
fn split_midi_channels(track: SmfTrack) -> Vec<SmfTrack> {
    if track.sequence.notes.is_empty() && track.sequence.ctrls.is_empty() {
        return vec![track];
    }
    let mut channels = BTreeMap::<u8, Sequence>::new();
    for note in track.sequence.notes {
        channels.entry(note.channel).or_default().notes.push(note);
    }
    for control in track.sequence.ctrls {
        channels.entry(control.channel).or_default().ctrls.push(control);
    }
    if let Some(mut first) = channels.first_entry() {
        first.get_mut().sysex = track.sequence.sysex;
    }
    let base = if track.name.trim().is_empty() { "MIDI" } else { track.name.trim() };
    channels
        .into_iter()
        .map(|(channel, sequence)| {
            let suffix = format!(" · Ch {}", channel + 1);
            let mut name = base.to_owned();
            soundcraft_model::truncate_chars(&mut name, soundcraft_model::MAX_NAME_CHARS - suffix.chars().count());
            name.push_str(&suffix);
            SmfTrack { name, sequence }
        })
        .collect()
}

/// Export MIDI clips as a format-1 SMF. `only` limits the file to those tracks.
pub fn export_midi(e: &Engine, only: Option<&[TrackId]>) -> Result<Vec<u8>> {
    export_midi_with_format(e, only, 1)
}

/// Encode the selected MIDI clips or edit range as a standalone, zero-origin passage.
pub fn copy_midi_passage(e: &Engine) -> Result<Vec<u8>> {
    use soundcraft_midi::Smf;
    use soundcraft_time::Range;

    let session = e.session();
    let edit = &session.edit;
    let range = if edit.selected_clips.is_empty() {
        edit.selection
    } else {
        let mut clips = edit
            .selected_clips
            .iter()
            .filter_map(|id| session.find_clip(*id))
            .filter(|(track, _)| session.track(*track).is_some_and(|track| track.kind.is_midi()));
        let (_, first) = clips.next().ok_or_else(|| EngineError::Io("Select a MIDI passage to copy".into()))?;
        clips.fold(first.range(), |range, (_, clip)| Range::new(range.start.min(clip.start), range.end.max(clip.end())))
    };
    if range.is_empty() {
        return Err(EngineError::Io("Select a MIDI passage to copy".into()));
    }
    let origin = session.tempo.samples_to_ticks(range.start, session.sample_rate);
    let mut smf = Smf { format: 1, tracks: Vec::new(), tempos: Vec::new(), meters: Vec::new(), markers: Vec::new(), key_sigs: Vec::new() };
    for track in session.tracks.iter().filter(|track| track.kind.is_midi()) {
        let mut sequence = Sequence::default();
        for clip in track.clips() {
            let selected =
                if edit.selected_clips.is_empty() { edit.selected_tracks.contains(&track.id) } else { edit.selected_clips.contains(&clip.id) };
            if selected && let Some(part) = crate::edit::clip_intersection(clip, range, crate::edit::TimeCtx::of(session)) {
                append_midi_clip(session, &mut sequence, &part, origin);
            }
        }
        if !sequence.notes.is_empty() || !sequence.ctrls.is_empty() || !sequence.sysex.is_empty() {
            sequence.sort();
            smf.tracks.push(SmfTrack { name: track.name.clone(), sequence });
        }
    }
    if smf.tracks.is_empty() {
        return Err(EngineError::Io("Select a MIDI passage to copy".into()));
    }
    soundcraft_midi::write_smf(&smf).map_err(|error| EngineError::Io(error.to_string()))
}

/// The shared writer puts tempo and channel events in one track when requested.
pub(crate) fn export_midi_with_format(e: &Engine, only: Option<&[TrackId]>, format: u16) -> Result<Vec<u8>> {
    let s = e.session();
    let mut smf = soundcraft_midi::Smf {
        format,
        tracks: Vec::new(),
        tempos: s.tempo.tempos().iter().map(|t| (t.tick, t.bpm)).collect(),
        meters: s.tempo.meters().iter().map(|m| (m.tick, u8::try_from(m.numerator).unwrap_or(4), u8::try_from(m.denominator).unwrap_or(4))).collect(),
        markers: s.markers.iter().map(|m| (s.tempo.samples_to_ticks(m.start, s.sample_rate), m.name.clone())).collect(),
        key_sigs: Vec::new(),
    };
    let chosen: Vec<_> = s.tracks.iter().filter(|t| t.kind.is_midi() && only.is_none_or(|ids| ids.contains(&t.id))).collect();
    if only.is_some() && chosen.is_empty() {
        return Err(EngineError::BadParams("file.export_midi".into(), "none of the requested tracks hold MIDI".into()));
    }
    for t in chosen {
        let mut seq = soundcraft_midi::Sequence::default();
        for c in t.clips() {
            append_midi_clip(s, &mut seq, c, 0);
        }
        seq.sort();
        smf.tracks.push(soundcraft_midi::SmfTrack { name: t.name.clone(), sequence: seq });
    }
    soundcraft_midi::write_smf(&smf).map_err(|err| EngineError::Io(err.to_string()))
}

fn append_midi_clip(s: &soundcraft_model::Session, seq: &mut Sequence, clip: &Clip, origin: i64) {
    if let ClipContent::Midi { sequence } = &clip.content {
        let base = s.tempo.samples_to_ticks(clip.start, s.sample_rate).saturating_sub(origin);
        // Only what plays: notes starting inside the clip, cut at its end.
        let clip_end = s.tempo.samples_to_ticks(clip.end(), s.sample_rate).saturating_sub(origin);
        for event in sequence.sysex.iter().filter(|event| event.tick.saturating_add(base) < clip_end) {
            let mut event = event.clone();
            event.tick = event.tick.saturating_add(base);
            seq.sysex.push(event);
        }
        for n in sequence.notes.iter().filter(|n| n.start.saturating_add(base) < clip_end) {
            let mut n = *n;
            n.start = n.start.saturating_add(base);
            n.length = n.length.min(clip_end - n.start).max(1);
            seq.notes.push(n);
        }
        let mut kept: Vec<soundcraft_midi::CtrlEvent> = Vec::new();
        for ev in sequence.ctrls.iter().filter(|ev| ev.tick.saturating_add(base) < clip_end) {
            let mut ev = *ev;
            ev.tick = ev.tick.saturating_add(base);
            kept.push(ev);
        }
        // A sustain still held at the clip end is released there.
        let mut release: Vec<soundcraft_midi::CtrlEvent> = Vec::new();
        for ev in &kept {
            if ev.kind != soundcraft_midi::CtrlKind::Cc(64) {
                continue;
            }
            match release.iter_mut().find(|r| r.channel == ev.channel) {
                Some(r) if ev.tick >= r.tick => *r = *ev,
                Some(_) => {}
                None => release.push(*ev),
            }
        }
        seq.ctrls.append(&mut kept);
        for mut r in release.into_iter().filter(|r| r.value >= 64) {
            r.tick = clip_end;
            r.value = 0;
            seq.ctrls.push(r);
        }
    }
}
