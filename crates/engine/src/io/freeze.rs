use super::{AudioBuffer, Engine, EngineError, FileFormat, Result, Samples, Session, TrackId, TrackKind, add_source};
use soundcraft_model::Track;
use soundcraft_model::freeze::{self, FreezeCache};

mod auxiliary;
use auxiliary::AuxInput;

pub(crate) fn freeze_track(e: &mut Engine, id: TrackId, through: usize) -> Result<()> {
    let s = e.session();
    let Some(track) = s.track(id) else { return Ok(()) };
    let invalid = |why: &str| EngineError::BadParams("track.freeze".into(), format!("{}: {why}", track.name));
    let (end, feeds) = render_inputs(s, track, through).map_err(invalid)?;
    let projected = std::iter::once(id).chain(feeds.iter().copied()).filter_map(|id| s.track(id));
    if projected.clone().flat_map(|track| track.clips()).filter_map(|clip| clip.source()).any(|source| !s.pool.contains(source)) {
        return Err(invalid("one or more clip sources are missing"));
    }
    if projected
        .filter_map(|track| track.instrument.as_ref())
        .flat_map(soundcraft_model::drum_samples::instrument_sources)
        .any(|source| !s.pool.contains(source))
    {
        return Err(invalid("the instrument sample is missing"));
    }
    let channels = soundcraft_mix::render_track_insert_prefix_with_tail(s, id, &feeds, end, through)
        .ok_or_else(|| invalid("could not render the freeze cache within the offline limit; check the track’s plug-ins and duration"))?;
    let name = format!("{}.freeze", track.name);
    let buffer = AudioBuffer { sample_rate: s.sample_rate.hz(), channels };
    let s = e.session_mut();
    unfreeze_track(s, id);
    let source = add_source(s, &name, buffer, None, FileFormat::Wav);
    freeze::set_cache(s, id, Some(FreezeCache { source, through }));
    Ok(())
}

pub(crate) fn eligible_for_global_freeze(s: &Session, track: &Track) -> bool {
    render_inputs(s, track, soundcraft_model::INSERT_SLOTS - 1).is_ok()
}

fn render_inputs(s: &Session, track: &Track, through: usize) -> std::result::Result<(Samples, Vec<TrackId>), &'static str> {
    if !matches!(track.kind, TrackKind::Audio | TrackKind::Instrument | TrackKind::Aux) || track.inactive {
        return Err("freeze requires an active audio, instrument, or auxiliary track");
    }
    if track.channels() > soundcraft_mix::MAX_CHANNELS {
        return Err("track format exceeds the renderable channel width");
    }
    let aux = if track.kind == TrackKind::Aux {
        Some(AuxInput::of(s, track, through).ok_or("auxiliary freeze requires a routed input bus")?)
    } else {
        None
    };
    let end = aux.as_ref().map_or_else(|| track.playlist().map_or(0, |playlist| playlist.end()), |input| input.end(s));
    if end <= 0 {
        return Err(if aux.is_some() {
            "the routed input has no audio or MIDI clips to render"
        } else {
            "freeze requires clips on the active playlist"
        });
    }
    let feeds = aux.as_ref().map_or_else(Vec::new, AuxInput::tracks);
    Ok((end, feeds))
}

pub(crate) fn unfreeze_track(s: &mut Session, id: TrackId) {
    let source = s.track(id).and_then(|track| freeze::cache(s, track)).map(|cache| cache.source);
    freeze::set_cache(s, id, None);
    if let Some(source) = source
        && s.clips_using(source).next().is_none()
        && !s
            .tracks
            .iter()
            .filter_map(|track| track.instrument.as_ref())
            .flat_map(soundcraft_model::drum_samples::instrument_sources)
            .any(|id| id == source)
        && s.room_tone.is_none_or(|tone| tone.source != source)
        && !s.tracks.iter().any(|track| freeze::cache(s, track).is_some_and(|cache| cache.source == source))
    {
        s.sources.retain(|entry| entry.id != source);
        s.pool.remove(source);
        s.edit.selected_sources.retain(|id| *id != source);
    }
}

/// Find a changed dependency before a command can commit its edit or write an undo step.
pub(crate) fn invalidated(before: &Session, after: &Session) -> Option<String> {
    for original in before.tracks.iter().filter(|track| track.frozen) {
        let Some(cache) = freeze::cache(before, original) else { continue };
        let Some(updated) = after.track(original.id) else { continue };
        // Explicit unfreeze, refreeze, or track deletion each manages its own cache lifecycle.
        if freeze::cache(after, updated) != Some(cache) {
            continue;
        }
        if let Some(why) = changed_input(before, after, original, updated, cache.through) {
            return Some(format!("Unfreeze `{}` before editing {why}", original.name));
        }
        if original.kind == TrackKind::Aux {
            let previous = AuxInput::of(before, original, cache.through);
            let next = AuxInput::of(after, updated, cache.through);
            if !matches!((previous, next), (Some(a), Some(b)) if !a.changed(&b, before, after)) {
                return Some(format!("Unfreeze `{}` before editing its routed input audio", original.name));
            }
        }
    }
    None
}

