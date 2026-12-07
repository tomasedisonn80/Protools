use super::clips::Key;
use super::live_midi::LiveNotes;
use super::mpe::ExpressionNotes;
use super::strip::{PluginSlot, Strip};
use super::{Clip, ClipContent, CtrlKind, Range, SampleSource, Samples, Session, SourceAudio, Track, TrackId};
use soundcraft_midi::{Note, ops::QuantizeOptions};
use soundcraft_model::ClipId;
use soundcraft_time::TICKS_PER_QUARTER;
use std::sync::Arc;

/// The track's MIDI Track Offset (`midi.offset.<id>` in the edit values), in samples. Looked up
/// without formatting the key, since this runs on the audio thread every block.
fn midi_offset(s: &Session, t: &Track) -> i64 {
    const PREFIX: &str = "midi.offset.";
    s.edit
        .values
        .range::<str, _>((std::ops::Bound::Included(PREFIX), std::ops::Bound::Unbounded))
        .take_while(|(k, _)| k.starts_with(PREFIX))
        .find(|(k, _)| k.get(PREFIX.len()..).and_then(|id| id.parse::<u64>().ok()) == Some(t.id.0))
        .map(|(_, v)| *v)
        .filter(|v| v.is_finite())
        .map_or(0, |v| v as i64)
}

/// Maximum fixed-time MIDI Real-Time Properties delay, matching the track offset range.
pub const MIDI_RTP_MAX_DELAY_MS: f64 = 10_000.0;

/// An explicit fixed delay switches this track from musical ticks to milliseconds.
pub fn midi_rtp_delay_ms(s: &Session, track: TrackId) -> Option<f64> {
    let key = Key::new(format_args!("rtp.{}.delay_ms", track.0))?;
    s.edit.values.get(key.as_str()).copied().filter(|value| value.is_finite()).map(|value| value.clamp(-MIDI_RTP_MAX_DELAY_MS, MIDI_RTP_MAX_DELAY_MS))
}

pub const MIDI_GLOBAL_PLAYBACK_OFFSET_KEY: &str = "midi.global_playback_offset_samples";
pub const MIDI_GLOBAL_PLAYBACK_OFFSET_LIMIT: Samples = 10_000_000;

/// The signed sample offset applied to MIDI playback throughout the session.
pub fn global_midi_playback_offset(session: &Session) -> Samples {
    let value = session.edit.value(MIDI_GLOBAL_PLAYBACK_OFFSET_KEY, 0.0);
    (value as Samples).clamp(-MIDI_GLOBAL_PLAYBACK_OFFSET_LIMIT, MIDI_GLOBAL_PLAYBACK_OFFSET_LIMIT)
}

fn rtp_offset(s: &Session, t: &Track) -> (Samples, i64) {
    if s.edit.values.is_empty() {
        return (0, 0);
    }
    let offset = midi_offset(s, t).saturating_add(global_midi_playback_offset(s));
    if let Some(ms) = midi_rtp_delay_ms(s, t.id) {
        return (offset.saturating_add(s.sample_rate.samples(ms / 1000.0)), 0);
    }
    let ticks = Key::new(format_args!("rtp.{}.delay", t.id.0)).map_or(0.0, |k| s.edit.value(k.as_str(), 0.0)).clamp(-1e7, 1e7) as i64;
    (offset, ticks)
}

/// Playback-only note quantization. Bypass keeps the selected grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MidiRtpQuantize {
    pub enabled: bool,
    pub grid_ticks: i64,
}

impl MidiRtpQuantize {
    /// Find the clip-local snapped onset on the session grid. Notes cannot leave the clip.
    pub fn start(self, start: i64, clip_base: i64, clip_end: i64) -> i64 {
        if !self.enabled || !(0..clip_end).contains(&start) {
            return start;
        }
        let grid = QuantizeOptions { grid_ticks: self.grid_ticks, ..QuantizeOptions::default() };
        grid.nearest_grid_line(clip_base.saturating_add(start))
            .map(|tick| tick.saturating_sub(clip_base))
            .filter(|tick| (0..clip_end).contains(tick))
            .unwrap_or(start)
    }
}

