use super::{Range, Result, Samples, Session, TrackId, bad};
use serde_json::Value;

pub(super) fn padding(params: &Value, session: &Session) -> Result<Samples> {
    let Some(value) = params.get("pre_hit_ms") else { return Ok(0) };
    let milliseconds = value
        .as_f64()
        .filter(|time| (0.0..=1_000.0).contains(time))
        .ok_or_else(|| bad("event.beat_detective", "pre_hit_ms must be between 0 and 1000 milliseconds"))?;
    Ok(session.sample_rate.samples(milliseconds / 1000.0))
}

pub(super) fn separate(session: &mut Session, tracks: &[TrackId], range: Range, hits: &[Samples], padding: Samples) -> usize {
    let mut previous: Option<Samples> = None;
    let cuts: Vec<_> = hits
        .iter()
        .map(|&hit| {
            // Keep the preceding hit in its own segment if two attacks are closer than the pad.
            let earliest = previous.map_or(range.start, |last| last.saturating_add(1));
            previous = Some(hit);
            (hit.saturating_sub(padding).max(earliest).min(hit), hit)
        })
        .collect();
    let mut count = 0;
    for &track in tracks {
        for &(cut, hit) in &cuts {
            count += separate_and_anchor(session, track, cut, hit);
        }
    }
    count
}

fn separate_and_anchor(session: &mut Session, track: TrackId, cut: Samples, hit: Samples) -> usize {
    if hit <= cut {
        return crate::edit::separate_at(session, track, cut);
    }
    let Some(lane) = session.track(track) else { return 0 };
    let existing: Vec<_> = lane.clips().iter().filter(|clip| clip.start == cut).map(|clip| clip.id).collect();
    let count = crate::edit::separate_at(session, track, cut);
    if count > 0
        && let Some(playlist) = session.track_mut(track).and_then(soundcraft_model::Track::playlist_mut)
    {
        for clip in playlist.clips.iter_mut().filter(|clip| clip.start == cut && clip.end() > hit && !existing.contains(&clip.id)) {
            clip.sync_point = hit - cut;
        }
    }
    count
}
