//! Move one authored anchor, rendering only the two neighboring segments.
use super::{Anchor, Segment, Warp, current_warp, ensure_unlocked, exterior_params, install_rendered, processor_limits, query, selected};
use crate::{Engine, Result, cmd::bad, io};
use craft_audio::AudioBuffer;
use serde_json::Value;
use soundcraft_model::{Clip, ClipContent, Session, TrackId};

const RANGE: &str = "clip.warp_selection";
const MOVE: &str = "clip.warp_interior";

pub(in crate::cmd) fn apply(e: &mut Engine, p: &Value) -> Result<Value> {
    let (track, clip) = selected(e, p, MOVE)?;
    ensure_unlocked(clip, MOVE)?;
    let (source, target) = exterior_params(e, p, MOVE)?;
    let warp = current_warp(e.session(), clip, MOVE)?.ok_or_else(|| bad(MOVE, "add a Warp anchor before moving it"))?;
    let edit = Move { track, clip, source, target, command: MOVE };
    if let Some((next, warp, audio)) = edit.prepare(e.session(), warp)? {
        install_rendered(e.session_mut(), track, next, warp, audio, MOVE)?;
    }
    query(e, p)
}

pub(in crate::cmd) fn range(e: &mut Engine, p: &Value) -> Result<Value> {
    use super::analysis::{editable_map, geometry, insert_pins};

    let (track, clip) = selected(e, p, RANGE)?;
    ensure_unlocked(clip, RANGE)?;
    let (source, target) = exterior_params(e, p, RANGE)?;
    let s = e.session();
    let range = s.edit.selection;
    if range.is_empty() || range.start <= clip.start || range.end >= clip.end() || !s.edit.selected_tracks.contains(&track) {
        return Err(bad(RANGE, "select an interior time range on the audio clip"));
    }
    if target <= range.start || target >= range.end {
        return Err(bad(RANGE, "keep the destination inside the selected range"));
    }
    let mut warp = editable_map(s, clip, RANGE)?;
    let geometry = geometry(s, clip).ok_or_else(|| bad(RANGE, "the source Warp map is unavailable"))?;
    let event_at = geometry
        .target_at(geometry.offset.saturating_add(source))
        .filter(|at| *at > range.start && *at < range.end)
        .ok_or_else(|| bad(RANGE, "pick up an event inside the selected range"))?;
    let boundary = |at| -> Result<Anchor> {
        let source = geometry.source_at(at).ok_or_else(|| bad(RANGE, "the selected boundary is outside the source audio"))?;
        Ok(Anchor { source: source - geometry.offset, target: at - clip.start })
    };
    insert_pins(&mut warp, [boundary(range.start)?, Anchor { source, target: event_at - clip.start }, boundary(range.end)?], RANGE)?;
    let edit = Move { track, clip, source, target, command: RANGE };
    if let Some((next, warp, audio)) = edit.prepare(s, warp)? {
        install_rendered(e.session_mut(), track, next, warp, audio, RANGE)?;
    }
    query(e, p)
}

struct Move<'a> {
    track: TrackId,
    clip: &'a Clip,
    source: i64,
    target: i64,
    command: &'static str,
}

impl Move<'_> {
    fn prepare(&self, s: &Session, mut warp: Warp) -> Result<Option<(Clip, Warp, Option<AudioBuffer>)>> {
        let Self { track, clip, source, target, command } = *self;
        let index = warp.anchors.binary_search_by_key(&source, |pin| pin.source).map_err(|_| bad(command, "choose an authored Warp anchor"))?;
        let old = warp.anchors[index];
        let target = target.saturating_sub(clip.start);
        if target == old.target {
            return Ok(None);
        }

        let (left, right) = {
            let mut points = warp.points();
            let invalid_pins = || bad(command, "the surrounding Warp anchors are invalid");
            let left = points.by_ref().take_while(|pin| pin.source < source).last().ok_or_else(invalid_pins)?;
            let right = points.next().filter(|pin| pin.source > source).ok_or_else(invalid_pins)?;
            (left, right)
        };
        if target <= left.target || target >= right.target {
            return Err(bad(command, "the destination must stay between the surrounding Warp anchors"));
        }
        let segments = [
            Segment { source_start: left.source, source_len: source - left.source, target_len: target - left.target },
            Segment { source_start: source, source_len: right.source - source, target_len: right.target - target },
        ];
        let audio =
            if soundcraft_model::elastic_playback::realtime(s, track) { None } else { Some(self.render(s, &warp, [left, right], segments)?) };
        warp.anchors[index].target = target;
        Ok(Some((clip.clone(), warp, audio)))
    }

    fn render(&self, s: &Session, warp: &Warp, [left, right]: [Anchor; 2], segments: [Segment; 2]) -> Result<AudioBuffer> {
        let Self { track, clip, command, .. } = *self;
        let ClipContent::Audio { source, offset } = clip.content else { return Err(bad(command, "select one audio clip")) };
        let fixed = s.pool.get(source).ok_or_else(|| bad(command, "the current clip audio is unavailable"))?;
        let original = s.pool.get(warp.source.id).ok_or_else(|| bad(command, "the original clip audio is unavailable"))?;
        let width = original.buffer.channels.len();
        if width == 0 || width != fixed.buffer.channels.len() {
            return Err(bad(command, "the current and original clips must have matching audio channels"));
        }
        let limit = io::render_limit(width).min(soundcraft_dsp::offline::MAX_OFFLINE_SAMPLES);
        io::refuse_longer(s, command, &clip.name, "warp", warp.source.length.max(clip.length), limit)?;
        let algorithm = s.track(track).and_then(|track| track.elastic.as_deref());
        let (processor, minimum, maximum) = processor_limits(algorithm);
        let mut start = clip.start + left.target;
        for segment in &segments {
            let ratio = segment.target_len as f64 / segment.source_len as f64;
            let end = start + segment.target_len;
            if !(minimum..=maximum).contains(&ratio) {
                return Err(bad(command, format!("timeline samples {start}–{end} need {ratio:.3}×. {processor} supports {minimum}–{maximum}×")));
            }
            start = end;
        }
        let stretcher = algorithm.filter(|mode| *mode != "varispeed").map(|_| super::more_util::time_stretcher(algorithm));
        let gain = crate::cmd::clip_stretch_input::gain(s, clip.id);
        let sr = s.sample_rate.hz();
        let [first, second] = segments.map(|segment| segment.render(&original.buffer.channels, clip, warp.source.offset, stretcher, sr, gain));
        let channels = fixed
            .buffer
            .channels
            .iter()
            .zip(first)
            .zip(second)
            .map(|((previous, first), second)| {
                let mut out = Vec::with_capacity(clip.length as usize);
                out.extend(soundcraft_mix::render_clip_source_span(previous, clip, offset, 0..left.target));
                if left.target > 0 {
                    out.extend(soundcraft_mix::render_clip_source_span(previous, clip, offset, left.target..left.target + 1));
                    out.extend(first.into_iter().skip(1));
                } else {
                    out.extend(first);
                }
                out.extend(second);
                out.extend(soundcraft_mix::render_clip_source_span(previous, clip, offset, right.target..clip.length));
                out
            })
            .collect();
        Ok(AudioBuffer { sample_rate: sr, channels })
    }
}
