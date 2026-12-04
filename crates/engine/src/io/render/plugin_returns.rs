use super::{CommitAutomation, CommitLayout, CommitOptions, Engine, EngineError, Range, Result, TrackId, commit_channel_format, commit_render};
use soundcraft_model::{AutoParam, Clip, Route, Track, TrackKind, console, plugin_aux};
use std::collections::HashSet;

fn sender(track: &Track, slot: Option<usize>) -> Option<&soundcraft_model::Insert> {
    slot.map_or(track.instrument.as_ref(), |slot| track.mixer.inserts.get(slot).and_then(Option::as_ref))
}

pub(crate) fn commit_with_plugin_returns(e: &mut Engine, selected: &[TrackId], options: CommitOptions) -> Result<Option<Vec<(TrackId, TrackId)>>> {
    let s = e.session();
    let producers: HashSet<_> = plugin_aux::routes(&s.edit)
        .filter(|route| {
            selected.contains(&route.track)
                && route.slot.is_none_or(|slot| options.through.is_none_or(|last| slot <= last))
                && s.track(route.track).is_some_and(|track| {
                    !track.inactive
                        && sender(track, route.slot).is_some_and(|insert| insert.active && !insert.bypass && insert.plugin == route.plugin)
                })
                && s.bus(route.bus).is_some()
        })
        .map(|route| route.bus)
        .collect();
    let receivers: HashSet<_> = s
        .tracks
        .iter()
        .filter(|track| {
            matches!(track.kind, TrackKind::Audio | TrackKind::Aux)
                && !track.inactive
                && !s.edit.flag(&soundcraft_model::inactive_input_flag(track.id))
                && matches!(track.mixer.input, Route::Bus(bus) if producers.contains(&bus))
        })
        .map(|track| track.id)
        .collect();
    if receivers.is_empty() {
        return Ok(None);
    }

    // All stems share edit start and end. Render before changing any source's active state.
    let mut targets: Vec<_> = selected
        .iter()
        .copied()
        .filter(|id| s.track(*id).is_some_and(|track| track.kind.is_audio_path() && track.kind != TrackKind::Master))
        .collect();
    targets.extend(s.tracks.iter().filter(|track| receivers.contains(&track.id) && !selected.contains(&track.id)).map(|track| track.id));
    if options.grouped {
        targets.sort_by_key(|id| s.track_index(*id));
    }
    let range = options
        .selection
        .or_else(|| {
            let end = selected.iter().filter_map(|id| s.track(*id)).flat_map(Track::clips).map(Clip::end).max()?;
            (end > 0).then_some(())?;
            Some(Range::new(0, end.checked_add(s.sample_rate.samples(2.0))?))
        })
        .ok_or_else(|| EngineError::Io("Select audio or a timeline range to commit with the plug-in returns".into()))?;

    let mut snapshot = s.clone();
    for track in &mut snapshot.tracks {
        track.inactive = !targets.contains(&track.id);
        track.mixer.solo = false;
        track.mixer.sends.fill(None);
        track.mixer.output = Route::None;
    }
    let bake = options.mix_automation == CommitAutomation::Bake;
    let mut stems = Vec::with_capacity(targets.len());
    let mut policies = Vec::with_capacity(targets.len());
    for &id in &targets {
        let Some(original) = s.track(id) else { continue };
        let receiving = receivers.contains(&id);
        let policy = if receiving { CommitOptions { through: None, layout: CommitLayout::Consolidated, ..options } } else { options };
        let editable = policy.through.is_some() || policy.mix_automation == CommitAutomation::Editable;
        let format = commit_channel_format(s, original, editable, bake, policy.through);
        let bus = bake.then(|| snapshot.add_bus("Committed plugin stem", format));
        soundcraft_model::freeze::set_cache(&mut snapshot, id, None);
        soundcraft_model::set_manual_delay(&mut snapshot.edit, id, 0, true);
        if !bake && console::post_insert_tracks(&snapshot.edit).any(|track| track == id) {
            console::set_track_bypass(&mut snapshot.edit, id, true);
        }
        let Some(track) = snapshot.track_mut(id) else { continue };
        if receiving {
            // Offline recording inputs are routed through the same graph as an aux return.
            track.kind = TrackKind::Aux;
        }
        if let Some(through) = policy.through {
            track.mixer.inserts.iter_mut().skip(through + 1).for_each(|insert| *insert = None);
        }
        if let Some(bus) = bus {
            track.mixer.output = Route::Bus(bus);
        }
        if !bake {
            track.mixer.volume_db = 0.0;
            track.mixer.mute = false;
            track.mixer.vca = None;
            track.automation.retain(|lane| matches!(lane.param, AutoParam::Plugin { .. }));
        }
        stems.push((id, bus, format.channels()));
        policies.push(policy);
    }
    let audio = soundcraft_mix::render_aligned_commit_stems(&snapshot, &stems, range)
        .ok_or_else(|| EngineError::Io("Could not render aligned plug-in returns within the offline limit".into()))?;
    let mut committed = Vec::new();
    for (((source, _, _), policy), audio) in stems.into_iter().zip(policies).zip(audio) {
        if let Some(created) = commit_render(e, source, policy, Some((range, audio)), None)? {
            committed.push((source, created));
        }
    }
    Ok(Some(committed))
}