pub fn midi_rtp_quantize(s: &Session, track: TrackId) -> MidiRtpQuantize {
    let value = |property, default| Key::new(format_args!("rtp.{}.{property}", track.0)).map_or(default, |key| s.edit.value(key.as_str(), default));
    let grid = (TICKS_PER_QUARTER / 4) as f64;
    MidiRtpQuantize {
        enabled: value("quantize", 0.0) != 0.0,
        grid_ticks: (value("quantize_grid_ticks", grid) as i64).clamp(1, TICKS_PER_QUARTER * 16),
    }
}

pub const MIDI_CLIP_RTP_PREFIX: &str = "clip.rtp.";

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MidiClipRtp {
    pub velocity: i64,
    pub transpose: i64,
    pub duration_percent: f64,
}

impl Default for MidiClipRtp {
    fn default() -> Self {
        Self { velocity: 0, transpose: 0, duration_percent: 100.0 }
    }
}

impl MidiClipRtp {
    fn map_note(self, mut note: Note) -> Note {
        note.pitch = self.map_pitch(note.pitch);
        note.velocity = (i64::from(note.velocity) + self.velocity).clamp(1, 127) as u8;
        if self.duration_percent != 100.0 {
            note.length = ((note.length as f64 * (self.duration_percent / 100.0)) as i64).max(1);
        }
        note
    }

    fn map_pitch(self, pitch: u8) -> u8 {
        (i64::from(pitch) + self.transpose).clamp(0, 127) as u8
    }
}

/// Playback adjustments applied after a track's own real-time properties.
pub fn midi_clip_rtp(session: &Session, clip: ClipId) -> MidiClipRtp {
    use std::ops::Bound::{Included, Unbounded};

    let mut result = MidiClipRtp::default();
    let Some(key) = Key::new(format_args!("{MIDI_CLIP_RTP_PREFIX}{}.", clip.0)) else { return result };
    let prefix = key.as_str();
    for (key, &value) in session.edit.values.range::<str, _>((Included(prefix), Unbounded)) {
        let Some(property) = key.strip_prefix(prefix) else { break };
        if !value.is_finite() {
            continue;
        }
        match property {
            "velocity" => result.velocity = value.clamp(-127.0, 127.0) as i64,
            "transpose" => result.transpose = value.clamp(-127.0, 127.0) as i64,
            "duration" => result.duration_percent = value.clamp(1.0, 1000.0),
            _ => {}
        }
    }
    result
}

/// The note span and pitch sent to an instrument, in absolute session samples.
pub struct MidiPlaybackNote {
    pub on: Samples,
    pub off: Samples,
    pub pitch: u8,
}

/// Track playback properties shared by the scheduler and MIDI editor.
pub struct MidiPlaybackTransform {
    offset: Samples,
    delay: i64,
    quantize: MidiRtpQuantize,
    velocity: i64,
    transpose: i64,
    duration: f64,
}

impl MidiPlaybackTransform {
    pub fn new(s: &Session, track: &Track) -> Self {
        let (offset, delay) = rtp_offset(s, track);
        let value =
            |name: &str, default| Key::new(format_args!("rtp.{}.{name}", track.id.0)).map_or(default, |key| s.edit.value(key.as_str(), default));
        Self {
            offset,
            delay,
            quantize: midi_rtp_quantize(s, track.id),
            velocity: value("velocity", 0.0).clamp(-127.0, 127.0) as i64,
            transpose: value("transpose", 0.0).clamp(-127.0, 127.0) as i64,
            duration: value("duration", 100.0).clamp(1.0, 1000.0) / 100.0,
        }
    }

    /// Positions that differ from the source note bars when real-time properties apply.
    pub fn preview_notes<'a>(&'a self, s: &'a Session, clip: &'a Clip, notes: &'a [Note]) -> impl Iterator<Item = MidiPlaybackNote> + 'a {
        let base = s.tempo.samples_to_ticks(clip.start, s.sample_rate);
        let end_tick = self.end_tick(s, clip, base);
        let clip_transform = midi_clip_rtp(s, clip.id);
        notes.iter().filter_map(move |note| {
            if clip.muted {
                return None;
            }
            let mapped = clip_transform.map_note(self.map_note(*note, base, end_tick));
            if self.offset == 0 && mapped.start == note.start.max(0) && mapped.pitch == note.pitch && mapped.length == note.length {
                return None;
            }
            let (on, off) = Self::span(s, clip, mapped, base)?;
            Some(MidiPlaybackNote { on: on.saturating_add(self.offset), off: off.saturating_add(self.offset), pitch: mapped.pitch })
        })
    }

