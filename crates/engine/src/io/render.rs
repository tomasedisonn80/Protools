use super::import::add_source;
#[cfg(test)]
use super::midi::{MAX_MIDI_METERS, MAX_MIDI_TEMPOS, MAX_MIDI_TRACKS, import_midi_bytes};
use super::{AudioBuffer, ChannelFormat, Clip, ClipContent, Engine, EngineError, FileFormat, Range, Result, Samples, Session, TrackId, TrackKind};

/// Consolidate `r` on a track into one new clip backed by a rendered source. The clip covers the
/// whole range, silence included; a range too long to render is refused rather than shortened.
pub fn consolidate(e: &mut Engine, cmd: &str, t: TrackId, r: Range) -> Result<bool> {
    let s = e.session();
    let Some(tr) = s.track(t).filter(|tr| tr.kind.has_playlist() && !tr.kind.is_midi()) else { return Ok(false) };
    let start = r.start.max(0);
    let len = r.end.saturating_sub(start);
    if len <= 0 {
        return Ok(false);
    }
    let max = soundcraft_mix::MAX_RENDER_SAMPLES / tr.channels().max(1);
    if usize::try_from(len).map_or(true, |n| n > max) {
        let secs = max as f64 / s.sample_rate.as_f64();
        return Err(crate::cmd::bad(cmd, format!("selection is too long to consolidate on `{}` (at most {secs:.0} s)", tr.name)));
    }
    let r = Range::new(start, start + len);
    let audio = soundcraft_mix::render_clips(s, t, r);
    if audio.iter().any(|ch| ch.len() as i64 != len) {
        return Err(EngineError::Internal(cmd.to_string(), "consolidate rendered the wrong length".into()));
    }
    let name = format!("{}_consolidated", tr.name);
    let buf = AudioBuffer { sample_rate: s.sample_rate.hz(), channels: audio };
    let s = e.session_mut();
    let src = add_source(s, &name, buf, None, FileFormat::Wav);
    crate::edit::clear_range(s, t, r, false);
    let cid = s.new_clip_id();
    crate::edit::place_clip(s, t, Clip::audio(cid, name, src, 0, r.start, r.len()));
    Ok(true)
}

/// The most frames of `channels`-channel audio one offline render holds.
pub fn render_limit(channels: usize) -> usize {
    soundcraft_mix::MAX_RENDER_SAMPLES / channels.max(1)
}

/// Refuses `len` frames of `name` past `max`, where a render would cut the audio short.
pub fn refuse_longer(s: &Session, cmd: &str, name: &str, verb: &str, len: Samples, max: usize) -> Result<()> {
    if len <= Samples::try_from(max).unwrap_or(Samples::MAX) {
        return Ok(());
    }
    let secs = max as f64 / s.sample_rate.as_f64();
    Err(crate::cmd::bad(cmd, format!("`{name}` is too long to {verb} (at most {secs:.0} s)")))
}

