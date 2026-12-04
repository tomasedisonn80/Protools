//! Persisted clip group relationships and playback controls shared by editing and mixing.
use crate::soundcraft_time::{Range, Samples};
use crate::{Clip, EditState, FadeShape, Session};
use std::io::Write;
use std::ops::Bound;

pub const PARENT_PREFIX: &str = "clip.group_parent.";
pub const RANGE_PREFIX: &str = "clip.group_bounds.";
pub const FADE_IN_PREFIX: &str = "clip.group_fade_in.";
pub const FADE_OUT_PREFIX: &str = "clip.group_fade_out.";

fn entry<'a>(edit: &'a EditState, prefix: &str, group: u64) -> Option<&'a str> {
    let mut bytes = [0; 64];
    let mut cursor = bytes.as_mut_slice();
    write!(cursor, "{prefix}{group}=").ok()?;
    let remaining = cursor.len();
    let key = std::str::from_utf8(bytes.get(..bytes.len() - remaining)?).ok()?;
    edit.flags.range::<str, _>((Bound::Included(key), Bound::Unbounded)).next()?.strip_prefix(key)
}

pub fn lineage(edit: &EditState, group: u64) -> impl Iterator<Item = u64> + Clone + '_ {
    std::iter::successors(Some(group), |&group| {
        let parent = entry(edit, PARENT_PREFIX, group)?.parse::<u64>().ok()?;
        (parent > group).then_some(parent)
    })
}

pub fn root(edit: &EditState, group: u64) -> u64 {
    lineage(edit, group).last().unwrap_or(group)
}

pub fn contains(edit: &EditState, clip: &Clip, group: u64) -> bool {
    clip.group.is_some_and(|leaf| lineage(edit, leaf).any(|ancestor| ancestor == group))
}

pub fn material_span(s: &Session, group: u64) -> Option<Range> {
    let mut clips = s.tracks.iter().flat_map(|track| track.clips()).filter(|clip| contains(&s.edit, clip, group));
    let first = clips.next()?.range();
    Some(clips.fold(first, |span, clip| Range::new(span.start.min(clip.start), span.end.max(clip.end()))))
}

#[derive(Clone, Copy)]
pub struct FadeCurve {
    pub range: Range,
    pub shape: FadeShape,
    pub incoming: bool,
}

impl FadeCurve {
    pub fn gain(self, at: Samples) -> f32 {
        let progress = at.saturating_sub(self.range.start) as f32 / self.range.len() as f32;
        self.shape.gain(if self.incoming { progress.clamp(0.0, 1.0) } else { 1.0 - progress.clamp(0.0, 1.0) })
    }
}

pub fn fade_prefix(incoming: bool) -> &'static str {
    if incoming { FADE_IN_PREFIX } else { FADE_OUT_PREFIX }
}

pub fn fade_value(edit: &EditState, group: u64, incoming: bool) -> Option<&str> {
    entry(edit, fade_prefix(incoming), group)
}

pub fn fade_from_value(value: &str, anchor: Samples, incoming: bool) -> Option<FadeCurve> {
    let (offset, rest) = value.split_once(',')?;
    let (length, rest) = rest.split_once(',')?;
    let shape = FadeShape::ALL.get(rest.split(',').next()?.parse::<usize>().ok()?).copied()?;
    let start = anchor.saturating_add(offset.parse::<Samples>().ok()?);
    let end = start.saturating_add(length.parse::<Samples>().ok()?);
    (end > start).then_some(FadeCurve { range: Range::new(start, end), shape, incoming })
}

pub fn fades(s: &Session, leaf: Option<u64>) -> impl Iterator<Item = FadeCurve> + '_ {
    leaf.into_iter().flat_map(|leaf| lineage(&s.edit, leaf)).flat_map(|group| {
        let incoming = fade_value(&s.edit, group, true);
        let outgoing = fade_value(&s.edit, group, false);
        let anchor = (incoming.is_some() || outgoing.is_some()).then(|| material_span(s, group)).flatten().map(|span| span.start);
        [
            incoming.zip(anchor).and_then(|(value, start)| fade_from_value(value, start, true)),
            outgoing.zip(anchor).and_then(|(value, start)| fade_from_value(value, start, false)),
        ]
        .into_iter()
        .flatten()
    })
}

