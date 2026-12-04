use crate::{ChannelFormat, EditState, Speaker, TrackId};
use std::ops::Bound::{Included, Unbounded};

const PREFIX: &str = "mix.surround.side_contribution.";

pub fn supported(format: ChannelFormat) -> bool {
    format.speakers().contains(&Speaker::Lss) && format.speakers().contains(&Speaker::Rss)
}

pub fn read(edit: &EditState, track: TrackId) -> f32 {
    edit.values.get(&format!("{PREFIX}{track}")).copied().and_then(contribution).unwrap_or(100.0)
}

pub fn set(edit: &mut EditState, track: TrackId, percent: f32) {
    let key = format!("{PREFIX}{track}");
    if percent >= 100.0 {
        edit.values.remove(&key);
    } else {
        edit.values.insert(key, f64::from(percent));
    }
}

fn contribution(value: f64) -> Option<f32> {
    value.is_finite().then(|| value.clamp(0.0, 100.0) as f32)
}

pub fn overrides(edit: &EditState) -> impl Iterator<Item = (TrackId, f32)> + '_ {
    edit.values
        .range::<str, _>((Included(PREFIX), Unbounded))
        .map_while(|(key, &value)| Some((key.strip_prefix(PREFIX)?, value)))
        .filter_map(|(track, value)| Some((TrackId(track.parse().ok()?), contribution(value)?)))
}
