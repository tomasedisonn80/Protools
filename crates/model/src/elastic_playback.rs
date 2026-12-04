//! Borrowed grain positions for realtime Elastic playback. The recipe contains no audio samples.
use crate::{Clip, ClipContent, ClipId, EditState, Session, TrackId, soundcraft_time::Samples};
use std::{io::Write, ops::Bound};

pub const PLAN: &str = "elastic.grains.";
pub const MODE: &str = "elastic.realtime.";
const WORD: usize = 8;
const HEADER: usize = 7;
const SEGMENT: usize = 6;

pub fn realtime(s: &Session, track: TrackId) -> bool {
    s.edit.flag(&format!("{MODE}{}", track.0))
}

pub fn set_realtime(edit: &mut EditState, track: TrackId, value: bool) {
    edit.set_flag(&format!("{MODE}{}", track.0), value);
}

pub struct SegmentPlan {
    pub output_start: u32,
    pub output_length: u32,
    pub input_start: u32,
    pub input_length: u32,
    pub hop: u32,
    pub starts: Vec<u32>,
}

fn key(id: ClipId) -> String {
    format!("{PLAN}{}=", id.0)
}

pub fn clear(edit: &mut EditState, id: ClipId) {
    let key = key(id);
    if let Some(flag) =
        edit.flags.range::<str, _>((Bound::Included(key.as_str()), Bound::Unbounded)).next().filter(|flag| flag.starts_with(&key)).cloned()
    {
        edit.flags.remove(&flag);
    }
}

pub fn store(s: &mut Session, clip: &Clip, segments: &[SegmentPlan], gain: f32) -> bool {
    let ClipContent::Audio { source, offset } = clip.content else { return false };
    let Ok(length) = u32::try_from(clip.length) else { return false };
    let (Ok(offset), Ok(count)) = (u32::try_from(offset), u32::try_from(segments.len())) else { return false };
    let mut text = key(clip.id);
    use std::fmt::Write as _;
    let _ = write!(text, "{:08x}{:016x}{:08x}{:08x}{:08x}{count:08x}", s.sample_rate.hz(), source.0, offset, length, gain.to_bits());
    let mut grain_index = 0_u32;
    for part in segments {
        let _ = write!(
            text,
            "{:08x}{:08x}{:08x}{:08x}{:08x}{grain_index:08x}",
            part.output_start, part.output_length, part.input_start, part.input_length, part.hop
        );
        grain_index = grain_index.saturating_add(part.starts.len() as u32);
    }
    for start in segments.iter().flat_map(|part| &part.starts) {
        let _ = write!(text, "{start:08x}");
    }
    clear(&mut s.edit, clip.id);
    s.edit.flags.insert(text);
    true
}

#[derive(Clone, Copy)]
pub struct PlaybackPlan<'a> {
    bytes: &'a [u8],
    length: u32,
    count: usize,
    offset: u32,
    gain: f32,
}

impl<'a> PlaybackPlan<'a> {
    pub fn for_clip(s: &'a Session, clip: &Clip) -> Option<Self> {
        let ClipContent::Audio { source, offset } = clip.content else { return None };
        let mut buffer = [0u8; PLAN.len() + 22];
        let mut writer = buffer.as_mut_slice();
        write!(writer, "{PLAN}{}=", clip.id.0).ok()?;
        let spare = writer.len();
        let key = std::str::from_utf8(&buffer[..buffer.len() - spare]).ok()?;
        let bytes = s.edit.flags.range::<str, _>((Bound::Included(key), Bound::Unbounded)).next()?.strip_prefix(key)?.as_bytes();
        let rate = read(bytes, 0)?;
        let id = (u64::from(read(bytes, 1)?) << 32) | u64::from(read(bytes, 2)?);
        let saved_offset = read(bytes, 3)?;
        let length = read(bytes, 4)?;
        let gain = f32::from_bits(read(bytes, 5)?);
        let count = read(bytes, 6)? as usize;
        if rate != s.sample_rate.hz()
            || id != source.0
            || i64::from(saved_offset) != offset
            || i64::from(length) != clip.length
            || !gain.is_finite()
            || count == 0
            || (HEADER + count.checked_mul(SEGMENT)?).checked_mul(WORD)? > bytes.len()
        {
            return None;
        }
        Some(Self { bytes, length, count, offset: saved_offset, gain })
    }

