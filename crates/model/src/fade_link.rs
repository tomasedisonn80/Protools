//! Complementary gain laws for an authored pair of overlapping audio clips.
use crate::{
    Clip, ClipId, EditState, Fade, Session,
    soundcraft_time::{Range, Samples},
};
use std::io::Write;
use std::ops::Bound;

pub const PREFIX: &str = "clip.fade_link.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Law {
    EqualGain,
    EqualPower,
}

impl Law {
    pub fn id(self) -> &'static str {
        match self {
            Self::EqualGain => "equal_gain",
            Self::EqualPower => "equal_power",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "equal_gain" => Some(Self::EqualGain),
            "equal_power" => Some(Self::EqualPower),
            _ => None,
        }
    }

    fn complement(self, gain: f32) -> f32 {
        match self {
            Self::EqualGain => 1.0 - gain,
            Self::EqualPower => (1.0 - gain * gain).max(0.0).sqrt(),
        }
    }
}

#[derive(Clone, Copy)]
struct Side {
    other: ClipId,
    law: Law,
    driver: bool,
}

fn key(clip: ClipId, incoming: bool) -> String {
    format!("{PREFIX}{}.{}=", if incoming { "in" } else { "out" }, clip.0)
}

fn side(edit: &EditState, clip: ClipId, incoming: bool) -> Option<Side> {
    let mut bytes = [0; PREFIX.len() + 26];
    let mut cursor = bytes.as_mut_slice();
    write!(cursor, "{PREFIX}{}.{}=", if incoming { "in" } else { "out" }, clip.0).ok()?;
    let remaining = cursor.len();
    let key = std::str::from_utf8(bytes.get(..bytes.len() - remaining)?).ok()?;
    let tail = edit.flags.range::<str, _>((Bound::Included(key), Bound::Unbounded)).next()?.strip_prefix(key)?;
    let (other, tail) = tail.split_once(',')?;
    let (law, driver) = tail.split_once(',')?;
    let driver = match driver {
        "1" => true,
        "0" => false,
        _ => return None,
    };
    Some(Side { other: ClipId(other.parse().ok()?), law: Law::parse(law)?, driver })
}

fn store_side(edit: &mut EditState, clip: ClipId, incoming: bool, side: Option<Side>) {
    let key = key(clip, incoming);
    if let Some(old) = edit.flags.range(key.clone()..).next().filter(|flag| flag.starts_with(&key)).cloned() {
        edit.flags.remove(&old);
    }
    if let Some(side) = side {
        edit.flags.insert(format!("{key}{},{},{}", side.other.0, side.law.id(), u8::from(side.driver)));
    }
}

pub fn unlink(edit: &mut EditState, clip: ClipId, incoming: bool) {
    let old = side(edit, clip, incoming);
    store_side(edit, clip, incoming, None);
    if let Some(old) = old
        && side(edit, old.other, !incoming).is_some_and(|partner| partner.other == clip)
    {
        store_side(edit, old.other, !incoming, None);
    }
}

pub fn link(edit: &mut EditState, outgoing: ClipId, incoming: ClipId, law: Law) {
    unlink(edit, outgoing, false);
    unlink(edit, incoming, true);
    store_side(edit, outgoing, false, Some(Side { other: incoming, law, driver: false }));
    store_side(edit, incoming, true, Some(Side { other: outgoing, law, driver: true }));
}

pub fn make_driver(edit: &mut EditState, clip: ClipId, incoming: bool) {
    let Some(mut current) = side(edit, clip, incoming).filter(|side| !side.driver) else { return };
    let Some(mut other) = side(edit, current.other, !incoming).filter(|other| other.other == clip && other.law == current.law) else { return };
    current.driver = true;
    other.driver = false;
    store_side(edit, clip, incoming, Some(current));
    store_side(edit, current.other, !incoming, Some(other));
}

pub fn overlap(outgoing: &Clip, incoming: &Clip) -> Option<Range> {
    let len = outgoing.end().saturating_sub(incoming.start);
    (outgoing.is_audio()
        && incoming.is_audio()
        && outgoing.start <= incoming.start
        && outgoing.end() <= incoming.end()
        && len > 0
        && outgoing.fade_out.len >= len
        && incoming.fade_in.len >= len)
        .then(|| Range::new(incoming.start, outgoing.end()))
}

#[derive(Clone, Copy)]
pub struct Follower {
    law: Law,
    overlap: Range,
    driver_fade: Fade,
    driver_start: Samples,
    driver_end: Samples,
    driver_incoming: bool,
}

impl Follower {
    pub fn gain(self, at: Samples) -> Option<f32> {
        if !self.overlap.contains(at) {
            return None;
        }
        let time = if self.driver_incoming { at.saturating_sub(self.driver_start) } else { self.driver_end.saturating_sub(at) };
        Some(self.law.complement(self.driver_fade.gain(time as f32 / self.driver_fade.len as f32)))
    }
}

/// Resolve the arrangement once before rendering a block. Neither this nor per-sample
/// evaluation allocates. Orphaned, asymmetric or no longer overlapping records do not link.
pub fn follower(s: &Session, clip: &Clip, incoming: bool) -> Option<Follower> {
    let stored = side(&s.edit, clip.id, incoming).filter(|side| !side.driver)?;
    let partner = side(&s.edit, stored.other, !incoming)?;
    let (track, _) = s.find_clip(clip.id)?;
    let (other_track, driver) = s.find_clip(stored.other)?;
    if other_track != track || partner.other != clip.id || partner.law != stored.law || !partner.driver {
        return None;
    }
    let overlap = if incoming { overlap(driver, clip)? } else { overlap(clip, driver)? };
    let mut driver_fade = if incoming { driver.fade_out } else { driver.fade_in };
    let offset = crate::clip_gain::fade_offset(&s.edit, driver, !incoming);
    driver_fade.len = driver_fade.len.saturating_sub(offset);
    let driver_start = if incoming { driver.start } else { driver.start.saturating_add(offset) };
    Some(Follower { law: stored.law, overlap, driver_fade, driver_start, driver_end: driver.end(), driver_incoming: !incoming })
}

/// Sample gain for both sides of a clip. Linked followers override only their own fade.
#[derive(Clone, Copy)]
pub struct LinkedFades {
    incoming: Option<Follower>,
    outgoing: Option<Follower>,
}

impl LinkedFades {
    pub fn new(s: &Session, clip: &Clip) -> Self {
        Self { incoming: follower(s, clip, true), outgoing: follower(s, clip, false) }
    }

    pub fn gain(self, clip: &Clip, rel: Samples, fades: (Fade, Fade), offsets: (Samples, Samples), bypassed: bool) -> f32 {
        let factors = crate::clip_gain::fade_factors(clip.length, rel, fades, offsets);
        let at = clip.start.saturating_add(rel);
        let factors = (
            self.incoming.and_then(|curve| curve.gain(at)).unwrap_or(factors.0),
            self.outgoing.and_then(|curve| curve.gain(at)).unwrap_or(factors.1),
        );
        crate::clip_gain::at_with_gains(clip, rel, factors, bypassed)
    }
}