    fn end_tick(&self, s: &Session, clip: &Clip, base: i64) -> i64 {
        if self.quantize.enabled { s.tempo.samples_to_ticks(clip.end(), s.sample_rate).saturating_sub(base) } else { i64::MAX }
    }

    fn map_note(&self, mut note: Note, base: i64, end_tick: i64) -> Note {
        note.velocity = (i64::from(note.velocity) + self.velocity).clamp(1, 127) as u8;
        note.pitch = (i64::from(note.pitch) + self.transpose).clamp(0, 127) as u8;
        note.length = ((note.length as f64 * self.duration) as i64).max(1);
        note.start = self.quantize.start(note.start, base, end_tick).saturating_add(self.delay).max(0);
        note
    }

    fn span(s: &Session, clip: &Clip, note: Note, base: i64) -> Option<(Samples, Samples)> {
        let sr = s.sample_rate;
        let on = s.tempo.tick_to_samples(base.saturating_add(note.start), sr);
        // Skip the release too: an unplayed note must not cut off a later note of the same pitch.
        if on >= clip.end() {
            return None;
        }
        let off = s.tempo.tick_to_samples(base.saturating_add(note.start).saturating_add(note.length), sr).min(clip.end());
        Some((on, off))
    }
}

/// An already-sounding clip note must release when it is muted or its playback properties change.
pub(crate) fn held_clip_notes_changed(previous: &Session, next: &Session, track: &Track, pos: Samples, held: &[u8]) -> bool {
    let transform = MidiPlaybackTransform::new(previous, track);
    let shift = crate::midi_transposer(previous, track.id).map_or(0, crate::MidiTransposer::shift);
    let pos = pos.saturating_sub(transform.offset);
    track.clips().iter().any(|clip| {
        let ClipContent::Midi { sequence } = &clip.content else { return false };
        if clip.muted || pos < clip.start || pos > clip.end() {
            return false;
        }
        let props = midi_clip_rtp(previous, clip.id);
        let properties_changed = props != midi_clip_rtp(next, clip.id);
        let revised = next.track(track.id).and_then(|track| track.clips().iter().find(|current| current.id == clip.id));
        let muted = revised
            .and_then(|current| match &current.content {
                ClipContent::Midi { sequence } => Some(&sequence.notes),
                _ => None,
            })
            .filter(|notes| notes.iter().any(|note| note.muted));
        if !properties_changed && muted.is_none() {
            return false;
        }
        let base = previous.tempo.samples_to_ticks(clip.start, previous.sample_rate);
        let end_tick = transform.end_tick(previous, clip, base);
        sequence.notes.iter().filter(|note| !note.muted).any(|note| {
            let mapped = props.map_note(transform.map_note(*note, base, end_tick));
            crate::midi_transposer::transpose(mapped.pitch, shift).is_some_and(|pitch| held.contains(&pitch))
                && MidiPlaybackTransform::span(previous, clip, mapped, base).is_some_and(|(on, off)| on < pos && pos <= off)
                && (properties_changed || muted.is_some_and(|notes| notes.contains(&Note { muted: true, ..*note })))
        })
    })
}

/// Session flag prefix for tracks that skip note-ons before a playback start.
pub const MIDI_NOTE_CHASE_DISABLED_PREFIX: &str = "midi.note_chase_disabled.";

pub fn midi_note_chase_enabled(session: &Session, track: TrackId) -> bool {
    Key::new(format_args!("{MIDI_NOTE_CHASE_DISABLED_PREFIX}{}", track.0)).is_none_or(|key| !session.edit.flag(key.as_str()))
}

pub(crate) struct NotePlayback<'a> {
    pub(crate) chase: bool,
    /// For a pass with note chase disabled, the first allowed onset in session samples.
    pub(crate) onsets_from: Option<Samples>,
    pub(crate) expression: Option<&'a mut ExpressionNotes>,
    pub(crate) shift: i8,
}

