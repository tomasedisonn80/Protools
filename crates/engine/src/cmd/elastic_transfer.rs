//! Prepare an audio clip for its destination Elastic mode before changing its placement.

use super::{bad, clip, clip_stretch_input, clip_warp, more_util, track::elastic::keep_timing};
use crate::{Result, edit};
use soundcraft_model::{Clip, ClipContent, ClipId, Session, TrackId, elastic_playback};
use soundcraft_time::to_samples;

const MOVE: &str = "edit.move_clips";

pub(super) fn prepare(s: &mut Session, ids: &[ClipId], destinations: &[(TrackId, TrackId)]) -> Result<()> {
    if destinations.is_empty() {
        return Ok(());
    }
    for id in ids {
        let Some((from, current)) = s.find_clip(*id).filter(|(_, clip)| !edit::locked(clip) && edit::clip_needs_elastic_resolution(s, clip)) else {
            continue;
        };
        let to = edit::lands(destinations, from);
        let live_from = elastic_playback::realtime(s, from);
        let live_to = elastic_playback::realtime(s, to);
        if from == to || (mode(s, from) == mode(s, to) && live_from == live_to) {
            continue;
        }
        let mut next = current.clone();
        match mode(s, to).map(str::to_owned).as_deref() {
            Some("polyphonic") if live_to => clip_warp::live::prepare_existing(s, &mut next, MOVE)?,
            Some("polyphonic") if live_from && elastic_playback::PlaybackPlan::for_clip(s, &next).is_some() => {
                clip_warp::live::print(s, &mut next, MOVE)?;
            }
            None => keep_timing(s, &mut next, MOVE)?,
            Some(algorithm) if clip_warp::has_anchors(s, next.id) => clip_warp::reprocess(s, &mut next, algorithm, MOVE)?,
            Some("varispeed") => {
                if elastic_playback::PlaybackPlan::for_clip(s, &next).is_some() {
                    clip_warp::live::print(s, &mut next, MOVE)?;
                }
                to_varispeed(s, from, &mut next)?;
            }
            Some(_) => to_pitch_preserving(s, to, &mut next)?,
        }
        clip_warp::replace(s, from, next);
    }
    Ok(())
}

fn mode(s: &Session, track: TrackId) -> Option<&str> {
    s.track(track).and_then(|track| track.elastic.as_deref()).filter(|name| *name != "none")
}

/// The source extent actually heard by a live clip, or its saved pre-render source extent.
fn original(s: &Session, current: &Clip) -> Result<Clip> {
    let mut base = current.clone();
    if let Some((source, offset, length)) = clip::legacy_warp_original(s, current.id) {
        base.content = ClipContent::Audio { source, offset };
        base.length = length.max(1);
    } else if s.edit.values.contains_key(&edit::elastic_key(current.id, "src")) {
        return Err(bad(MOVE, format!("original audio for `{}` is unavailable", current.name)));
    } else {
        base.length = to_samples(current.length as f64 / current.stretch).max(1);
    }
    base.stretch = 1.0;
    Ok(base)
}

fn to_pitch_preserving(s: &mut Session, destination: TrackId, current: &mut Clip) -> Result<()> {
    let source = original(s, current)?;
    let ClipContent::Audio { source: input, offset } = source.content else { return Ok(()) };
    let input_gain = clip_stretch_input::gain(s, current.id);
    let rendered = more_util::render_stretched_on_track(s, destination, MOVE, &source, current.length, input_gain)?
        .ok_or_else(|| bad(MOVE, format!("original audio for `{}` is unavailable", current.name)))?;
    clip_warp::forget(s, current.id);
    clip::remember_warp_original(s, current.id, input, offset, source.length);
    s.edit.values.insert(edit::elastic_key(current.id, "ratio"), current.length as f64 / source.length as f64);
    s.edit.values.remove(&edit::elastic_key(current.id, "input_varispeed"));
    current.content = ClipContent::Audio { source: rendered, offset: 0 };
    current.stretch = 1.0;
    Ok(())
}

fn to_varispeed(s: &mut Session, from: TrackId, current: &mut Clip) -> Result<()> {
    // Moving a live varispeed edit onto its explicit mode needs only a placement change.
    if current.stretch != 1.0 {
        return Ok(());
    }
    let saved = original(s, current)?;
    if saved.source() == current.source() {
        return Ok(());
    }
    let ratio = current.length as f64 / saved.length as f64;
    if !(0.05..=20.0).contains(&ratio) {
        return Err(bad(MOVE, "the clip timing is outside the Varispeed processor's supported range"));
    }
    clip_warp::forget(s, current.id);
    if clip_stretch_input::elastic_input_db(s, current.id) != 0.0 {
        // The same attenuation and resampling used for a directly authored Varispeed clip.
        clip_stretch_input::render_varispeed(s, from, current.clone(), ratio, MOVE)?;
        if let Some((_, rendered)) = s.find_clip(current.id) {
            *current = rendered.clone();
        }
    } else {
        clip::clear_legacy_warp(s, current.id);
        s.edit.values.insert(format!("clip.len0.{}", current.id.0), saved.length as f64);
        current.content = saved.content;
        current.stretch = ratio;
    }
    Ok(())
}
