//! Project detected source samples through the saved Warp map.
use super::{Anchor, MAX_ANCHORS, Warp, basis, current_warp, encode, ensure_unlocked, query, rendered_key, selected, store, valid_positions};
use crate::{
    Engine, Result,
    cmd::{bad, clip_analysis::elastic_events},
};
use serde_json::Value;
use soundcraft_model::{Clip, Session, SourceId};
use soundcraft_time::{Samples, to_samples};

const PROMOTE: &str = "clip.promote_elastic_event";

pub(in crate::cmd) struct SourceTimeline {
    pub source: SourceId,
    pub offset: Samples,
    pub length: Samples,
    start: Samples,
    points: Vec<Anchor>,
}

impl SourceTimeline {
    pub fn target_at(&self, source: Samples) -> Option<Samples> {
        let relative = source.checked_sub(self.offset)?;
        self.map(relative, |pin| pin.source, |pin| pin.target).map(|target| self.start.saturating_add(target))
    }

    pub fn source_at(&self, target: Samples) -> Option<Samples> {
        let relative = target.checked_sub(self.start)?;
        self.map(relative, |pin| pin.target, |pin| pin.source).map(|source| self.offset.saturating_add(source))
    }

    fn map(&self, sample: Samples, input: impl Fn(Anchor) -> Samples, output: impl Fn(Anchor) -> Samples) -> Option<Samples> {
        let index = self.points.partition_point(|pin| input(*pin) <= sample);
        let a = *self.points.get(index.checked_sub(1)?)?;
        let b = *self.points.get(index)?;
        let from = input(a);
        let distance = input(b) - from;
        let span = output(b) - output(a);
        let fraction = (sample - from) as f64 / distance as f64;
        Some(output(a).saturating_add(to_samples(fraction * span as f64)))
    }
}

pub(in crate::cmd) fn geometry(s: &Session, clip: &Clip) -> Option<SourceTimeline> {
    let (source, points) = if let Some(warp) = current_warp(s, clip, PROMOTE).ok()? {
        let points = warp.points().collect::<Vec<_>>();
        (warp.source, points)
    } else {
        let source = basis(s, clip).ok()?;
        (source, vec![Anchor { source: 0, target: 0 }, Anchor { source: source.length, target: clip.length }])
    };
    Some(SourceTimeline { source: source.id, offset: source.offset, length: source.length, start: clip.start, points })
}

pub(in crate::cmd) fn promote(e: &mut Engine, p: &Value) -> Result<Value> {
    let (_, clip) = selected(e, p, PROMOTE)?;
    ensure_unlocked(clip, PROMOTE)?;
    let s = e.session();
    let address = p.get("source").and_then(Value::as_i64).ok_or_else(|| bad(PROMOTE, "enter the original analysis event's source sample"))?;
    let event = elastic_events(s, clip)
        .and_then(|events| events.into_iter().find(|event| event.source == address))
        .ok_or_else(|| bad(PROMOTE, "choose a visible analysis event in the clip"))?;
    let mut warp = editable_map(s, clip, PROMOTE)?;
    let source = address.saturating_sub(warp.source.offset);
    let target = event.at.saturating_sub(clip.start);
    let point = Anchor { source, target };
    if warp.anchors.binary_search_by_key(&source, |pin| pin.source).is_ok() {
        return query(e, p);
    }
    insert_pins(&mut warp, [point], PROMOTE)?;
    super::tempo::recapture(s, clip, &mut warp, PROMOTE)?;
    let encoded = encode(&warp, PROMOTE)?;
    let id = clip.id;
    let s = e.session_mut();
    store(s, id, encoded);
    if warp.rendered.is_some() {
        s.edit.flags.insert(rendered_key(id));
    }
    query(e, p)
}

pub(super) fn editable_map(s: &Session, clip: &Clip, command: &str) -> Result<Warp> {
    match current_warp(s, clip, command)? {
        Some(warp) => Ok(warp),
        None => Ok(Warp {
            source: basis(s, clip)?,
            anchors: Vec::new(),
            original_start_delta: 0,
            target_length: clip.length,
            rendered: None,
            exterior_events: [None; 2],
            follow: None,
        }),
    }
}

pub(super) fn insert_pins(warp: &mut Warp, pins: impl IntoIterator<Item = Anchor>, command: &str) -> Result<()> {
    for pin in pins {
        if let Some(existing) = warp.anchors.iter().find(|anchor| anchor.source == pin.source) {
            if existing.target != pin.target {
                return Err(bad(command, "an existing Warp anchor occupies the selected source sample"));
            }
        } else {
            warp.anchors.push(pin);
        }
    }
    warp.anchors.sort_unstable_by_key(|pin| pin.source);
    let first = warp.anchors.first().map(|pin| pin.source);
    let last = warp.anchors.last().map(|pin| pin.source);
    // A previously moved exterior event can become an internal pin. Keep it in the ordered map.
    for (index, point) in warp.exterior_events.iter_mut().enumerate() {
        let Some(pin) = *point else { continue };
        let became_internal = if index == 0 { first.is_some_and(|left| pin.source >= left) } else { last.is_some_and(|right| pin.source <= right) };
        if became_internal {
            if let Some(existing) = warp.anchors.iter().find(|anchor| anchor.source == pin.source) {
                if existing.target != pin.target {
                    return Err(bad(command, "an existing exterior anchor occupies the selected source sample"));
                }
            } else {
                warp.anchors.push(pin);
            }
            *point = None;
        }
    }
    warp.anchors.sort_unstable_by_key(|pin| pin.source);
    if warp.anchors.len() > MAX_ANCHORS
        || !valid_positions(warp.anchors.iter().map(|pin| pin.source), warp.source.length)
        || !valid_positions(warp.anchors.iter().map(|pin| pin.target), warp.target_length)
    {
        return Err(bad(command, "choose positions with distinct samples inside the source and target ranges"));
    }
    Ok(())
}