/// Send note on/offs and controllers for MIDI clips overlapping the block. With `chase` (the
/// first block after a start or seek), notes already sounding at `pos` are struck at the block
/// start too, so a chord that began before a seek is heard rather than skipped until the next one.
///
/// `live` holds the notes played live on the same instrument. Instruments end notes by pitch, so
/// a clip note-off is not sent while a live key holds that pitch: the key's own release ends it.
/// A note-off held back that way is told to `live`: when the key goes up earlier in the same
/// block, the note still lasts until the clip's note-off.
// The block, the instrument, its held and live notes, and whether this block chases: one call per
// block from `render_instrument`, so a struct would only repack these.
#[allow(clippy::too_many_arguments)]
pub(crate) fn schedule_notes(
    s: &Session,
    t: &Track,
    pos: Samples,
    frames: usize,
    inst: &mut PluginSlot,
    held: &mut Vec<u8>,
    live: &mut LiveNotes,
    mut playback: NotePlayback<'_>,
) -> bool {
    let mut activity = false;
    let sr = s.sample_rate;
    // MIDI Track Offsets: the track's notes sound `offset` samples later (earlier if negative), so
    // the block looks that far back into the clips.
    let transform = MidiPlaybackTransform::new(s, t);
    let pos = pos.saturating_sub(transform.offset);
    let end = pos.saturating_add(frames as i64);
    let onsets_from = playback.onsets_from.map(|start| start.saturating_sub(transform.offset));
    for clip in t.clips() {
        if clip.muted {
            continue;
        }
        let ClipContent::Midi { sequence } = &clip.content else { continue };
        // A note-off clamped to the clip end falls on the first sample after the
        // clip, so a block starting exactly there still releases its notes.
        if !clip.range().overlaps(&Range { start: pos, end }) && clip.end() != pos {
            continue;
        }
        let base = s.tempo.samples_to_ticks(clip.start, sr);
        let end_tick = transform.end_tick(s, clip, base);
        let clip_transform = midi_clip_rtp(s, clip.id);
        // The block in clip ticks, one tick wider on each side so rounding never drops an event.
        let near = s.tempo.samples_to_ticks(pos, sr).saturating_sub(base).saturating_sub(1)
            ..=s.tempo.samples_to_ticks(end, sr).saturating_sub(base).saturating_add(1);
        for n0 in sequence.notes.iter().filter(|note| !note.muted) {
            let mut n = clip_transform.map_note(transform.map_note(*n0, base, end_tick));
            let Some(pitch) = crate::midi_transposer::transpose(n.pitch, playback.shift) else { continue };
            n.pitch = pitch;
            // A note whose on and off both fall outside the block sends nothing: skip it before
            // converting its positions, so a long sequence costs a comparison per note per block.
            if n.start > *near.end() || n.start.saturating_add(n.length) < *near.start() {
                continue;
            }
            let Some((on, off)) = MidiPlaybackTransform::span(s, clip, n, base) else { continue };
            if onsets_from.is_some_and(|start| on < start) {
                continue;
            }
            if (on >= pos && on < end) || (playback.chase && on < pos && off > pos) {
                let at = usize::try_from(on - pos).unwrap_or(0);
                if let Some(notes) = playback.expression.as_deref_mut() {
                    notes.clip_on(inst.plugin.as_mut(), at, n);
                } else {
                    inst.plugin.note_on(at, n.pitch, n.velocity);
                }
                activity = true;
                if !held.contains(&n.pitch) && held.len() < 128 {
                    held.push(n.pitch);
                }
            }
            if off >= pos && off < end {
                let at = usize::try_from(off - pos).unwrap_or(0);
                if let Some(notes) = playback.expression.as_deref_mut() {
                    notes.clip_off(inst.plugin.as_mut(), at, n);
                    activity = true;
                } else if live.holds(n.pitch) {
                    live.clip_off_held_back(n.pitch, at);
                } else {
                    inst.plugin.note_off(at, n.pitch);
                    activity = true;
                }
                if playback.expression.as_deref().is_none_or(|notes| !notes.clip_holds(n.pitch)) {
                    held.retain(|p| *p != n.pitch);
                }
            }
        }
        // Events before tick 0 are what a start trim hid: they don't play.
        for c in sequence.ctrls.iter().filter(|c| c.tick >= 0) {
            let tick = c.tick.saturating_add(transform.delay).max(0);
            if !near.contains(&tick) {
                continue;
            }
            let at = s.tempo.tick_to_samples(base.saturating_add(tick), sr);
            if at >= pos && at < end && at < clip.end() {
                let mut message = ctrl_message(c.kind, c.value, transform.transpose);
                if matches!(c.kind, CtrlKind::PolyPressure(_)) {
                    let Some(pitch) = crate::midi_transposer::transpose(clip_transform.map_pitch(message[1]), playback.shift) else { continue };
                    message[1] = pitch;
                }
                let at = usize::try_from(at - pos).unwrap_or(0);
                if playback.expression.is_some() {
                    message[0] |= c.channel & 0x0F;
                    inst.plugin.mpe_midi(at, message);
                } else {
                    inst.plugin.midi(at, message);
                }
                activity = true;
            }
        }
    }
    activity
}