/// Render clip gain into a new source and reset the clip's gain.
pub fn render_clip_gain(e: &mut Engine, cmd: &str, id: soundcraft_model::ClipId) -> Result<bool> {
    let s = e.session();
    let Some((t, c)) = s.find_clip(id).map(|(t, c)| (t, c.clone())) else { return Ok(false) };
    if !c.is_audio() {
        return Ok(false);
    }
    let bypassed = soundcraft_model::clip_gain::bypassed(&s.edit, id);
    if bypassed && cmd == "clip.gain_render" {
        return Err(crate::cmd::bad(cmd, "restore the clip gain before rendering it"));
    }
    refuse_longer(s, cmd, &c.name, "render", c.length, render_limit(s.track(t).map_or(1, |x| x.channels())))?;
    let mut c2 = c.clone();
    c2.fade_in = Default::default();
    c2.fade_out = Default::default();
    let mut tmp = s.clone();
    if let Some(pl) = tmp.track_mut(t).and_then(|x| x.playlist_mut()) {
        pl.clips = vec![c2];
    }
    let audio = soundcraft_mix::render_clips(&tmp, t, c.range());
    let buf = AudioBuffer { sample_rate: s.sample_rate.hz(), channels: audio };
    let s = e.session_mut();
    let src = add_source(s, &format!("{}_gain", c.name), buf, None, FileFormat::Wav);
    if let Some(cl) = s.find_clip_mut(id) {
        cl.content = ClipContent::Audio { source: src, offset: 0 };
        if !bypassed {
            cl.gain_db = 0.0;
            cl.gain_env.clear();
        }
        // The new source is the clip as it already sounds, stretch included.
        // Keeping the old ratio would play that audio through the stretch again.
        cl.stretch = 1.0;
    }
    Ok(true)
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum CommitLayout {
    #[default]
    Consolidated,
    Separate,
    MergeTails,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum CommitSourceAction {
    Keep,
    Inactive,
    #[default]
    HideInactive,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum CommitAutomation {
    #[default]
    Legacy,
    Editable,
    Bake,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct CommitOptions {
    pub layout: CommitLayout,
    pub selection: Option<Range>,
    pub through: Option<usize>,
    pub source_action: CommitSourceAction,
    pub grouped: bool,
    pub mix_automation: CommitAutomation,
    pub copy_sends: Option<bool>,
    pub copy_groups: bool,
    pub precision: Option<super::CommitPrecision>,
}

const COMMIT_TAIL_FLOOR: f32 = 0.000_031_623; // -90 dBFS

/// Commit a track's inserts into a new audio track (Track › Commit).
pub fn commit_track(e: &mut Engine, t: TrackId) -> Result<Option<TrackId>> {
    commit_render(e, t, CommitOptions::default(), None, None)
}

fn commit_channel_format(s: &Session, track: &soundcraft_model::Track, editable: bool, bake: bool, through: Option<usize>) -> ChannelFormat {
    let width = soundcraft_mix::insert_processing_width(track, soundcraft_mix::master_path_width(s, track), through.unwrap_or(usize::MAX));
    let widened = (editable && track.kind == TrackKind::Instrument) || (width == 2 && (track.kind == TrackKind::Audio || editable));
    let native = if track.channels() == 1 && widened { ChannelFormat::Stereo } else { track.format };
    if !bake {
        return native;
    }
    let layout = match track.mixer.output {
        soundcraft_model::Route::Main => s.main_format(),
        soundcraft_model::Route::Bus(bus) => s.bus(bus).map_or(native, |bus| bus.format),
        _ => native,
    };
    if layout == ChannelFormat::Mono { ChannelFormat::Stereo } else { layout }
}

mod plugin_returns;
pub(crate) use plugin_returns::commit_with_plugin_returns;

struct BakedDestination {
    format: ChannelFormat,
    routes: Vec<soundcraft_model::Route>,
}

fn baked_destinations(s: &Session, track: TrackId, options: CommitOptions) -> Vec<BakedDestination> {
    use soundcraft_model::{Route, output_fanout};
    let Some(track) = s.track(track).filter(|track| output_fanout::supports(track)) else { return Vec::new() };
    if options.mix_automation != CommitAutomation::Bake {
        return Vec::new();
    }
    let routes: Vec<_> = output_fanout::routes(s, track).collect();
    if routes.len() < 2 {
        return Vec::new();
    }
    let mut destinations: Vec<BakedDestination> = Vec::new();
    for route in routes {
        let format = match &route {
            Route::Main => s.main_format(),
            Route::Bus(id) => match s.bus(*id) {
                Some(bus) => bus.format,
                None => continue,
            },
            _ => continue,
        };
        if let Some(destination) = destinations.iter_mut().find(|destination| destination.format.channels() == format.channels()) {
            destination.routes.push(route);
        } else {
            destinations.push(BakedDestination { format, routes: vec![route] });
        }
    }
    destinations
}

pub(crate) fn commit_track_with_options(e: &mut Engine, t: TrackId, options: CommitOptions) -> Result<Vec<TrackId>> {
    let destinations = baked_destinations(e.session(), t, options);
    if destinations.is_empty() {
        return Ok(commit_render(e, t, options, None, None)?.into_iter().collect());
    }
    let mut results = Vec::new();
    for (index, destination) in destinations.iter().enumerate() {
        // An authored send belongs to the source strip. Copy it once even when its direct outputs split.
        let copy_sends = if index == 0 { options.copy_sends } else { Some(false) };
        let policy = CommitOptions { source_action: CommitSourceAction::Keep, grouped: true, copy_sends, ..options };
        if let Some(id) = commit_render(e, t, policy, None, Some(destination))? {
            results.push(id);
        }
    }
    if !results.is_empty() {
        let s = e.session_mut();
        apply_commit_source_action(s, t, options.source_action);
        if !options.grouped
            && let Some(anchor) = s.track_index(t)
        {
            s.tracks[anchor + 1..].rotate_right(results.len());
        }
    }
    Ok(results)
}

fn commit_render(
    e: &mut Engine,
    t: TrackId,
    CommitOptions { layout, selection, through, source_action, grouped, mix_automation, copy_sends, copy_groups, precision }: CommitOptions,
    prepared: Option<(Range, Vec<Vec<f32>>)>,
    destination: Option<&BakedDestination>,
) -> Result<Option<TrackId>> {
    let s = e.session();
    let Some(tr) = s.track(t).filter(|track| track.kind.is_audio_path() && track.kind != TrackKind::Master) else {
        return Ok(None);
    };
    let end = tr.clips().iter().map(Clip::end).max().unwrap_or(0);
    if prepared.is_none() && (tr.clips().is_empty() || (selection.is_none() && end <= 0)) {
        return Ok(None);
    }
    let editable = through.is_some() || mix_automation == CommitAutomation::Editable;
    let fmt =
        destination.map_or_else(|| commit_channel_format(s, tr, editable, mix_automation == CommitAutomation::Bake, through), |path| path.format);
    let direct_routes: Vec<_> = soundcraft_model::output_fanout::routes(s, tr).collect();
    if fmt.channels() > soundcraft_mix::MAX_CHANNELS {
        return Err(EngineError::BadParams(
            "track.commit".into(),
            format!("track commit supports at most {} channels; cannot render {}", soundcraft_mix::MAX_CHANNELS, fmt.label()),
        ));
    }
    let too_long = || EngineError::BadParams("track.commit".into(), format!("`{}` is too long to commit within the offline render limit", tr.name));
    let minimum_tail = s.sample_rate.samples(2.0);
    let name = destination.map_or_else(|| format!("{}.cm", tr.name), |path| format!("{}.cm ({})", tr.name, path.format.label()));
    let mut regions = if layout == CommitLayout::Consolidated { Vec::new() } else { source_regions(tr.clips(), selection) };
    if prepared.is_none() && layout == CommitLayout::MergeTails {
        let prefix = through.map(|through| {
            let mut probe = s.clone();
            soundcraft_model::freeze::set_cache(&mut probe, t, None);
            if let Some(track) = probe.track_mut(t) {
                for insert in track.mixer.inserts.iter_mut().skip(through + 1) {
                    *insert = None;
                }
            }
            probe
        });
        regions = merge_bridged_regions(prefix.as_ref().unwrap_or(s), t, regions, minimum_tail as usize).ok_or_else(too_long)?;
    }
    let (range, mut audio) = if let Some(rendered) = prepared {
        rendered
    } else if let Some(through) = through {
        let render_error = || {
            EngineError::BadParams(
                "track.commit".into(),
                format!("Could not render `{}` through insert {}; check the insert and offline render limit", tr.name, through + 1),
            )
        };
        if let Some(range) = selection {
            let audio = soundcraft_mix::render_track_insert_prefix(s, t, range, through).ok_or_else(render_error)?;
            (range, audio)
        } else {
            let end = regions.last().map_or(end, |(region, _)| region.end.max(end));
            let audio = soundcraft_mix::render_track_insert_prefix_with_tail(s, t, &[], end, through).ok_or_else(render_error)?;
            (Range::new(0, audio.first().map_or(0, Vec::len) as Samples), audio)
        }
    } else if mix_automation != CommitAutomation::Legacy {
        let assess_tail = selection.is_none() && layout == CommitLayout::MergeTails;
        let range = match selection {
            Some(range) => range,
            None if assess_tail => Range::new(0, regions.last().map_or(end, |(region, _)| region.end.max(end))),
            None => Range::new(0, end.checked_add(minimum_tail).ok_or_else(too_long)?),
        };
        let output = (mix_automation == CommitAutomation::Bake).then_some(fmt);
        let audio =
            soundcraft_mix::render_track_commit_controls(s, t, range, output, assess_tail.then_some(minimum_tail as usize)).ok_or_else(|| {
                EngineError::BadParams(
                    "track.commit".into(),
                    format!("Could not render `{}` within the offline limit; check its active inserts", tr.name),
                )
            })?;
        let range = if assess_tail { Range::new(0, audio.first().map_or(0, Vec::len) as Samples) } else { range };
        (range, audio)
    } else if let Some(range) = selection {
        let audio = soundcraft_mix::render_track_selection(s, t, range).ok_or_else(too_long)?;
        (range, audio)
    } else if layout == CommitLayout::MergeTails {
        let end = regions.last().map_or(end, |(region, _)| region.end.max(end));
        let audio = soundcraft_mix::render_track_pre_fader_with_tail(s, t, Range::new(0, end), minimum_tail as usize).ok_or_else(too_long)?;
        let frames = audio.first().map_or(0, Vec::len);
        (Range::new(0, frames as Samples), audio)
    } else {
        let end = end.checked_add(minimum_tail).ok_or_else(too_long)?;
        let frames = usize::try_from(end).map_err(|_| too_long())?;
        if frames > render_limit(fmt.channels().max(2)) {
            return Err(too_long());
        }
        let range = Range::new(0, end);
        (range, soundcraft_mix::render_track_pre_fader(s, t, range))
    };
    validate_commit_audio(&audio, fmt, range)?;
    if let Some(precision) = precision {
        precision.apply(&mut audio);
    }
    let regions = if layout == CommitLayout::Consolidated {
        vec![(range, name.clone())]
    } else {
        let inside = regions.into_iter().filter_map(|(part, name)| part.intersect(&range).map(|part| (part, name))).collect();
        committed_regions(inside, &audio, range, &name)
    };
    let mut mixer = tr.mixer.clone();
    let mut automation = Vec::new();
    if editable {
        let through = through.unwrap_or(soundcraft_model::INSERT_SLOTS - 1);
        mixer.inserts[..=through].fill(None);
        mixer.trim_db = 0.0;
        mixer.phase_invert = false;
        mixer.record_arm = false;
        mixer.input_monitor = false;
        automation.extend(
            tr.automation
                .iter()
                .filter(|lane| !matches!(lane.param, soundcraft_model::AutoParam::Plugin { slot, .. } if usize::from(slot) <= through))
                .cloned(),
        );
    }
    if copy_sends == Some(false) {
        mixer.sends.fill(None);
        automation.retain(|lane| !is_send_automation(&lane.param));
    } else if copy_sends == Some(true) && !editable {
        automation.extend(tr.automation.iter().filter(|lane| is_send_automation(&lane.param)).cloned());
    }
    let source_kind = tr.kind;
    let ticks_timebase = tr.ticks_timebase;
    let buf = AudioBuffer { sample_rate: s.sample_rate.hz(), channels: audio };
    let s = e.session_mut();
    let src = add_source(s, &name, buf, None, FileFormat::Wav);
    if let Some(precision) = precision {
        precision.set(s, src);
    }
    let nt = s.add_track(TrackKind::Audio, fmt, Some(&name));
    if !grouped && let (Some(idx), Some(new_idx)) = (s.track_index(t), s.track_index(nt)) {
        let tr = s.tracks.remove(new_idx);
        s.tracks.insert((idx + 1).min(s.tracks.len()), tr);
    }
    let clips = regions
        .into_iter()
        .map(|(region, name)| Clip::audio(s.new_clip_id(), name, src, region.start - range.start, region.start, region.len()))
        .collect();
    if editable || mix_automation == CommitAutomation::Bake {
        carry_unrendered_routing(s, t, nt, source_kind, mix_automation == CommitAutomation::Bake);
    }
    if copy_sends.unwrap_or(editable || mix_automation == CommitAutomation::Bake) {
        for slot in 0..soundcraft_model::SEND_SLOTS {
            let inactive = s.edit.flag(&soundcraft_model::inactive_send_flag(t, slot));
            s.edit.set_flag(&soundcraft_model::inactive_send_flag(nt, slot), inactive);
        }
    }
    if copy_groups {
        copy_commit_group_memberships(s, t, nt);
    }
    if let Some(ntr) = s.track_mut(nt) {
        ntr.ticks_timebase = ticks_timebase;
        if editable {
            ntr.mixer = mixer;
        } else {
            if mix_automation != CommitAutomation::Bake {
                ntr.mixer.volume_db = mixer.volume_db;
            }
            ntr.mixer.input = mixer.input;
            ntr.mixer.output = mixer.output;
            ntr.mixer.solo_safe = mixer.solo_safe;
            ntr.mixer.sends = mixer.sends;
            if !automation.is_empty() {
                ntr.mixer.automation_mode = mixer.automation_mode;
            }
        }
        ntr.automation = automation;
        if let Some(pl) = ntr.playlist_mut() {
            pl.clips = clips;
        }
    }
    if let Some(destination) = destination {
        soundcraft_model::output_fanout::set(s, nt, &destination.routes);
        if destination.format == ChannelFormat::Mono {
            soundcraft_model::output_fanout::set_printed_mono(&mut s.edit, nt);
        }
    } else if direct_routes.len() > 1 {
        soundcraft_model::output_fanout::set(s, nt, &direct_routes);
    }
    apply_commit_source_action(s, t, source_action);
    Ok(Some(nt))
}

fn apply_commit_source_action(session: &mut Session, track: TrackId, action: CommitSourceAction) {
    if action != CommitSourceAction::Keep
        && let Some(source) = session.track_mut(track)
    {
        source.inactive = true;
        if action == CommitSourceAction::HideInactive {
            source.hidden = true;
        }
    }
}

fn validate_commit_audio(audio: &[Vec<f32>], format: ChannelFormat, range: Range) -> Result<()> {
    if audio.len() != format.channels() || audio.iter().any(|channel| channel.len() as Samples != range.len()) {
        return Err(EngineError::Io("track commit did not render the complete channel format and range".into()));
    }
    Ok(())
}

fn copy_commit_group_memberships(session: &mut Session, source: TrackId, committed: TrackId) {
    for group in &mut session.groups {
        if let Some(index) = group.members.iter().position(|member| *member == source) {
            group.members.insert(index + 1, committed);
        }
    }
}

fn carry_unrendered_routing(s: &mut Session, source: TrackId, committed: TrackId, source_kind: TrackKind, baked: bool) {
    use console::ConsolePlacement;
    use soundcraft_model::{console, ignore_reported_delay_flag, inactive_output_flag, manual_delay, set_manual_delay};
    let post = ConsolePlacement::of(&s.edit, source) == ConsolePlacement::Post && source_kind == TrackKind::Audio;
    let bypassed = console::track_bypassed(&s.edit, source);
    let placement = if post { ConsolePlacement::Post } else { ConsolePlacement::Pre };
    placement.store(&mut s.edit, committed);
    console::set_track_bypass(&mut s.edit, committed, baked || !post || bypassed);
    let (delay, bypassed) = manual_delay(&s.edit, source);
    set_manual_delay(&mut s.edit, committed, delay, bypassed);
    let ignored = s.edit.flag(&ignore_reported_delay_flag(source));
    s.edit.set_flag(&ignore_reported_delay_flag(committed), ignored);
    let inactive = s.edit.flag(&inactive_output_flag(source));
    s.edit.set_flag(&inactive_output_flag(committed), inactive);
}

fn is_send_automation(param: &soundcraft_model::AutoParam) -> bool {
    use soundcraft_model::AutoParam;
    matches!(param, AutoParam::SendLevel(_) | AutoParam::SendPan(_) | AutoParam::SendMute(_))
}

/// Retain the clip positions and examine the rendered gaps for audible effect output. All
/// regions share the same rendered source so separate edits can still expose neighboring audio.
fn committed_regions(mut regions: Vec<(Range, String)>, audio: &[Vec<f32>], render: Range, track_name: &str) -> Vec<(Range, String)> {
    for index in 0..regions.len() {
        let next = regions.get(index + 1).map_or(render.end, |(region, _)| region.start);
        if let Some((region, _)) = regions.get_mut(index) {
            region.end = audible_end(audio, render.start, Range::new(region.end, next)).unwrap_or(region.end);
        }
    }
    let first = regions.first().map_or(render.end, |(region, _)| region.start);
    if let Some(end) = audible_end(audio, render.start, Range::new(render.start, first)) {
        regions.insert(0, (Range::new(render.start, end), track_name.to_owned()));
    }
    regions
}

/// Probe each potentially trailing region on its own so a later clip's own signal cannot be
/// mistaken for a bridging echo. The probes only decide boundaries. The committed PCM is still
/// rendered once through the uninterrupted track chain.
fn merge_bridged_regions(s: &Session, track: TrackId, regions: Vec<(Range, String)>, minimum_tail: usize) -> Option<Vec<(Range, String)>> {
    let track = s.track(track)?;
    let inserts = track.mixer.inserts.iter().flatten().any(|insert| insert.active && !insert.bypass);
    if regions.len() < 2 || (!inserts && track.instrument.is_none()) {
        return Some(regions);
    }
    let count = regions.len();
    let mut merged = Vec::new();
    for (index, (mut region, name)) in regions.into_iter().enumerate() {
        if index + 1 < count {
            region.end = soundcraft_mix::track_insert_tail_end(s, track.id, region, minimum_tail, COMMIT_TAIL_FLOOR)?;
        }
        push_region(&mut merged, region, name);
    }
    Some(merged)
}

/// Overlapping source edits already contribute to the same rendered samples.
fn source_regions(clips: &[Clip], selection: Option<Range>) -> Vec<(Range, String)> {
    let floor = selection.map_or(0, |range| range.start.min(0));
    let mut sorted: Vec<_> =
        clips.iter().filter(|clip| clip.end() > clip.start.max(floor) && selection.is_none_or(|range| clip.range().overlaps(&range))).collect();
    sorted.sort_by_key(|clip| clip.start);
    let mut regions: Vec<(Range, String)> = Vec::new();
    for clip in sorted {
        let range = Range::new(clip.start.max(floor), clip.end());
        push_region(&mut regions, range, format!("{}.cm", clip.name));
    }
    regions
}

fn push_region(regions: &mut Vec<(Range, String)>, range: Range, name: String) {
    if let Some((last, _)) = regions.last_mut()
        && range.start < last.end
    {
        last.end = last.end.max(range.end);
    } else {
        regions.push((range, name));
    }
}

/// Last audible frame's exclusive end. The noise floor avoids turning numerical residue into
/// a visible region while retaining the original PCM in the shared source.
fn audible_end(audio: &[Vec<f32>], origin: Samples, range: Range) -> Option<Samples> {
    let start = usize::try_from(range.start - origin).ok()?;
    let end = usize::try_from(range.end - origin).ok()?;
    audio
        .iter()
        .filter_map(|channel| channel.get(start..end)?.iter().rposition(|sample| sample.abs() > COMMIT_TAIL_FLOOR))
        .max()
        .map(|index| range.start + index as Samples + 1)
}

pub fn sanitize_name(n: &str) -> String {
    let s: String = n.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | ' ' | '.') { c } else { '_' }).collect();
    let s = s.trim().trim_start_matches('.').to_string();
    if s.is_empty() { "untitled".into() } else { s.chars().take(100).collect() }
}

#[cfg(test)]
mod name_tests {
    use super::*;

    #[test]
    fn a_midi_track_name_is_cut_to_a_length_that_can_be_drawn() {
        let note = soundcraft_midi::Note { pitch: 60, velocity: 100, release_velocity: 64, muted: false, channel: 0, start: 0, length: 960 };
        let sequence = soundcraft_midi::Sequence { notes: vec![note], ..Default::default() };
        let smf = soundcraft_midi::Smf { tracks: vec![soundcraft_midi::SmfTrack { name: "n".repeat(1_000_000), sequence }], ..Default::default() };
        let mut e = Engine::default();
        let ids = import_midi_bytes(&mut e, &soundcraft_midi::write_smf(&smf).unwrap(), 0, false).unwrap();
        let track = e.session().track(ids[0]).unwrap();
        assert_eq!((track.name.len(), track.clips()[0].name.len()), (soundcraft_model::MAX_NAME_CHARS, soundcraft_model::MAX_NAME_CHARS));
    }

    #[test]
    fn a_controller_only_midi_track_is_imported_with_its_events() {
        let ctrls = vec![
            soundcraft_midi::CtrlEvent { tick: 0, channel: 0, kind: soundcraft_midi::CtrlKind::Cc(7), value: 100 },
            soundcraft_midi::CtrlEvent { tick: 480, channel: 0, kind: soundcraft_midi::CtrlKind::Cc(7), value: 64 },
            soundcraft_midi::CtrlEvent { tick: 960, channel: 0, kind: soundcraft_midi::CtrlKind::Cc(7), value: 20 },
        ];
        let sequence = soundcraft_midi::Sequence { ctrls: ctrls.clone(), ..Default::default() };
        let smf = soundcraft_midi::Smf { tracks: vec![soundcraft_midi::SmfTrack { name: "Vol".into(), sequence }], ..Default::default() };
        let mut e = Engine::default();
        let ids = import_midi_bytes(&mut e, &soundcraft_midi::write_smf(&smf).unwrap(), 0, false).unwrap();
        assert_eq!(ids.len(), 1);
        let track = e.session().track(ids[0]).unwrap();
        assert_eq!(track.instrument.as_ref().map(|i| i.plugin.as_str()), Some("subtractive_synth"));
        // The clip must reach past the last event, or playback skips it.
        assert!(track.clips()[0].end() > e.session().tempo.tick_to_samples(960, e.session().sample_rate));
        match &track.clips()[0].content {
            ClipContent::Midi { sequence } => assert_eq!(sequence.ctrls, ctrls),
            _ => panic!("expected a MIDI clip"),
        }
    }

    #[test]
    fn a_midi_file_with_stray_bytes_after_its_last_track_is_imported() {
        // #1528: a complete format-0 file followed by two line feeds, too short to be a chunk.
        let note = soundcraft_midi::Note { pitch: 60, velocity: 100, release_velocity: 64, muted: false, channel: 0, start: 0, length: 960 };
        let sequence = soundcraft_midi::Sequence { notes: vec![note], ..Default::default() };
        let smf = soundcraft_midi::Smf { format: 0, tracks: vec![soundcraft_midi::SmfTrack { name: String::new(), sequence }], ..Default::default() };
        let mut bytes = soundcraft_midi::write_smf(&smf).unwrap();
        bytes.extend_from_slice(b"\n\n");
        let mut e = Engine::default();
        let ids = import_midi_bytes(&mut e, &bytes, 0, true).unwrap();
        assert_eq!(ids.len(), 1);
        match &e.session().track(ids[0]).unwrap().clips()[0].content {
            ClipContent::Midi { sequence } => assert_eq!(sequence.notes, vec![note]),
            _ => panic!("expected a MIDI clip"),
        }
        // Something that is no MIDI file is still refused, and leaves the session as it was.
        let mut e = Engine::default();
        assert!(import_midi_bytes(&mut e, b"RIFF\0\0\0\0WAVE", 0, true).is_err());
        assert!(e.session().tracks.is_empty());
    }

    #[test]
    fn a_midi_file_past_the_track_limit_is_refused_even_with_stray_bytes() {
        // Read leniently, the tracks past the limit would be left out without a word: the note in
        // the last one would be lost. The file stays refused, and the session as it was.
        let tracks = soundcraft_midi::MAX_TRACKS + 1;
        let mut bytes = b"MThd\0\0\0\x06\0\x01".to_vec();
        bytes.extend_from_slice(&u16::try_from(tracks).unwrap().to_be_bytes());
        bytes.extend_from_slice(&960u16.to_be_bytes());
        for _ in 1..tracks {
            bytes.extend_from_slice(b"MTrk\0\0\0\x04\0\xFF\x2F\0");
        }
        // A note on, a quarter note later its note off, then End of Track.
        bytes.extend_from_slice(b"MTrk\0\0\0\x0D\0\x90\x3C\x64\x87\x40\x80\x3C\x40\0\xFF\x2F\0");
        bytes.extend_from_slice(b"\n\n");
        let mut e = Engine::default();
        let err = import_midi_bytes(&mut e, &bytes, 0, true).unwrap_err();
        assert!(err.to_string().contains("too many tracks"), "{err}");
        assert!(e.session().tracks.is_empty());
    }

    #[test]
    fn a_midi_file_past_the_event_limit_is_refused_after_a_damaged_track() {
        // The strict reader stops at track 1's damage, before track 2 reaches the event limit; read
        // leniently, track 2's note after the limit (pitch 72) would be lost without a word.
        let mut damaged = b"\0\x3C\x40".to_vec(); // a data byte with no status before it
        damaged.extend_from_slice(b"\0\xFF\x2F\0");
        let mut long = b"\0\x90\x3C\x64".to_vec();
        for _ in 0..soundcraft_midi::MAX_EVENTS {
            long.extend_from_slice(b"\0\x3C\0"); // running status: note off
        }
        long.extend_from_slice(b"\0\x90\x48\x64\x87\x40\x80\x48\x40\0\xFF\x2F\0");
        let mut bytes = b"MThd\0\0\0\x06\0\x01\0\x02\x03\xC0".to_vec();
        for body in [&damaged, &long] {
            bytes.extend_from_slice(b"MTrk");
            bytes.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
            bytes.extend_from_slice(body);
        }
        assert!(!matches!(soundcraft_midi::read_smf(&bytes), Err(soundcraft_midi::MidiError::TooManyEvents(_)) | Ok(_)));
        let mut e = Engine::default();
        let err = import_midi_bytes(&mut e, &bytes, 0, true).unwrap_err();
        assert!(err.to_string().contains("events"), "{err}");
        assert!(e.session().tracks.is_empty());
    }

    #[test]
    fn midi_longer_than_a_day_is_refused() {
        let held = soundcraft_midi::Note { pitch: 60, velocity: 100, release_velocity: 64, muted: false, channel: 0, start: 0, length: (1 << 28) - 1 };
        let sequence = soundcraft_midi::Sequence { notes: vec![held], ..Default::default() };
        let smf = soundcraft_midi::Smf { tracks: vec![soundcraft_midi::SmfTrack { name: String::new(), sequence }], ..Default::default() };
        let err = import_midi_bytes(&mut Engine::default(), &soundcraft_midi::write_smf(&smf).unwrap(), 0, false).unwrap_err();
        assert!(err.to_string().contains("longer than 24 hours"), "{err}");
    }

    #[test]
    fn a_refused_midi_file_leaves_the_session_untouched() {
        // Track 1 fits; track 2 is longer than a day. Before the import is refused, nothing of
        // track 1, nor the file's tempo and meter changes, may have reached the session.
        let note = |length| soundcraft_midi::Note { pitch: 60, velocity: 100, release_velocity: 64, muted: false, channel: 0, start: 0, length };
        let short = soundcraft_midi::Sequence { notes: vec![note(960)], ..Default::default() };
        let held = soundcraft_midi::Sequence { notes: vec![note((1 << 28) - 1)], ..Default::default() };
        let smf = soundcraft_midi::Smf {
            tracks: vec![
                soundcraft_midi::SmfTrack { name: "fits".into(), sequence: short },
                soundcraft_midi::SmfTrack { name: "too long".into(), sequence: held },
            ],
            tempos: vec![(0, 91.0)],
            meters: vec![(0, 7, 8)],
            ..Default::default()
        };
        let mut e = Engine::default();
        let before = e.session().clone();
        let (revision, dirty) = (e.revision, e.is_dirty());
        let err = import_midi_bytes(&mut e, &soundcraft_midi::write_smf(&smf).unwrap(), 0, true).unwrap_err();
        assert!(err.to_string().contains("MIDI track 2: longer than 24 hours"), "{err}");
        assert_eq!(e.session().tracks.len(), before.tracks.len());
        assert_eq!(e.session().tempo, before.tempo);
        assert_eq!(*e.session(), before);
        assert_eq!((e.revision, e.is_dirty()), (revision, dirty), "a refused file is not an edit");
    }

    #[test]
    fn midi_with_more_meter_changes_than_scores_have_is_refused() {
        let note = soundcraft_midi::Note { pitch: 60, velocity: 100, release_velocity: 64, muted: false, channel: 0, start: 0, length: 960 };
        let sequence = soundcraft_midi::Sequence { notes: vec![note], ..Default::default() };
        let meters = (0..=MAX_MIDI_METERS as i64).map(|bar| (bar * 3840, 4, 4)).collect();
        let smf = soundcraft_midi::Smf { tracks: vec![soundcraft_midi::SmfTrack { name: String::new(), sequence }], meters, ..Default::default() };
        let err = import_midi_bytes(&mut Engine::default(), &soundcraft_midi::write_smf(&smf).unwrap(), 0, true).unwrap_err();
        assert!(err.to_string().contains("meter changes"), "{err}");
    }

    /// A MIDI file with more tempo changes than MAX_MIDI_TEMPOS is refused without mutating the session.
    #[test]
    fn midi_with_more_tempo_changes_than_performances_have_is_refused() {
        let note = soundcraft_midi::Note { pitch: 60, velocity: 100, release_velocity: 64, muted: false, channel: 0, start: 0, length: 960 };
        let sequence = soundcraft_midi::Sequence { notes: vec![note], ..Default::default() };
        let smf = |n: usize| soundcraft_midi::Smf {
            tracks: vec![soundcraft_midi::SmfTrack { name: String::new(), sequence: sequence.clone() }],
            tempos: (0..n as i64).map(|beat| (beat * 960, 100.0 + (beat % 40) as f64)).collect(),
            ..Default::default()
        };
        let mut e = Engine::default();
        let err = import_midi_bytes(&mut e, &soundcraft_midi::write_smf(&smf(MAX_MIDI_TEMPOS + 1)).unwrap(), 0, true).unwrap_err();
        assert!(err.to_string().contains("tempo changes"), "{err}");
        assert_eq!((e.session().tempo.tempos().len(), e.session().tracks.len()), (1, 0), "nothing is imported");
        import_midi_bytes(&mut e, &soundcraft_midi::write_smf(&smf(MAX_MIDI_TEMPOS)).unwrap(), 0, true).unwrap();
        assert_eq!(e.session().tempo.tempos().len(), MAX_MIDI_TEMPOS);
    }

    /// A MIDI file with more tracks than MAX_MIDI_TRACKS is refused without mutating the session.
    #[test]
    fn midi_with_more_tracks_than_supported_is_refused() {
        let note = soundcraft_midi::Note { pitch: 60, velocity: 100, release_velocity: 64, muted: false, channel: 0, start: 0, length: 960 };
        let sequence = soundcraft_midi::Sequence { notes: vec![note], ..Default::default() };
        let smf = |n: usize| soundcraft_midi::Smf {
            tracks: (0..n).map(|i| soundcraft_midi::SmfTrack { name: format!("Tr {i}"), sequence: sequence.clone() }).collect(),
            ..Default::default()
        };
        let mut e = Engine::default();
        let err = import_midi_bytes(&mut e, &soundcraft_midi::write_smf(&smf(MAX_MIDI_TRACKS + 1)).unwrap(), 0, false).unwrap_err();
        assert!(err.to_string().contains("tracks"), "{err}");
        assert_eq!(e.session().tracks.len(), 0, "no tracks imported");
        import_midi_bytes(&mut e, &soundcraft_midi::write_smf(&smf(MAX_MIDI_TRACKS)).unwrap(), 0, false).unwrap();
        assert_eq!(e.session().tracks.len(), MAX_MIDI_TRACKS);
    }

    /// Consecutive equal tempo events in a MIDI file are collapsed to actual tempo changes.
    #[test]
    fn midi_collapses_equal_consecutive_tempos() {
        let note = soundcraft_midi::Note { pitch: 60, velocity: 100, release_velocity: 64, muted: false, channel: 0, start: 0, length: 960 };
        let sequence = soundcraft_midi::Sequence { notes: vec![note], ..Default::default() };
        let smf = soundcraft_midi::Smf {
            tracks: vec![soundcraft_midi::SmfTrack { name: String::new(), sequence }],
            tempos: vec![(0, 120.0), (960, 120.0), (1920, 140.0), (2880, 140.0), (3840, 100.0)],
            ..Default::default()
        };
        let mut e = Engine::default();
        import_midi_bytes(&mut e, &soundcraft_midi::write_smf(&smf).unwrap(), 0, true).unwrap();
        let tempos = e.session().tempo.tempos();
        assert_eq!(tempos.len(), 3);
        assert!((tempos[0].bpm - 120.0).abs() < 1e-3);
        assert!((tempos[1].bpm - 140.0).abs() < 1e-3);
        assert!((tempos[2].bpm - 100.0).abs() < 1e-3);
    }

    /// A MIDI file replaces an existing session tempo event even if the MIDI file has consecutive equal tempos.
    #[test]
    fn midi_import_replaces_differing_existing_session_tempo() {
        let note = soundcraft_midi::Note { pitch: 60, velocity: 100, release_velocity: 64, muted: false, channel: 0, start: 0, length: 960 };
        let sequence = soundcraft_midi::Sequence { notes: vec![note], ..Default::default() };
        let smf = soundcraft_midi::Smf {
            tracks: vec![soundcraft_midi::SmfTrack { name: String::new(), sequence }],
            tempos: vec![(0, 120.0), (960, 120.0)],
            ..Default::default()
        };
        let mut e = Engine::default();
        e.session_mut().tempo.set_tempo(960, 80.0).unwrap();
        assert_eq!(e.session().tempo.tempo_at_tick(960), 80.0);
        import_midi_bytes(&mut e, &soundcraft_midi::write_smf(&smf).unwrap(), 0, true).unwrap();
        assert_eq!(e.session().tempo.tempo_at_tick(960), 120.0);
    }

    #[test]
    fn new_sources_take_the_first_free_file_name() {
        let mut s = Session::default();
        let buf = || AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.0; 4]] };
        add_source(&mut s, "k", buf(), Some("Audio Files/k-02.wav"), FileFormat::Wav);
        let mut path = || {
            let id = add_source(&mut s, "k", buf(), None, FileFormat::Wav);
            s.source(id).map(|x| x.path.clone()).unwrap_or_default()
        };
        assert_eq!([path(), path(), path()], ["Audio Files/k.wav", "Audio Files/k-2.wav", "Audio Files/k-3.wav"]);
    }
}
