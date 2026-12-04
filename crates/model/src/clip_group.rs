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
