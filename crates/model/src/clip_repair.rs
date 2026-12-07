//! Non-destructive sample repairs attached to audio clips.
//!
//! A repair overrides one source sample of a clip without changing the source audio. The
//! entries live in `EditState` flags, so undo, session save and reopen carry them with the edit
//! and removing the repair restores the original sample.

use crate::{ClipId, EditState};

/// Sample frames are signed timeline counts throughout the model.
type Samples = i64;

const PREFIX: &str = "clip.repair.";

/// One replaced sample, addressed by its absolute frame in the source audio.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Repair {
    pub channel: usize,
    pub sample: Samples,
    pub value: f32,
}

fn key(clip: ClipId, repair: Repair) -> String {
    format!("{PREFIX}{}.{}:{}:{:08x}", clip.0, repair.channel, repair.sample, repair.value.to_bits())
}

fn decode(entry: &str) -> Option<Repair> {
    let mut fields = entry.split(':');
    let channel = fields.next()?.parse().ok()?;
    let sample = fields.next()?.parse().ok()?;
    let value = u32::from_str_radix(fields.next()?, 16).ok()?;
    (fields.next().is_none()).then_some(Repair { channel, sample, value: f32::from_bits(value) })
}

/// The repairs on `clip`, in the order they were made.
pub fn repairs(edit: &EditState, clip: ClipId) -> Vec<Repair> {
    let owner = clip.0.to_string();
    edit.flags
        .iter()
        .filter_map(|flag| flag.strip_prefix(PREFIX))
        .filter_map(|entry| {
            let (id, repair) = entry.split_once('.')?;
            (id == owner).then(|| decode(repair)).flatten()
        })
        .collect()
}

/// The repaired value for one source sample, if that sample has a repair.
pub fn value(edit: &EditState, clip: ClipId, channel: usize, sample: Samples) -> Option<f32> {
    repairs(edit, clip).into_iter().find(|repair| repair.channel == channel && repair.sample == sample).map(|repair| repair.value)
}

/// Add or replace one sample repair. Repairs address the source audio, so trimming or moving the
/// clip keeps the repair on the same waveform sample.
pub fn set(edit: &mut EditState, clip: ClipId, repair: Repair) {
    let prefix = format!("{PREFIX}{}.", clip.0);
    let existing: Vec<_> = edit.flags.iter().filter_map(|flag| flag.strip_prefix(&prefix).map(|value| (flag.clone(), value.to_owned()))).collect();
    for (flag, value) in existing {
        if decode(&value).is_some_and(|old| old.channel == repair.channel && old.sample == repair.sample) {
            edit.flags.remove(&flag);
        }
    }
    edit.flags.insert(key(clip, repair));
}

/// Remove every repair on `clip`, restoring the source samples.
pub fn clear(edit: &mut EditState, clip: ClipId) {
    let prefix = format!("{PREFIX}{}.", clip.0);
    edit.flags.retain(|flag| !flag.starts_with(&prefix));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repairs_round_trip_and_clear_without_touching_other_clips() {
        let mut edit = EditState::default();
        set(&mut edit, ClipId(4), Repair { channel: 1, sample: 40, value: -0.25 });
        set(&mut edit, ClipId(4), Repair { channel: 1, sample: 40, value: 0.75 });
        set(&mut edit, ClipId(4), Repair { channel: 0, sample: 41, value: 0.5 });
        set(&mut edit, ClipId(5), Repair { channel: 0, sample: 40, value: 0.1 });
        let mut found = repairs(&edit, ClipId(4));
        found.sort_by_key(|repair| (repair.channel, repair.sample));
        assert_eq!(found, vec![Repair { channel: 0, sample: 41, value: 0.5 }, Repair { channel: 1, sample: 40, value: 0.75 }]);
        assert_eq!(value(&edit, ClipId(4), 1, 40), Some(0.75));
        assert_eq!(value(&edit, ClipId(4), 0, 40), None);
        clear(&mut edit, ClipId(4));
        assert!(repairs(&edit, ClipId(4)).is_empty());
        assert_eq!(repairs(&edit, ClipId(5)).len(), 1);
    }
}
