//! Explicit links between copies of a complete MIDI clip.
use crate::{Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_midi::Sequence;
use soundcraft_model::{Clip, ClipContent, ClipId, Session};
use std::collections::{BTreeMap, BTreeSet};

const PREFIX: &str = "midi.clip_link.";

fn links(session: &Session) -> BTreeMap<ClipId, u64> {
    session
        .edit
        .flags
        .range::<str, _>((std::ops::Bound::Included(PREFIX), std::ops::Bound::Unbounded))
        .map_while(|flag| flag.strip_prefix(PREFIX))
        .filter_map(|flag| {
            let (clip, group) = flag.split_once('=')?;
            Some((ClipId(clip.parse().ok()?), group.parse().ok()?))
        })
        .collect()
}

fn unlink(session: &mut Session, clip: ClipId) {
    let prefix = format!("{PREFIX}{}=", clip.0);
    session.edit.flags.retain(|flag| !flag.starts_with(&prefix));
}

fn sequence(clip: &Clip) -> Option<&Sequence> {
    match &clip.content {
        ClipContent::Midi { sequence } => Some(sequence),
        _ => None,
    }
}

/// Link explicitly chosen copies. Linking is lossless and requires identical MIDI events.
pub(crate) fn link(e: &mut Engine, params: &Value) -> Result<Value> {
    let command = "clip.link_midi";
    let clips: BTreeSet<_> = cmd::clip_ids_param(e, params).into_iter().collect();
    let session = e.session();
    let linked = match params.get("linked") {
        Some(value) => value.as_bool().ok_or_else(|| cmd::bad(command, "linked must be a boolean"))?,
        None => true,
    };
    if clips.len() < if linked { 2 } else { 1 } {
        return Err(cmd::bad(command, if linked { "select at least two MIDI clip copies" } else { "select a linked MIDI clip" }));
    }
    let mut before = None;
    for &id in &clips {
        let clip = session.find_clip(id).map(|(_, clip)| clip).ok_or_else(|| cmd::bad(command, "no such clip"))?;
        let notes = sequence(clip).ok_or_else(|| cmd::bad(command, "select MIDI clips"))?;
        if linked && before.is_some_and(|original| notes != original) {
            return Err(cmd::bad(command, "select copies with matching MIDI events"));
        }
        before = Some(notes);
    }
    let session = e.session_mut();
    let group = linked.then(|| session.alloc());
    for &id in &clips {
        unlink(session, id);
        if let Some(group) = group {
            session.edit.flags.insert(format!("{PREFIX}{}={group}", id.0));
        }
    }
    Ok(json!({"clips": clips, "group": group}))
}

#[derive(Default)]
struct Plan {
    separate: Vec<ClipId>,
    replace: Vec<(ClipId, Sequence)>,
}

impl Plan {
    fn apply(self, engine: &mut Engine) {
        if self.separate.is_empty() && self.replace.is_empty() {
            return;
        }
        let session = engine.session_mut();
        for id in self.separate {
            unlink(session, id);
        }
        if self.replace.is_empty() {
            return;
        }
        let mut replacements: BTreeMap<_, _> = self.replace.into_iter().collect();
        for clip in session.tracks.iter_mut().flat_map(|track| &mut track.playlists).flat_map(|playlist| &mut playlist.clips) {
            if let Some(sequence) = replacements.remove(&clip.id) {
                clip.content = ClipContent::Midi { sequence };
            }
        }
    }
}

struct Change<'a> {
    before: &'a Sequence,
    after: &'a Sequence,
}

fn collect_changes(before: &BTreeMap<ClipId, &Clip>, after: &BTreeMap<ClipId, &Clip>) -> Vec<ClipId> {
    before
        .iter()
        .filter_map(|(&id, clip)| {
            let old = sequence(clip)?;
            let new = sequence(after.get(&id)?)?;
            (old != new).then_some(id)
        })
        .collect()
}

fn mirrored_replacements(
    command: &str,
    membership: &BTreeMap<ClipId, u64>,
    before: &BTreeMap<ClipId, &Clip>,
    after: &BTreeMap<ClipId, &Clip>,
    edited: &[ClipId],
) -> Result<Vec<(ClipId, Sequence)>> {
    let mut changes = BTreeMap::<u64, Change<'_>>::new();
    for id in edited {
        let group = membership.get(id).copied();
        let old = before.get(id).and_then(|clip| sequence(clip));
        let new = after.get(id).and_then(|clip| sequence(clip));
        let (Some(group), Some(old), Some(new)) = (group, old, new) else { continue };
        match changes.entry(group) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(Change { before: old, after: new });
            }
            std::collections::btree_map::Entry::Occupied(entry) if entry.get().after != new || entry.get().before != old => {
                return Err(cmd::bad(command, "linked MIDI copies would receive different edits"));
            }
            _ => {}
        }
    }
    let mut replacements = Vec::new();
    for (&id, group) in membership {
        let Some(change) = changes.get(group) else { continue };
        let Some(clip) = after.get(&id) else { continue };
        if clip.edit_locked {
            return Err(cmd::bad(command, "a linked MIDI copy is edit-locked"));
        }
        if before.get(&id).and_then(|clip| sequence(clip)) != Some(change.before) {
            return Err(cmd::bad(command, "linked MIDI copies no longer have matching events"));
        }
        if sequence(clip) != Some(change.after) {
            replacements.push((id, change.after.clone()));
        }
    }
    Ok(replacements)
}