/// A controller event as a MIDI 1.0 message on channel 1 (where the notes go), with `transpose`
/// applied to a poly-pressure key.
fn ctrl_message(kind: CtrlKind, value: i32, transpose: i64) -> [u8; 3] {
    let v7 = value.clamp(0, 127) as u8;
    match kind {
        CtrlKind::Cc(n) => [0xB0, n & 0x7F, v7],
        CtrlKind::PitchBend => {
            let v = value.saturating_add(8192).clamp(0, 16383);
            [0xE0, (v & 0x7F) as u8, (v >> 7) as u8]
        }
        CtrlKind::ChannelPressure => [0xD0, v7, 0],
        CtrlKind::PolyPressure(k) => [0xA0, (i64::from(k) + transpose).clamp(0, 127) as u8, v7],
        CtrlKind::Program => [0xC0, v7, 0],
    }
}

/// Before an instrument plays from `pos`: reset its controllers, then send each one the last value
/// it had on this track before `pos`. Returns the control changes that were given a value, bit
/// `n` for CC `n`.
pub(crate) fn chase_controllers(s: &Session, t: &Track, pos: Samples, inst: &mut PluginSlot) -> u128 {
    inst.plugin.midi(0, [0xB0, 121, 0]);
    let [values] = prior_controllers::<1>(s, t, pos);
    let mut sent = 0u128;
    for (kind, value) in controller_values(&values) {
        inst.plugin.midi(0, ctrl_message(kind, value, 0));
        if let CtrlKind::Cc(number) = kind {
            sent |= 1u128 << number;
        }
    }
    sent
}

const BEND: usize = 128;
const PRESSURE: usize = 129;
const PROGRAM: usize = 130;
type ControllerValues = [(i64, i32); 131];

fn prior_controllers<const CHANNELS: usize>(s: &Session, t: &Track, pos: Samples) -> [ControllerValues; CHANNELS] {
    let (offset, delay) = rtp_offset(s, t);
    let pos = pos.saturating_sub(offset);
    let mut last = [[(i64::MIN, 0); 131]; CHANNELS];
    let sr = s.sample_rate;
    for clip in t.clips() {
        let ClipContent::Midi { sequence } = &clip.content else { continue };
        if clip.muted || clip.start >= pos {
            continue;
        }
        let base = s.tempo.samples_to_ticks(clip.start, sr);
        let until = pos.min(clip.end());
        for c in sequence.ctrls.iter().filter(|c| c.tick >= 0) {
            let slot = match c.kind {
                CtrlKind::Cc(n) => usize::from(n & 0x7F),
                CtrlKind::PitchBend => BEND,
                CtrlKind::ChannelPressure => PRESSURE,
                CtrlKind::Program => PROGRAM,
                CtrlKind::PolyPressure(_) => continue,
            };
            let at = s.tempo.tick_to_samples(base.saturating_add(c.tick.saturating_add(delay).max(0)), sr);
            let channel = if CHANNELS == 1 { 0 } else { usize::from(c.channel & 0x0F) };
            if at < until
                && let Some(value) = last.get_mut(channel).and_then(|slots| slots.get_mut(slot))
                && at >= value.0
            {
                *value = (at, c.value);
            }
        }
    }
    last
}

fn controller_values(values: &ControllerValues) -> impl Iterator<Item = (CtrlKind, i32)> + '_ {
    values.iter().enumerate().filter_map(|(slot, &(at, value))| {
        let kind = match slot {
            BEND => CtrlKind::PitchBend,
            PRESSURE => CtrlKind::ChannelPressure,
            PROGRAM => CtrlKind::Program,
            n => CtrlKind::Cc(u8::try_from(n).unwrap_or(0)),
        };
        (at != i64::MIN).then_some((kind, value))
    })
}

