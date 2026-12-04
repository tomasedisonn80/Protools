use soundcraft_midi::Sequence;
use soundcraft_model::{Clip, ClipContent, ClipId, Session};
use soundcraft_time::{MAX_POSITION, Range, SampleRate, Samples, TempoMap};
use std::collections::BTreeSet;

pub(super) fn project(session: &mut Session, map: &TempoMap, affected: Range, preserved: &BTreeSet<ClipId>) -> (usize, u64) {
    let before = &session.tempo;
    let rate = session.sample_rate;
    let mut fixed = 0;
    let mut rounding = 0;
    let musical = |at: Samples| musical_position(before, map, rate, affected, at);
    for track in session.tracks.iter_mut().filter(|track| track.ticks_timebase) {
        for playlist in &mut track.playlists {
            let mut moved = false;
            for clip in &mut playlist.clips {
                let keep = preserved.contains(&clip.id);
                if keep || crate::edit::locked(clip) {
                    fixed += usize::from(keep);
                    rounding = rounding.max(preserve_clip(before, map, rate, clip));
                } else {
                    let end = clip.end();
                    let start = musical(clip.start);
                    // MIDI clip bounds represent musical duration. Audio clips keep the original
                    // source window and their sample length while following the musical onset.
                    if matches!(clip.content, ClipContent::Midi { .. }) {
                        clip.length = musical(end).saturating_sub(start).max(1);
                    }
                    if start != clip.start {
                        let at = start.clamp(0, MAX_POSITION.saturating_sub(clip.length).max(0));
                        moved |= at != clip.start;
                        clip.start = at;
                    }
                }
            }
            if moved {
                playlist.sort();
            }
        }
    }
    (fixed, rounding)
}

fn musical_position(before: &TempoMap, after: &TempoMap, rate: SampleRate, affected: Range, at: Samples) -> Samples {
    if !affected.contains(at) {
        return at;
    }
    let tick = before.samples_to_ticks_f(at, rate);
    let whole = tick.floor() as i64;
    let start = after.tick_to_samples(whole, rate);
    let end = after.tick_to_samples(whole.saturating_add(1), rate);
    start.saturating_add(((tick - whole as f64) * end.saturating_sub(start) as f64).round() as Samples)
}

fn preserve_clip(before: &TempoMap, after: &TempoMap, rate: SampleRate, clip: &mut Clip) -> u64 {
    let ClipContent::Midi { sequence } = &mut clip.content else { return 0 };
    let from = before.samples_to_ticks(clip.start, rate);
    let to = after.samples_to_ticks(clip.start, rate);
    let mut rounding = 0;
    let mut map = |tick: i64, minimum: i64| {
        let position = before.tick_to_samples(from.saturating_add(tick), rate);
        let unmodified = to.saturating_add(tick);
        if tick >= minimum && after.tick_to_samples(unmodified, rate) == position {
            return tick;
        }
        let assigned = after.samples_to_ticks(position, rate).max(to.saturating_add(minimum));
        rounding = rounding.max(position.abs_diff(after.tick_to_samples(assigned, rate)));
        assigned.saturating_sub(to)
    };
    preserve_events(sequence, &mut map);
    rounding
}

fn preserve_events(sequence: &mut Sequence, map: &mut impl FnMut(i64, i64) -> i64) {
    for note in &mut sequence.notes {
        let start = map(note.start, if note.start >= 0 { 0 } else { i64::MIN });
        let end = map(note.end(), start.saturating_add(1));
        note.start = start;
        note.length = end.saturating_sub(start).max(1);
    }
    for event in &mut sequence.ctrls {
        event.tick = map(event.tick, if event.tick >= 0 { 0 } else { i64::MIN });
    }
    for event in &mut sequence.sysex {
        event.tick = map(event.tick, if event.tick >= 0 { 0 } else { i64::MIN });
    }
    sequence.sort();
}
