use super::{AudioBuffer, Engine, EngineError, FileFormat, Result, Session, TrackId, TrackKind, add_source};
use soundcraft_model::freeze::{self, FreezeCache};

pub(crate) fn freeze_track(e: &mut Engine, id: TrackId, through: usize) -> Result<()> {
    let s = e.session();
    let Some(track) = s.track(id) else { return Ok(()) };
    let invalid = |why: &str| EngineError::BadParams("track.freeze".into(), format!("{}: {why}", track.name));
    if !matches!(track.kind, TrackKind::Audio | TrackKind::Instrument) || track.inactive {
        return Err(invalid("freeze requires an active audio or instrument track"));
    }
    if track.channels() > soundcraft_mix::MAX_CHANNELS {
        return Err(invalid("track format exceeds the renderable channel width"));
    }
    let end = track.playlist().map_or(0, |playlist| playlist.end());
    if end <= 0 {
        return Err(invalid("freeze requires clips on the active playlist"));
    }
    if track.clips().iter().filter_map(|clip| clip.source()).any(|source| !s.pool.contains(source)) {
        return Err(invalid("one or more clip sources are missing"));
    }
    if track.instrument.as_ref().and_then(|instrument| instrument.sample).is_some_and(|source| !s.pool.contains(source)) {
        return Err(invalid("the instrument sample is missing"));
    }
    let channels = soundcraft_mix::render_freeze_audio(s, id, end, through)
        .ok_or_else(|| invalid("could not render the freeze cache within the offline limit; check the track’s plug-ins and duration"))?;
    let name = format!("{}.freeze", track.name);
    let buffer = AudioBuffer { sample_rate: s.sample_rate.hz(), channels };
    let s = e.session_mut();
    unfreeze_track(s, id);
    let source = add_source(s, &name, buffer, None, FileFormat::Wav);
    freeze::set_cache(s, id, Some(FreezeCache { source, through }));
    Ok(())
}

pub(crate) fn unfreeze_track(s: &mut Session, id: TrackId) {
    let source = s.track(id).and_then(|track| freeze::cache(s, track)).map(|cache| cache.source);
    freeze::set_cache(s, id, None);
    if let Some(source) = source
        && s.clips_using(source).next().is_none()
        && !s.tracks.iter().any(|track| track.instrument.as_ref().and_then(|instrument| instrument.sample) == Some(source))
        && !s.room_tone.is_some_and(|tone| tone.source == source)
        && !s.tracks.iter().any(|track| freeze::cache(s, track).is_some_and(|cache| cache.source == source))
    {
        s.sources.retain(|entry| entry.id != source);
        s.pool.remove(source);
        s.edit.selected_sources.retain(|id| *id != source);
    }
}
