use crate::{Engine, Result, cmd, edit};
use serde_json::{Value, json};
use soundcraft_model::{ClipId, Session, fade_link};
use soundcraft_time::Range;

fn pair(s: &Session) -> Option<(ClipId, ClipId)> {
    let selection = s.edit.selection;
    let mut pairs = s
        .tracks
        .iter()
        .filter(|track| s.edit.selected_tracks.contains(&track.id))
        .flat_map(|track| track.clips().windows(2))
        .filter_map(|clips| fade_link::overlap(&clips[0], &clips[1]).map(|span| (&clips[0], &clips[1], span)))
        .filter(|(_, _, span)| covers(selection, *span));
    let (a, b, _) = pairs.next()?;
    (pairs.next().is_none() && !edit::locked(a) && !edit::locked(b)).then_some((a.id, b.id))
}

fn covers(selection: Range, overlap: Range) -> bool {
    if selection.is_empty() { overlap.contains(selection.start) } else { selection.start <= overlap.start && overlap.end <= selection.end }
}

pub(super) fn available(e: &Engine) -> std::result::Result<(), String> {
    pair(e.session()).map(|_| ()).ok_or_else(|| "select one unlocked crossfade in the edit range".into())
}

pub(super) fn apply(e: &mut Engine, law: Option<fade_link::Law>, command: &str) -> Result<Value> {
    let (outgoing, incoming) = pair(e.session()).ok_or_else(|| cmd::bad(command, "select one unlocked crossfade in the edit range"))?;
    let ed = &mut e.session_mut().edit;
    if let Some(law) = law {
        fade_link::link(ed, outgoing, incoming, law);
    } else {
        fade_link::unlink(ed, outgoing, false);
        fade_link::unlink(ed, incoming, true);
    }
    Ok(json!({"outgoing": outgoing, "incoming": incoming, "law": law.map(fade_link::Law::id)}))
}
