//! Retain source-to-musical anchor positions while the conductor tempo changes.
use super::{
    Anchor, MAX_ANCHORS, Warp,
    analysis::{editable_map, insert_pins},
    current_warp, encode, ensure_unlocked, query, render_saved_warp, rendered_key, save_rendered, set_range, store,
};
use crate::{
    Engine, Result,
    cmd::{bad, clip_analysis::elastic_events},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use soundcraft_model::{Clip, ClipId, Session, Track, TrackKind};
use soundcraft_time::{MAX_POSITION, Range, Samples, to_samples};
use std::collections::{BTreeMap, BTreeSet};

const FOLLOW: &str = "clip.follow_session_tempo";

#[derive(Clone, Copy, Deserialize, Serialize)]
pub(super) struct BeatPin {
    pub source: Samples,
    ticks: f64,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Follow {
    pub start_sample: Samples,
    start_tick: f64,
    pub pins: Vec<BeatPin>,
}

impl Follow {
    pub fn valid(&self, source_length: Samples) -> bool {
        (0.0..=MAX_POSITION as f64).contains(&self.start_tick)
            && (2..=MAX_ANCHORS + 2).contains(&self.pins.len())
            && self.pins.first().is_some_and(|pin| pin.source == 0 && pin.ticks == 0.0)
            && self.pins.last().is_some_and(|pin| pin.source == source_length && (0.0..=MAX_POSITION as f64 - self.start_tick).contains(&pin.ticks))
            && self.pins.windows(2).all(|pair| pair[0].source < pair[1].source && pair[0].ticks < pair[1].ticks)
    }

    fn capture(s: &Session, clip: &Clip, warp: &Warp, command: &str) -> Result<Self> {
        let tick_at = |sample| s.tempo.samples_to_ticks_f(sample, s.sample_rate);
        let start_tick = tick_at(clip.start);
        let end_tick = tick_at(clip.end());
        let mut samples: BTreeMap<_, _> = warp.points().map(|point| (point.source, point.target)).collect();
        for tempo in s.tempo.tempos().iter().filter(|tempo| (tempo.tick as f64) > start_tick && (tempo.tick as f64) < end_tick) {
            let at = s.tempo.tick_to_samples(tempo.tick, s.sample_rate) - clip.start;
            let Some((&left, &left_at)) =
                samples.iter().find(|&(_, target)| *target >= at).and_then(|(source, _)| samples.range(..*source).next_back())
            else {
                continue;
            };
            let Some((&right, &right_at)) = samples.range((std::ops::Bound::Excluded(left), std::ops::Bound::Unbounded)).next() else { continue };
            let source = left + to_samples((at - left_at) as f64 * (right - left) as f64 / (right_at - left_at) as f64);
            samples.entry(source).or_insert(at);
        }
        let pins = samples.into_iter().map(|(source, sample)| BeatPin { source, ticks: tick_at(clip.start + sample) - start_tick }).collect();
        let follow = Self { start_sample: clip.start, start_tick, pins };
        if !follow.valid(warp.source.length) {
            return Err(bad(command, "the source and tempo ranges cannot form distinct musical Warp anchors"));
        }
        Ok(follow)
    }

    fn project(&self, s: &Session, start_tick: f64, command: &str) -> Result<(Range, Vec<Anchor>)> {
        let sample_at = |tick: f64| {
            let floor = tick.floor() as i64;
            let a = s.tempo.tick_to_samples(floor, s.sample_rate);
            let b = s.tempo.tick_to_samples(floor + 1, s.sample_rate);
            a + to_samples((tick - floor as f64) * (b - a) as f64)
        };
        let mut pins: BTreeMap<_, _> = self.pins.iter().map(|pin| (pin.source, start_tick + pin.ticks)).collect();
        let stop = start_tick + self.pins.last().unwrap().ticks;
        for tempo in s.tempo.tempos().iter().map(|tempo| tempo.tick as f64).filter(|tick| *tick > start_tick && *tick < stop) {
            let relative = tempo - start_tick;
            let i = self.pins.partition_point(|pin| pin.ticks < relative);
            let Some((left, right)) = i.checked_sub(1).and_then(|left| self.pins.get(left).zip(self.pins.get(i))) else { continue };
            let fraction = (relative - left.ticks) / (right.ticks - left.ticks);
            let source = left.source + to_samples(fraction * (right.source - left.source) as f64);
            pins.entry(source).or_insert(tempo);
        }
        let start = sample_at(start_tick);
        let end = sample_at(stop);
        let interior = pins.len().saturating_sub(2);
        let anchors: Vec<_> =
            pins.into_iter().skip(1).take(interior).map(|(source, tick)| Anchor { source, target: sample_at(tick) - start }).collect();
        if anchors.is_empty()
            || anchors.len() > MAX_ANCHORS
            || start < 0
            || end > MAX_POSITION
            || end <= start
            || !super::valid_positions(anchors.iter().map(|anchor| anchor.target), end - start)
        {
            return Err(bad(command, "the conductor tempo would collapse musical Warp anchors or move them outside the timeline"));
        }
        Ok((Range::new(start, end), anchors))
    }
}

pub(in crate::cmd) fn set(e: &mut Engine, p: &Value) -> Result<Value> {
    let (track, clip) = super::selected(e, p, FOLLOW)?;
    let enabled = p.get("enabled").and_then(Value::as_bool).ok_or_else(|| bad(FOLLOW, "choose whether this clip follows Session Tempo"))?;
    let s = e.session();
    let mut warp = editable_map(s, clip, FOLLOW)?;
    if enabled == warp.follow.is_some() {
        return query(e, p);
    }
    ensure_unlocked(clip, FOLLOW)?;
    if enabled {
        if !s.track(track).is_some_and(eligible) {
            return Err(bad(FOLLOW, "enable Elastic Audio on a tick-based audio track"));
        }
        if warp.anchors.is_empty() {
            let mut anchors: Vec<_> = elastic_events(s, clip)
                .into_iter()
                .flatten()
                .filter_map(|event| {
                    let source = event.source - warp.source.offset;
                    let target = event.at - clip.start;
                    (source > 0 && target > 0 && source < warp.source.length && target < clip.length).then_some(Anchor { source, target })
                })
                .collect();
            anchors.dedup_by_key(|pin| pin.target);
            if anchors.is_empty() {
                anchors.push(Anchor { source: warp.source.length / 2, target: clip.length / 2 });
            }
            insert_pins(&mut warp, anchors, FOLLOW)?;
        }
        warp.follow = Some(Follow::capture(s, clip, &warp, FOLLOW)?);
    } else {
        warp.follow = None;
    }
    let encoded = encode(&warp, FOLLOW)?;
    let id = clip.id;
    let s = e.session_mut();
    store(s, id, encoded);
    if warp.rendered.is_some() {
        s.edit.flags.insert(rendered_key(id));
    }
    query(e, p)
}

fn eligible(track: &Track) -> bool {
    track.kind == TrackKind::Audio && track.ticks_timebase && track.elastic.is_some()
}

pub(super) fn recapture(s: &Session, clip: &Clip, warp: &mut Warp, command: &str) -> Result<()> {
    if warp.follow.is_some() {
        warp.follow = Some(Follow::capture(s, clip, warp, command)?);
    }
    Ok(())
}

struct TempoEdit {
    track: usize,
    playlist: usize,
    clip: usize,
    range: Range,
    warp: Warp,
}

pub(crate) fn reconcile(e: &mut Engine, before: &Session, command: &str) -> Result<()> {
    let s = e.session();
    if before.tempo.tempos() == s.tempo.tempos() || matches!(command, "session.open" | "session.new" | "session.revert" | "session.close") {
        return Ok(());
    }
    let mut edits = Vec::new();
    let mut ranges = BTreeMap::<ClipId, Range>::new();
    for (track_index, track) in s.tracks.iter().enumerate().filter(|(_, track)| eligible(track)) {
        for (playlist_index, playlist) in track.playlists.iter().enumerate() {
            for (clip_index, clip) in playlist.clips.iter().enumerate() {
                let Some(mut warp) = super::read(s, clip.id).filter(|map| map.follow.is_some()) else { continue };
                let mut follow = warp.follow.take().unwrap();
                if follow.start_sample != clip.start {
                    follow.start_tick = before.tempo.samples_to_ticks_f(clip.start, before.sample_rate);
                }
                let (range, points) = follow.project(s, follow.start_tick, command)?;
                if range == clip.range()
                    && warp
                        .points()
                        .skip(1)
                        .take(warp.anchors.len() + warp.exterior_events.iter().flatten().count())
                        .map(|pin| (pin.source, pin.target))
                        .eq(points.iter().map(|pin| (pin.source, pin.target)))
                {
                    continue;
                }
                ensure_unlocked(clip, command)?;
                current_warp(s, clip, command)?;
                follow.start_sample = range.start;
                warp.follow = Some(follow);
                warp.anchors = points;
                warp.exterior_events = [None; 2];
                warp.target_length = range.len();
                ranges.insert(clip.id, range);
                edits.push(TempoEdit { track: track_index, playlist: playlist_index, clip: clip_index, range, warp });
            }
        }
    }
    for edit in &edits {
        let clips = &s.tracks[edit.track].playlists[edit.playlist].clips;
        let current = &clips[edit.clip];
        if clips.iter().any(|other| {
            other.id != current.id
                && edit.range.overlaps(&ranges.get(&other.id).copied().unwrap_or_else(|| other.range()))
                && !current.range().overlaps(&other.range())
        }) {
            return Err(bad(command, format!("the tempo would move `{}` into another clip", current.name)));
        }
    }
    if edits.is_empty() {
        return Ok(());
    }

    let s = e.session_mut();
    let mut changed_playlists = BTreeSet::new();
    for edit in edits {
        let mut next = s.tracks[edit.track].playlists[edit.playlist].clips[edit.clip].clone();
        next.start = edit.range.start;
        set_range(&mut next, edit.range);
        let algorithm = s.tracks[edit.track].elastic.as_deref().unwrap_or("varispeed");
        if soundcraft_model::elastic_playback::realtime(s, s.tracks[edit.track].id) {
            super::live::save_live(s, &mut next, edit.warp, command)?;
        } else {
            let audio = render_saved_warp(s, &next, &edit.warp, algorithm, command)?;
            save_rendered(s, &mut next, edit.warp, audio, command)?;
        }
        s.tracks[edit.track].playlists[edit.playlist].clips[edit.clip] = next;
        changed_playlists.insert((edit.track, edit.playlist));
    }
    for (track, playlist) in changed_playlists {
        s.tracks[track].playlists[playlist].clips.sort_by_key(|clip| clip.start);
    }
    Ok(())
}
