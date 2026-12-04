//! Saved bindings between the conductor map's musical ticks and exact session samples.

use crate::Session;
use crate::soundcraft_time::{MAX_POSITION, Samples};

const PREFIX: &str = "event.beat_anchor.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BeatAnchor {
    pub tick: i64,
    pub sample: Samples,
}

pub trait BeatAnchors {
    fn beat_anchors(&self) -> Vec<BeatAnchor>;
    fn has_beat_anchors(&self) -> bool;
    fn store_beat_anchor(&mut self, anchor: BeatAnchor);
    fn remove_beat_anchor(&mut self, tick: i64) -> bool;
}

impl BeatAnchors for Session {
    fn beat_anchors(&self) -> Vec<BeatAnchor> {
        let mut anchors: Vec<_> = self
            .edit
            .values
            .range(PREFIX.to_owned()..)
            .take_while(|(key, _)| key.starts_with(PREFIX))
            .filter_map(|(key, &sample)| {
                let tick = key.strip_prefix(PREFIX)?.parse().ok()?;
                if (0..=MAX_POSITION).contains(&tick) && sample.fract() == 0.0 && (0.0..=MAX_POSITION as f64).contains(&sample) {
                    Some(BeatAnchor { tick, sample: sample as Samples })
                } else {
                    None
                }
            })
            .collect();
        anchors.sort_unstable_by_key(|anchor| anchor.tick);
        anchors
    }

    fn has_beat_anchors(&self) -> bool {
        self.edit
            .values
            .range::<str, _>((std::ops::Bound::Included(PREFIX), std::ops::Bound::Unbounded))
            .next()
            .is_some_and(|(key, _)| key.starts_with(PREFIX))
    }

    fn store_beat_anchor(&mut self, anchor: BeatAnchor) {
        self.edit.values.insert(format!("{PREFIX}{}", anchor.tick), anchor.sample as f64);
    }

    fn remove_beat_anchor(&mut self, tick: i64) -> bool {
        self.edit.values.remove(&format!("{PREFIX}{tick}")).is_some()
    }
}
