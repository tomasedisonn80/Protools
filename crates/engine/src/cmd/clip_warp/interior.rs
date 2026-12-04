//! Move one authored anchor, rendering only the two neighboring segments.
use super::{Anchor, Segment, Warp, current_warp, ensure_unlocked, exterior_params, install_rendered, processor_limits, query, selected};
use crate::{Engine, Result, cmd::bad, io};
use craft_audio::AudioBuffer;
use serde_json::Value;
use soundcraft_model::{Clip, ClipContent, Session, TrackId};

const MOVE: &str = "clip.warp_interior";

pub(in crate::cmd) fn apply(e: &mut Engine, p: &Value) -> Result<Value> {
    let (track, clip) = selected(e, p, MOVE)?;
    ensure_unlocked(clip, MOVE)?;
    let (source, target) = exterior_params(e, p, MOVE)?;
    let s = e.session();
    let mut warp = current_warp(s, clip, MOVE)?.ok_or_else(|| bad(MOVE, "add a Warp anchor before moving it"))?;
    let index = warp.anchors.binary_search_by_key(&source, |pin| pin.source).map_err(|_| bad(MOVE, "choose an authored Warp anchor"))?;
    let old = warp.anchors[index];
    let target = target.saturating_sub(clip.start);
    if target == old.target {
        return query(e, p);
    }

    let (left, right) = {
        let mut points = warp.points();
        let invalid_pins = || bad(MOVE, "the surrounding Warp anchors are invalid");
        let left = points.by_ref().take_while(|pin| pin.source < source).last().ok_or_else(invalid_pins)?;
        let right = points.next().filter(|pin| pin.source > source).ok_or_else(invalid_pins)?;
        (left, right)
    };
    if target <= left.target || target >= right.target {
        return Err(bad(MOVE, "the destination must stay between the surrounding Warp anchors"));
    }
    let segments = [
        Segment { source_start: left.source, source_len: source - left.source, target_len: target - left.target },
        Segment { source_start: source, source_len: right.source - source, target_len: right.target - target },
    ];
    let next = clip.clone();
    let audio = render(s, track, clip, &warp, [left, right], segments)?;
    warp.anchors[index].target = target;
    install_rendered(e.session_mut(), track, next, warp, audio, MOVE)?;
    query(e, p)
}

fn render(s: &Session, track: TrackId, clip: &Clip, warp: &Warp, [left, right]: [Anchor; 2], segments: [Segment; 2]) -> Result<AudioBuffer> {
    let ClipContent::Audio { source, offset } = clip.content else { return Err(bad(MOVE, "select one audio clip")) };
    let fixed = s.pool.get(source).ok_or_else(|| bad(MOVE, "the current clip audio is unavailable"))?;
    let original = s.pool.get(warp.source.id).ok_or_else(|| bad(MOVE, "the original clip audio is unavailable"))?;
    let width = original.buffer.channels.len();
    if width == 0 || width != fixed.buffer.channels.len() {
        return Err(bad(MOVE, "the current and original clips must have matching audio channels"));
    }
    let limit = io::render_limit(width).min(soundcraft_dsp::offline::MAX_OFFLINE_SAMPLES);
    io::refuse_longer(s, MOVE, &clip.name, "warp", warp.source.length.max(clip.length), limit)?;
    let algorithm = s.track(track).and_then(|track| track.elastic.as_deref());
    let (processor, minimum, maximum) = processor_limits(algorithm);
    let mut start = clip.start + left.target;
    for segment in &segments {
        let ratio = segment.target_len as f64 / segment.source_len as f64;
        let end = start + segment.target_len;
        if !(minimum..=maximum).contains(&ratio) {
            return Err(bad(MOVE, format!("timeline samples {start}–{end} need {ratio:.3}×. {processor} supports {minimum}–{maximum}×")));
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
