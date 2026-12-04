//! In the lower MPE zone, expression belongs to the note sounding on a member channel.
use soundcraft_midi::{CtrlEvent, CtrlKind, Note, Sequence};

type Lanes = [Vec<Span>; 16];

struct Span {
    note: usize,
    start: i64,
    end: i64,
    previous_end: i64,
}

fn spans(notes: &[Note]) -> Lanes {
    let mut lanes: Lanes = Default::default();
    for (index, note) in notes.iter().enumerate() {
        if note.channel > 0
            && let Some(lane) = lanes.get_mut(usize::from(note.channel))
        {
            lane.push(Span { note: index, start: note.start, end: note.end(), previous_end: i64::MIN });
        }
    }
    for lane in &mut lanes {
        lane.sort_unstable_by_key(|span| span.start);
        let mut latest_end = i64::MIN;
        for span in lane {
            span.previous_end = latest_end;
            latest_end = latest_end.max(span.end);
        }
    }
    lanes
}

fn owner(lanes: &Lanes, notes: &[Note], event: &CtrlEvent) -> Option<usize> {
    if !matches!(event.kind, CtrlKind::PitchBend | CtrlKind::ChannelPressure | CtrlKind::Cc(74) | CtrlKind::PolyPressure(_)) {
        return None;
    }
    let lane = lanes.get(usize::from(event.channel))?;
    let prior = lane.partition_point(|span| span.start <= event.tick);
    let span = lane.get(prior.checked_sub(1)?)?;
    // Exclude ambiguous intervals from imported or overheard non-MPE notes sharing a channel.
    if event.tick >= span.end || event.tick < span.previous_end {
        return None;
    }
    if let CtrlKind::PolyPressure(pitch) = event.kind
        && pitch != notes[span.note].pitch
    {
        return None;
    }
    Some(span.note)
}

pub(super) enum Edit {
    Unchanged,
    Move(Note),
    Delete,
}

/// Apply edits to member-channel expression inside the original half-open note span.
pub(super) fn edit(sequence: &mut Sequence, mut note_edit: impl FnMut(usize, Note) -> Edit) {
    if sequence.ctrls.is_empty() {
        return;
    }
    let lanes = spans(&sequence.notes);
    let notes = &sequence.notes;
    sequence.ctrls.retain_mut(|event| {
        let Some(index) = owner(&lanes, notes, event) else { return true };
        let old = notes[index];
        match note_edit(index, old) {
            Edit::Unchanged => true,
            Edit::Delete => false,
            Edit::Move(note) => {
                event.tick = note.start.saturating_add(event.tick.saturating_sub(old.start));
                if matches!(event.kind, CtrlKind::PolyPressure(_)) {
                    event.kind = CtrlKind::PolyPressure(note.pitch);
                }
                true
            }
        }
    });
}