fn linked_clips<'a>(session: &'a Session, membership: &BTreeMap<ClipId, u64>) -> BTreeMap<ClipId, &'a Clip> {
    session.all_clips().filter(|clip| membership.contains_key(&clip.id)).map(|clip| (clip.id, clip)).collect()
}

/// Keep every changed copy in the command's original undo step. An independent edit while
/// mirroring is off separates the edited copy, so later mirror edits cannot overwrite it.
pub(crate) fn reconcile(e: &mut Engine, before: &Session, command: &str) -> Result<()> {
    if !(command.starts_with("midi.") || command.starts_with("event.")) {
        return Ok(());
    }
    let membership = links(before);
    if membership.is_empty() {
        return Ok(());
    }
    let after = e.session();
    let previous = linked_clips(before, &membership);
    let current = linked_clips(after, &membership);
    let edited = collect_changes(&previous, &current);
    // Tempo fitting re-encodes sample-anchored copies for their own timeline position.
    let plan = if after.edit.mirrored_midi && command != "event.tempo_map_from_triggers" {
        Plan { separate: Vec::new(), replace: mirrored_replacements(command, &membership, &previous, &current, &edited)? }
    } else {
        Plan { separate: edited, replace: Vec::new() }
    };
    plan.apply(e);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use soundcraft_model::{ChannelFormat, TrackKind};

    fn copies() -> (Engine, [ClipId; 3]) {
        let mut engine = Engine::default();
        let track = engine.session_mut().add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Linked fixture"));
        let original = engine.execute("midi.new_clip", &json!({"track":track.0,"start":0,"end":24_000})).unwrap()["clip"].clone();
        engine.execute("midi.note_add", &json!({"clip":original,"pitch":59,"start_ticks":92,"length_ticks":150,"velocity":82})).unwrap();
        engine.execute("midi.note_add", &json!({"clip":original,"pitch":67,"start_ticks":520,"length_ticks":80,"velocity":91})).unwrap();
        for at in [0, 24_000] {
            engine.execute("edit.duplicate", &json!({"track":track.0,"start":at,"end":at + 24_000})).unwrap();
        }
        let ids: Vec<_> = engine.session().track(track).unwrap().clips().iter().map(|clip| clip.id).collect();
        (engine, ids.try_into().unwrap())
    }

    #[test]
    fn linked_midi_copies_mirror_notes_until_an_edit_is_made_with_mirroring_off() {
        let (mut engine, [a, b, independent]) = copies();
        engine.execute("clip.link_midi", &json!({"clips":[a,b]})).unwrap();
        // A serialized document retains explicit links without relying on identical pitches.
        let document = serde_json::to_vec(engine.session()).unwrap();
        let mut engine = Engine::new(serde_json::from_slice(&document).unwrap());
        let read = |engine: &Engine, clip| sequence(engine.session().find_clip(clip).unwrap().1).unwrap().clone();
        let original = read(&engine, a);
        engine.execute("options.mirrored_midi", &json!({"value":true})).unwrap();
        engine.execute("midi.notes_move", &json!({"clip":a,"indices":[0],"ticks":96})).unwrap();
        let moved = read(&engine, a);
        assert_ne!(moved, original);
        assert_eq!(read(&engine, b), moved);
        assert_eq!(read(&engine, independent), original);
        assert_eq!(engine.session().find_clip(b).unwrap().1.start, 24_000);
        engine.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(read(&engine, a), original);
        assert_eq!(read(&engine, b), original);
        engine.execute("edit.redo", &json!({})).unwrap();

        engine.execute("options.mirrored_midi", &json!({"value":false})).unwrap();
        engine.execute("midi.note_delete", &json!({"clip":a,"indices":[0]})).unwrap();
        let separate = read(&engine, a);
        assert_eq!(separate.notes, [original.notes[1]]);
        assert_eq!(read(&engine, b), moved);
        assert_eq!(read(&engine, independent), original);
        engine.execute("options.mirrored_midi", &json!({"value":true})).unwrap();
        engine.execute("midi.note_add", &json!({"clip":b,"pitch":54,"start_ticks":640})).unwrap();
        assert_eq!(read(&engine, a), separate, "a later mirrored edit preserves the earlier independent edit");
    }

    #[test]
    fn a_locked_copy_prevents_half_applied_mirrored_edits() {
        let (mut engine, [a, b, _]) = copies();
        engine.execute("clip.link_midi", &json!({"clips":[a,b]})).unwrap();
        engine.execute("options.mirrored_midi", &json!({"value":true})).unwrap();
        engine.session_mut().find_clip_mut(b).unwrap().edit_locked = true;
        let before = engine.session_arc();
        assert!(engine.execute("midi.note_delete", &json!({"clip":a,"indices":[0]})).is_err());
        assert_eq!(engine.session(), before.as_ref());
    }
}