pub const GAIN_PREFIX: &str = "clip.group_gain.";
const POINT_BYTES: usize = 28;

/// Store signed relative origin followed by sorted, fixed-width points. The mixer can seek
/// directly to either endpoint of an interpolation segment without allocating or decoding a list.
pub fn set_gain(edit: &mut EditState, group: u64, offset: Samples, points: &[(Samples, f32)]) {
    use std::fmt::Write as _;

    let key = format!("{GAIN_PREFIX}{group}=");
    if let Some(prior) = edit.flags.range(key.clone()..).next().filter(|flag| flag.starts_with(&key)).cloned() {
        edit.flags.remove(&prior);
    }
    if !points.is_empty() {
        let mut record = format!("{key}{offset},");
        for &(at, db) in points {
            let _ = write!(record, "{at:020}{:08x}", db.to_bits());
        }
        edit.flags.insert(record);
    }
}

#[derive(Clone, Copy)]
pub struct GainEnvelope<'a> {
    start: Samples,
    samples: &'a [u8],
}

impl GainEnvelope<'_> {
    fn len(self) -> usize {
        self.samples.len() / POINT_BYTES
    }

    fn point(self, index: usize) -> Option<(Samples, f32)> {
        let base = index.checked_mul(POINT_BYTES)?;
        let bytes = self.samples.get(base..base.checked_add(POINT_BYTES)?)?;
        let at = std::str::from_utf8(&bytes[..20]).ok()?.parse().ok()?;
        let db = f32::from_bits(u32::from_str_radix(std::str::from_utf8(&bytes[20..]).ok()?, 16).ok()?);
        (at >= 0 && db.is_finite()).then_some((at, db))
    }

    pub fn points(self) -> impl Iterator<Item = (Samples, f32)> {
        (0..self.len()).filter_map(move |index| self.point(index))
    }

    fn db_at(self, at: Samples) -> Option<f32> {
        let position = at.saturating_sub(self.start);
        let mut first = 0;
        let mut last = self.len();
        while first < last {
            let middle = first + (last - first) / 2;
            if self.point(middle)?.0 < position {
                first = middle + 1;
            } else {
                last = middle;
            }
        }
        let next = self.point(first);
        let last = first.checked_sub(1).and_then(|index| self.point(index));
        match (last, next) {
            (Some((start, from)), Some((end, to))) if start < end => Some(from + (to - from) * (position - start) as f32 / (end - start) as f32),
            (_, Some((_, db))) | (Some((_, db)), _) => Some(db),
            _ => None,
        }
    }

    pub fn gain(self, at: Samples) -> f32 {
        match self.db_at(at) {
            Some(db) if db <= -144.0 => 0.0,
            Some(db) => 10_f32.powf(db.min(36.0) / 20.0),
            None => 1.0,
        }
    }
}

pub fn gain_envelope(s: &Session, group: u64) -> Option<GainEnvelope<'_>> {
    let (offset, points) = entry(&s.edit, GAIN_PREFIX, group)?.split_once(',')?;
    if points.is_empty() || !points.len().is_multiple_of(POINT_BYTES) {
        return None;
    }
    let start = material_span(s, group)?.start.saturating_add(offset.parse::<Samples>().ok()?);
    Some(GainEnvelope { start, samples: points.as_bytes() })
}

pub fn gains(s: &Session, leaf: Option<u64>) -> impl Iterator<Item = GainEnvelope<'_>> + '_ {
    leaf.into_iter().flat_map(|leaf| lineage(&s.edit, leaf)).filter_map(|group| gain_envelope(s, group))
}