pub(crate) fn chase_expression(s: &Session, t: &Track, pos: Samples, inst: &mut PluginSlot) {
    for (channel, values) in (0..16u8).zip(prior_controllers::<16>(s, t, pos)) {
        inst.plugin.mpe_midi(0, [0xB0 | channel, 121, 0]);
        for (kind, value) in controller_values(&values) {
            let mut message = ctrl_message(kind, value, 0);
            message[0] |= channel;
            inst.plugin.mpe_midi(0, message);
        }
    }
}

/// Session audio shared with a sample-playing instrument.
pub(crate) struct PoolSample(pub(crate) Arc<SourceAudio>);

impl SampleSource for PoolSample {
    fn sample_rate(&self) -> f32 {
        self.0.buffer.sample_rate as f32
    }
    fn num_channels(&self) -> usize {
        self.0.buffer.channels.len()
    }
    fn channel(&self, ch: usize) -> Option<&[f32]> {
        self.0.channel(ch)
    }
}

/// Hands a strip's instrument the audio of its insert's sample source when it changed (a new
/// sample, a cleared one, or a new instance). Missing media plays nothing.
pub(crate) fn sync_sample(strip: &mut Strip, want: Option<&soundcraft_model::Insert>, s: &Session) {
    if want.is_some_and(|insert| super::is_third_party(&insert.plugin)) {
        // Hosted samples are copied into freshly prepared instances before adoption.
        return;
    }
    let audio = want.and_then(|i| i.sample).and_then(|id| s.pool.get(id));
    let same = match (strip.sample.as_ref(), audio) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    };
    if same {
        return;
    }
    if let Some(inst) = strip.instrument.as_mut() {
        let shared = audio.map(|a| Arc::new(PoolSample(Arc::clone(a))) as Arc<dyn SampleSource>);
        inst.plugin.set_sample(shared);
    }
    strip.sample = audio.cloned();
}

/// Clip bank and program events for a track's external patch destination. Controller timing
/// follows the same clip boundaries, tempo and real-time playback offset as instrument playback.
/// Every note the track plays through its external program output, in absolute session samples.
/// The returned pitch and velocity already include the track and clip real-time properties.
pub fn midi_program_notes(s: &Session, track: &Track) -> Vec<(Samples, Samples, u8, u8)> {
    let transform = MidiPlaybackTransform::new(s, track);
    let shift = crate::midi_transposer(s, track.id).map_or(0, crate::MidiTransposer::shift);
    let mut notes = Vec::new();
    for clip in track.clips().iter().filter(|clip| !clip.muted) {
        let ClipContent::Midi { sequence } = &clip.content else { continue };
        let base = s.tempo.samples_to_ticks(clip.start, s.sample_rate);
        let end_tick = transform.end_tick(s, clip, base);
        let clip_transform = midi_clip_rtp(s, clip.id);
        for note in sequence.notes.iter().filter(|note| !note.muted) {
            let mut note = clip_transform.map_note(transform.map_note(*note, base, end_tick));
            let Some(pitch) = crate::midi_transposer::transpose(note.pitch, shift) else { continue };
            note.pitch = pitch;
            let Some((on, off)) = MidiPlaybackTransform::span(s, clip, note, base) else { continue };
            notes.push((on.saturating_add(transform.offset), off.saturating_add(transform.offset), note.pitch, note.velocity));
        }
    }
    notes
}

pub fn midi_patch_changes(s: &Session, track: &Track) -> impl Iterator<Item = (Samples, [u8; 3])> {
    let (offset, delay) = rtp_offset(s, track);
    let rate = s.sample_rate;
    track
        .clips()
        .iter()
        .filter(|clip| !clip.muted)
        .flat_map(move |clip| {
            let ClipContent::Midi { sequence } = &clip.content else { return None };
            let base = s.tempo.samples_to_ticks(clip.start, rate);
            Some(sequence.ctrls.iter().filter_map(move |event| {
                if event.tick < 0 || !matches!(event.kind, CtrlKind::Program | CtrlKind::Cc(0 | 32)) {
                    return None;
                }
                let tick = base.saturating_add(event.tick.saturating_add(delay).max(0));
                let at = s.tempo.tick_to_samples(tick, rate);
                (at < clip.end()).then(|| (at.saturating_add(offset), ctrl_message(event.kind, event.value, 0)))
            }))
        })
        .flatten()
}