    fn part(self, position: u32) -> Option<Segment<'a>> {
        let mut first = 0;
        let mut last = self.count;
        while first < last {
            let middle = first + (last - first) / 2;
            let at = read(self.bytes, HEADER + middle * SEGMENT)?;
            if at <= position {
                first = middle + 1;
            } else {
                last = middle;
            }
        }
        let index = first.checked_sub(1)?;
        let base = HEADER + index * SEGMENT;
        let target = read(self.bytes, base)?;
        let target_length = read(self.bytes, base + 1)?;
        let start = read(self.bytes, base + 2)?;
        let length = read(self.bytes, base + 3)?;
        let hop = read(self.bytes, base + 4)?;
        let grains = read(self.bytes, base + 5)? as usize;
        if target_length == 0 || position.checked_sub(target)? >= target_length {
            return None;
        }
        let grain_end = if index + 1 < self.count {
            read(self.bytes, base + SEGMENT + 5)? as usize
        } else {
            self.bytes.len() / WORD - HEADER - self.count * SEGMENT
        };
        let header = HEADER + self.count * SEGMENT;
        let grain_start = header.checked_add(grains)?.checked_mul(WORD)?;
        let grain_end = header.checked_add(grain_end)?.checked_mul(WORD)?;
        Some(Segment {
            target,
            target_end: target.saturating_add(target_length),
            start: self.offset.saturating_add(start),
            length,
            hop,
            gain: self.gain,
            grains: self.bytes.get(grain_start..grain_end)?,
        })
    }

    pub fn reader(self) -> PlaybackReader<'a> {
        PlaybackReader { plan: self, part: None }
    }
}

pub struct PlaybackReader<'a> {
    plan: PlaybackPlan<'a>,
    part: Option<Segment<'a>>,
}

impl PlaybackReader<'_> {
    /// Return the current native-rate grain and its predecessor. Every channel shares the query.
    pub fn frame(&mut self, relative: Samples) -> Option<Frame> {
        let at = u32::try_from(relative).ok().filter(|at| *at < self.plan.length)?;
        if !self.part.is_some_and(|part| part.target <= at && at < part.target_end) {
            self.part = self.plan.part(at);
        }
        self.part?.frame(at)
    }
}

#[derive(Clone, Copy)]
struct Segment<'a> {
    target: u32,
    target_end: u32,
    start: u32,
    length: u32,
    hop: u32,
    gain: f32,
    grains: &'a [u8],
}

#[derive(Clone, Copy)]
pub struct Frame {
    first: Option<usize>,
    second: Option<usize>,
    blend: f32,
    gain: f32,
}

impl Frame {
    pub fn read(self, source: &[f32]) -> f32 {
        let sample = |index: Option<usize>| index.and_then(|index| source.get(index)).copied().unwrap_or(0.0);
        let a = sample(self.first);
        let b = sample(self.second);
        (a + (b - a) * self.blend) * self.gain
    }
}

impl Segment<'_> {
    fn frame(self, at: u32) -> Option<Frame> {
        let at = at - self.target;
        let input = |relative| (relative < self.length).then(|| self.start.saturating_add(relative) as usize);
        if self.hop == 0 || at < self.hop {
            return Some(Frame { first: input(at), second: None, blend: 0.0, gain: self.gain });
        }
        let grain = (at / self.hop) as usize;
        let phase = at % self.hop;
        let earlier = read(self.grains, grain - 1)?.saturating_add(self.hop).saturating_add(phase);
        let later = read(self.grains, grain)?.saturating_add(phase);
        let blend = 0.5 - 0.5 * (std::f32::consts::PI * phase as f32 / self.hop as f32).cos();
        Some(Frame { first: input(earlier), second: input(later), blend, gain: self.gain })
    }
}

fn read(bytes: &[u8], word: usize) -> Option<u32> {
    let at = word.checked_mul(WORD)?;
    bytes.get(at..at.checked_add(WORD)?)?.iter().try_fold(0_u32, |value, &digit| {
        let digit = match digit {
            b'0'..=b'9' => digit - b'0',
            b'a'..=b'f' => digit - b'a' + 10,
            _ => return None,
        };
        Some((value << 4) | u32::from(digit))
    })
}