fn changed_input(
    before: &Session,
    after: &Session,
    original: &soundcraft_model::Track,
    updated: &soundcraft_model::Track,
    through: usize,
) -> Option<String> {
    let id = original.id;
    if (original.kind, original.format) != (updated.kind, updated.format) || before.sample_rate != after.sample_rate {
        return Some("its cached audio format".into());
    }
    if original.clips().len() != updated.clips().len()
        || original.clips().iter().zip(updated.clips()).any(|(old, new)| !same_clip_audio(before, after, old, new))
    {
        return Some("clips on its active playlist".into());
    }
    if (original.instrument != updated.instrument)
        || original
            .instrument
            .as_ref()
            .into_iter()
            .flat_map(soundcraft_model::drum_samples::instrument_sources)
            .any(|source| !same_source(before, after, source))
        || (original.kind == TrackKind::Instrument
            && (soundcraft_mix::midi_rtp_quantize(before, id) != soundcraft_mix::midi_rtp_quantize(after, id)
                || soundcraft_mix::midi_rtp_delay_ms(before, id) != soundcraft_mix::midi_rtp_delay_ms(after, id)))
    {
        return Some("its cached instrument or MIDI playback settings".into());
    }
    if (original.mixer.trim_db, original.mixer.phase_invert) != (updated.mixer.trim_db, updated.mixer.phase_invert) {
        return Some("its input trim or polarity".into());
    }
    if original.mixer.input != updated.mixer.input || (!original.mixer.record_arm && updated.mixer.record_arm) {
        return Some("its input or recording assignment".into());
    }
    if pre_insert_console(before, original) != pre_insert_console(after, updated) {
        return Some("its pre-insert console coloration".into());
    }
    let mut tempo_dependent = original.instrument.is_some() || original.ticks_timebase || updated.ticks_timebase;
    for (slot, (old, new)) in original.mixer.inserts.iter().zip(&updated.mixer.inserts).enumerate().take(through + 1) {
        let key = |s: &Session| soundcraft_model::sidechain::insert_key(&s.edit, id, slot);
        if old != new || key(before) != key(after) || !same_insert_automation(before, after, original, updated, slot as u8) {
            return Some(format!("cached insert {} or its automation", (b'A' + slot as u8) as char));
        }
        tempo_dependent |= old.as_ref().is_some_and(|insert| insert.active && !insert.bypass);
    }
    if (tempo_dependent && before.tempo != after.tempo)
        || before.edit.delay_compensation != after.edit.delay_compensation
        || before.edit.flag(&soundcraft_model::ignore_reported_delay_flag(id)) != after.edit.flag(&soundcraft_model::ignore_reported_delay_flag(id))
    {
        return Some("tempo or delay compensation used by the cached audio".into());
    }
    None
}

fn pre_insert_console(session: &Session, track: &soundcraft_model::Track) -> Option<soundcraft_model::console::ConsoleColoration> {
    use soundcraft_model::console::{ConsoleColoration, ConsolePlacement, track_bypassed};
    let console = ConsoleColoration::of(&session.edit);
    (track.kind == TrackKind::Audio
        && ConsolePlacement::of(&session.edit, track.id) == ConsolePlacement::Pre
        && console.active()
        && !track_bypassed(&session.edit, track.id))
    .then_some(console)
}

fn same_source(before: &Session, after: &Session, source: soundcraft_model::SourceId) -> bool {
    match (before.pool.get(source), after.pool.get(source)) {
        (None, None) => true,
        (Some(old), Some(new)) => std::sync::Arc::ptr_eq(old, new) || old.buffer == new.buffer,
        _ => false,
    }
}

fn same_clip_audio(before: &Session, after: &Session, old: &soundcraft_model::Clip, new: &soundcraft_model::Clip) -> bool {
    if old.id != new.id
        || old.range() != new.range()
        || old.content != new.content
        || old.muted != new.muted
        || old.stretch != new.stretch
        || old.gain_db != new.gain_db
        || old.gain_env != new.gain_env
        || old.fade_in != new.fade_in
        || old.fade_out != new.fade_out
    {
        return false;
    }
    if let Some(source) = old.source() {
        if !same_source(before, after, source) {
            return false;
        }
        let key = format!("clip_fx.bypass.{}", old.id.0);
        let prefix = format!("clip_fx.{}.", old.id.0);
        return clip_fx_values(before, &key, &prefix).eq(clip_fx_values(after, &key, &prefix));
    }
    soundcraft_mix::midi_clip_rtp(before, old.id) == soundcraft_mix::midi_clip_rtp(after, new.id)
}

fn clip_fx_values<'a>(s: &'a Session, bypass: &str, prefix: &'a str) -> impl Iterator<Item = (&'a String, &'a f64)> {
    use std::ops::Bound::{Included, Unbounded};
    let enabled = !s.edit.flag(bypass);
    s.edit.values.range::<str, _>((Included(prefix), Unbounded)).take_while(move |(key, _)| enabled && key.starts_with(prefix))
}

fn same_insert_automation(
    before: &Session,
    after: &Session,
    original: &soundcraft_model::Track,
    updated: &soundcraft_model::Track,
    slot: u8,
) -> bool {
    use soundcraft_model::AutoParam;
    let old = original.automation.iter().filter(|lane| matches!(lane.param, AutoParam::Plugin { slot: index, .. } if index == slot));
    let new = updated.automation.iter().filter(|lane| matches!(lane.param, AutoParam::Plugin { slot: index, .. } if index == slot));
    if old.clone().next().is_none() && new.clone().next().is_none() {
        return true;
    }
    let reads =
        |s: &Session, track: &soundcraft_model::Track| track.mixer.automation_mode.reads() && !s.edit.flag(soundcraft_model::AUTOMATION_SUSPENDED);
    old.eq(new) && reads(before, original) == reads(after, updated)
}
