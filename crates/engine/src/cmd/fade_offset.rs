//! Offset one side of a crossfade while holding both clips and the other curve in place.
use crate::{Engine, Result, cmd, edit};
use serde_json::{Value, json};
use soundcraft_model::{Clip, ClipId, Session, clip_gain};
use soundcraft_time::{Range, Samples};

const INCOMING: &str = "edit.offset_crossfade_in";
const OUTGOING: &str = "edit.offset_crossfade_out";

fn clip_pair(s: &Session, id: ClipId, incoming: bool) -> Option<(&Clip, &Clip)> {
    let (track, _) = s.find_clip(id)?;
    s.track(track)?.clips().windows(2).find_map(|pair| {
        let (a, b) = (&pair[0], &pair[1]);
        let target = if incoming { b } else { a };
        (target.id == id && edit::crossfade_overlap(a, b).is_some()).then_some((a, b))
    })
}

fn selected_pair(s: &Session) -> Option<(&Clip, &Clip)> {
    let range = s.edit.selection;
    let mut pairs = s
        .tracks
        .iter()
        .filter(|track| s.edit.selected_tracks.contains(&track.id))
        .flat_map(|track| track.clips().windows(2))
        .filter(|pair| edit::crossfade_overlap(&pair[0], &pair[1]).is_some_and(|span| selected(span, range)));
    let pair = pairs.next()?;
    pairs.next().is_none().then_some((&pair[0], &pair[1]))
}

fn selected(overlap: Range, range: Range) -> bool {
    if range.is_empty() { overlap.contains(range.start) } else { range.start <= overlap.start && overlap.end <= range.end }
}

pub(super) fn available(e: &Engine) -> std::result::Result<(), String> {
    selected_pair(e.session()).map(|_| ()).ok_or_else(|| "select one existing crossfade in the edit range".into())
}

pub fn offset(e: &Engine, incoming: bool) -> Option<Samples> {
    let (a, b) = selected_pair(e.session())?;
    Some(clip_gain::fade_offset(&e.session().edit, if incoming { b } else { a }, incoming))
}

pub(super) fn apply(e: &mut Engine, p: &Value, incoming: bool) -> Result<Value> {
    let command = if incoming { INCOMING } else { OUTGOING };
    let s = e.session();
    let pair = if p.get("clip").is_some() { clip_pair(s, cmd::clip_id(p, command)?, incoming) } else { selected_pair(s) };
    let (a, b) = pair.ok_or_else(|| cmd::bad(command, "select one existing crossfade or specify its contributing clip"))?;
    let overlap = edit::crossfade_overlap(a, b).ok_or_else(|| cmd::bad(command, "the two clips have no active crossfade"))?;
    let target = if incoming { b } else { a };
    let fade = if incoming { target.fade_in } else { target.fade_out };
    if edit::locked(target) {
        return Err(cmd::bad(command, "unlock the clip before offsetting its fade curve"));
    }
    let max = overlap.len().min(fade.len).saturating_sub(1);
    let offset = p
        .get("offset")
        .and_then(Value::as_f64)
        .filter(|samples| samples.is_finite() && samples.fract() == 0.0 && (0.0..=max as f64).contains(samples))
        .ok_or_else(|| cmd::bad(command, format!("enter a curve offset between 0 and {max} samples")))? as Samples;
    let id = target.id;
    let ed = &mut e.session_mut().edit;
    clip_gain::set_fade_offset(ed, id, incoming, offset);
    soundcraft_model::fade_link::make_driver(ed, id, incoming);
    Ok(json!({"clip": id, "offset": offset, "start": overlap.start, "end": overlap.end}))
}
