//! AudioSuite-style offline processing of selected clips.
use super::{CommandSpec, always, bad, clip_ids_param, has_selection, range_param, str_param, tracks_param};
use soundcraft_time::{MAX_POSITION, Range, Samples};

use crate::{Engine, Result, TransportRequest, cmd};
use craft_audio::AudioBuffer;
use serde_json::{Value, json};
use soundcraft_dsp::offline::{SpeedRampChange, SpeedRampSelection};
use soundcraft_model::FileFormat;
use soundcraft_model::{Clip, ClipContent, ClipId, Session, TrackId, TrackKind};

mod occurrences;
mod preview;
mod stereo_pair;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "audiosuite.process",
            "AudioSuite Process",
            [],
            None,
            "{process: <effect id from engine.plugins, engine.clap_plugins or engine.vst3_plugins> | normalize | reverse | invert | gain | duplicate | time_stretch | pitch_shift | varispeed | speed_ramp | signal_generator, params?: {..}, clips?, tracks?, start?, end?, handle_seconds?: 0..60, whole_source?: bool, retain_tails?: bool, reverse_effect?: bool, preserve_clip_gain?: bool, stereo_pair?: bool, all_occurrences?: bool, normalize_scope?: clip | selection, sources?: [id], use_in_playlist?: bool, continuous?: bool} — continuous=true renders the exact edit range on each selected audio track; use_in_playlist=false returns processed source IDs without placing clips; handles retain processed audio beyond the selected clips for length-preserving effects; signal_generator fills start..end (default: the selection) on each selected audio track; speed_ramp takes change (0 slow down, 1 speed up), selection (0 fit to, 1 extend) and fades (1 on, 0 off)",
            has_selection,
            process
        ),
        cmd!(
            noundo "audiosuite.preview",
            "Audition Offline Effect",
            [],
            None,
            "{process, params?, clips?, tracks?, start?, end?, handle_seconds?, whole_source?, continuous?, retain_tails?, reverse_effect?, preserve_clip_gain?, stereo_pair?, all_occurrences?, sources?, bypass?: bool} previews the effect through desktop audio",
            has_selection,
            preview::start
        ),
        cmd!(
            noundo "audiosuite.preview_bypass",
            "Preview Bypass",
            [],
            None,
            "{value: bool} switches an active audition between dry and processed audio",
            always,
            preview::bypass
        ),
        cmd!(noundo "audiosuite.stop_preview", "Stop Audition", [], None, "{}", always, |e, _| {
            e.transport_requests.push(TransportRequest::StopOfflinePreview);
            Ok(json!({}))
        }),
    ]
}

/// Whether this offline process can keep the exact duration for handles or continuous selection.
pub fn audio_process_supports_handles(process: &str) -> bool {
    !soundcraft_dsp::is_generator(process) && !matches!(process, "time_stretch" | "varispeed" | "speed_ramp")
}

fn requested_handles(e: &Engine, p: &Value, name: &str) -> Result<Samples> {
    let Some(value) = p.get("handle_seconds") else { return Ok(0) };
    let seconds = value
        .as_f64()
        .filter(|seconds| (0.0..=60.0).contains(seconds))
        .ok_or_else(|| bad("audiosuite.process", "handle_seconds must be between 0 and 60"))?;
    if seconds > 0.0 && !audio_process_supports_handles(name) {
        return Err(bad("audiosuite.process", "this process does not support handles"));
    }
    Ok(e.session().sample_rate.samples(seconds))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ClipScope {
    Handles(Samples),
    WholeSource,
    SelectedTails(Range),
}

impl ClipScope {
    fn from_options(e: &Engine, p: &Value, name: &str, reverse_effect: bool) -> Result<Self> {
        let handles = requested_handles(e, p, name)?;
        let scope = match p.get("whole_source").map(Value::as_bool) {
            None | Some(Some(false)) => Ok(Self::Handles(handles)),
            Some(Some(true)) if handles == 0 && audio_process_supports_handles(name) => Ok(Self::WholeSource),
            Some(Some(true)) => {
                Err(bad("audiosuite.process", "whole-source processing requires a length-preserving effect with no separate handle length"))
            }
            Some(None) => Err(bad("audiosuite.process", "whole_source must be a boolean")),
        }?;
        match p.get("retain_tails").map(Value::as_bool) {
            None | Some(Some(false)) => Ok(scope),
            Some(Some(true)) if audio_process_supports_reverse(name) && !reverse_effect && scope == Self::Handles(0) => {
                let range = range_param(e, "audiosuite.process", p)?;
                if range.is_empty() {
                    return Err(bad("audiosuite.process", "select the whole clip and the blank time for its tail"));
                }
                Ok(Self::SelectedTails(range))
            }
            Some(Some(true)) => Err(bad("audiosuite.process", "tail retention needs forward delay or reverb with no handles or whole-source mode")),
            Some(None) => Err(bad("audiosuite.process", "retain_tails must be a boolean")),
        }
    }

    fn keeps_trim(self) -> bool {
        matches!(self, Self::WholeSource | Self::Handles(1..))
    }
}

fn clip_scope_ids(e: &Engine, p: &Value, scope: ClipScope) -> Result<Vec<ClipId>> {
    if let ClipScope::SelectedTails(range) = scope
        && p.get("clip").is_none()
        && p.get("clips").is_none()
        && (e.session().edit.selected_clips.is_empty() || p.get("start").is_some() || p.get("end").is_some() || p.get("length").is_some())
    {
        let tracks = tracks_param(e, "audiosuite.process", p)?;
        let s = e.session();
        return Ok(tracks
            .iter()
            .filter_map(|id| s.track(*id))
            .flat_map(|track| track.clips())
            .filter(|clip| clip.is_audio() && clip.range().overlaps(&range))
            .map(|clip| clip.id)
            .collect());
    }
    Ok(clip_ids_param(e, p))
}

fn selectable_tail_frames(s: &Session, track: TrackId, clip: &Clip, scope: ClipScope) -> Samples {
    let ClipScope::SelectedTails(range) = scope else { return 0 };
    let boundary = s
        .track(track)
        .into_iter()
        .flat_map(|track| track.clips())
        .filter(|other| other.id != clip.id && other.end() > clip.end())
        .map(|other| other.start.max(clip.end()))
        .min()
        .unwrap_or(range.end);
    range.end.min(boundary).saturating_sub(clip.end()).max(0)
}

/// Hide the trailing silence after a rendered response. The selected blank time is a limit.
fn trim_rendered_tail(audio: &mut [Vec<f32>], original_frames: usize) {
    const FLOOR: f32 = 0.000_031_623; // -90 dBFS
    let frames = audio
        .iter()
        .filter_map(|channel| channel.get(original_frames..)?.iter().rposition(|sample| sample.abs() > FLOOR))
        .max()
        .map_or(original_frames, |last| original_frames + last + 1);
    for channel in audio {
        channel.truncate(frames);
    }
}

#[derive(Clone, Copy, Default)]
struct Handles {
    before: Samples,
    after: Samples,
}

impl Handles {
    fn for_clip(s: &Session, clip: &Clip, scope: ClipScope) -> Self {
        let want = match scope {
            ClipScope::Handles(samples) => samples,
            ClipScope::WholeSource => MAX_POSITION,
            ClipScope::SelectedTails(_) => 0,
        };
        let Some(audio) = clip.source().and_then(|src| s.pool.get(src)).filter(|_| want > 0) else { return Self::default() };
        let (file_start, file_end) = super::edit::file_span(clip, audio.frames() as Samples);
        let before = clip.start.saturating_sub(file_start.max(-MAX_POSITION)).clamp(0, want);
        let after = file_end.min(MAX_POSITION).saturating_sub(clip.end()).clamp(0, want);
        Self { before, after }
    }

    fn span(self, clip: &Clip) -> Range {
        Range::new(clip.start - self.before, clip.end() + self.after)
    }

    fn rendered_start(self, process: &str) -> Samples {
        if process == "reverse" { self.after } else { self.before }
    }
}

/// How many times longer than its input a process's output can be.
fn growth(name: &str, ratio: f64, semitones: f32, sr: f64, to: u32, selection: SpeedRampSelection) -> f64 {
    match name {
        "time_stretch" => ratio,
        "pitch_shift" => 2f64.powf(f64::from(semitones) / 12.0),
        "varispeed" => f64::from(to) / sr,
        "speed_ramp" if selection == SpeedRampSelection::Extend => 1.5,
        _ => 1.0,
    }
}

/// The most frames a process can take in: these processes cut their output at MAX_OFFLINE_SAMPLES frames.
fn frame_limit(name: &str, ratio: f64, semitones: f32, sr: f64, to: u32, selection: SpeedRampSelection) -> usize {
    match name {
        "time_stretch" | "pitch_shift" | "varispeed" | "speed_ramp" => {
            (soundcraft_dsp::offline::MAX_OFFLINE_SAMPLES as f64 / growth(name, ratio, semitones, sr, to, selection)) as usize
        }
        _ => usize::MAX,
    }
}

fn render_parameters(p: &Value, hosted: bool) -> Result<Vec<(String, f32)>> {
    let Some(params) = p.get("params") else { return Ok(Vec::new()) };
    let Some(values) = params.as_object() else {
        return if hosted { Err(bad("audiosuite.process", "`params` must be an object")) } else { Ok(Vec::new()) };
    };
    let mut result = Vec::new();
    for (id, value) in values {
        if let Some(value) = value.as_f64().filter(|value| value.is_finite()) {
            let value = value as f32;
            if value.is_finite() || !hosted {
                result.push((id.clone(), value));
                continue;
            }
        }
        if hosted {
            return Err(bad("audiosuite.process", format!("parameter `{id}` must be a finite number")));
        }
    }
    Ok(result)
}

/// Reverse the rendered response of supported native time-domain effects.
pub fn audio_process_supports_reverse(process: &str) -> bool {
    matches!(process, "mod_delay" | "room_reverb" | "plate_reverb")
}

fn reverse_effect(p: &Value, name: &str) -> Result<bool> {
    match p.get("reverse_effect").map(Value::as_bool) {
        None | Some(Some(false)) => Ok(false),
        Some(Some(true)) if audio_process_supports_reverse(name) => Ok(true),
        Some(Some(true)) => Err(bad("audiosuite.process", "reverse processing requires a supported delay or reverb")),
        Some(None) => Err(bad("audiosuite.process", "reverse_effect must be a boolean")),
    }
}

fn editable_clip_gain(p: &Value, process: &str, per_clip: bool, use_in_playlist: bool) -> Result<bool> {
    match p.get("preserve_clip_gain").map(Value::as_bool) {
        None | Some(Some(false)) => Ok(matches!(process, "invert" | "duplicate")),
        Some(Some(true)) if per_clip && use_in_playlist && audio_process_supports_handles(process) => Ok(true),
        Some(Some(true)) => Err(bad("audiosuite.process", "editable gain requires a length-preserving clip-by-clip render to the playlist")),
        Some(None) => Err(bad("audiosuite.process", "preserve_clip_gain must be a boolean")),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RegionMode {
    Clips,
    Continuous,
    StereoPair,
    AllOccurrences,
}

impl RegionMode {
    fn from_options(p: &Value, process: &str, scope: ClipScope, replace: bool) -> Result<Self> {
        let continuous =
            p.get("continuous").map_or(Ok(false), |value| value.as_bool().ok_or_else(|| bad("audiosuite.process", "continuous must be boolean")))?;
        let pair = stereo_pair::requested(p)?;
        if occurrences::requested(p)? {
            occurrences::validate_options(process, scope, continuous, pair, replace)?;
            return Ok(Self::AllOccurrences);
        }
        if pair {
            stereo_pair::validate_options(p, process, scope, continuous)?;
            return Ok(Self::StereoPair);
        }
        if continuous {
            validate_continuous(p, process, scope)?;
            return Ok(Self::Continuous);
        }
        Ok(Self::Clips)
    }
}

/// Process each target clip's audio into a new source, optionally using it in the playlist.
fn process(e: &mut Engine, p: &Value) -> Result<Value> {
    process_with_budget(e, p, soundcraft_mix::MAX_RENDER_SAMPLES)
}

/// Runs a normal render with an output allocation budget. Audition uses this on a private
/// session snapshot with a smaller budget because its results are temporary.
fn process_with_budget(e: &mut Engine, p: &Value, sample_budget: usize) -> Result<Value> {
    let name = str_param(p, "process").or_else(|| str_param(p, "plugin")).ok_or_else(|| bad("audiosuite.process", "`process` required"))?.to_string();
    let reverse_effect = reverse_effect(p, &name)?;
    let hosted = soundcraft_mix::is_third_party(&name);
    let params = render_parameters(p, hosted)?;
    let get = |k: &str, d: f32| params.iter().find(|(n, _)| n == k).map_or(d, |(_, v)| *v);
    let known = soundcraft_dsp::plugin_info(&name).is_some()
        || matches!(
            name.as_str(),
            "normalize"
                | "reverse"
                | "invert"
                | "gain"
                | "duplicate"
                | "time_stretch"
                | "pitch_shift"
                | "varispeed"
                | "speed_ramp"
                | "dc_offset_removal"
        );
    if !known && !hosted {
        return Err(bad("audiosuite.process", format!("unknown process `{name}`")));
    }
    let use_in_playlist = match p.get("use_in_playlist") {
        Some(value) => value.as_bool().ok_or_else(|| bad("audiosuite.process", "use_in_playlist must be boolean"))?,
        None => true,
    };
    let scope = ClipScope::from_options(e, p, &name, reverse_effect)?;
    let region = RegionMode::from_options(p, &name, scope, use_in_playlist)?;
    let shared_normalization = normalization_scope(p, &name, region)?;
    let editable_gain = editable_clip_gain(p, &name, matches!(region, RegionMode::Clips | RegionMode::AllOccurrences), use_in_playlist)?;
    if soundcraft_dsp::is_generator(&name) && p.get("clips").is_none() && p.get("clip").is_none() {
        let r = range_param(e, "audiosuite.process", p)?;
        if !r.is_empty() {
            return generate(e, p, &name, &params, r, use_in_playlist, sample_budget);
        }
    }
    let sr = e.session().sample_rate;
    let ratio = f64::from(get("ratio", 1.0).clamp(0.25, 4.0));
    let semitones = get("semitones", 0.0).clamp(-24.0, 24.0);
    let to = (sr.as_f64() / f64::from(get("speed", 1.0).clamp(0.25, 4.0))).round().max(1.0) as u32;
    let change = if get("change", 0.0) >= 0.5 { SpeedRampChange::SpeedUp } else { SpeedRampChange::SlowDown };
    let selection = if get("selection", 0.0) >= 0.5 { SpeedRampSelection::Extend } else { SpeedRampSelection::FitTo };
    let fades = get("fades", 1.0) >= 0.5;
    let most = frame_limit(&name, ratio, semitones, sr.as_f64(), to, selection);
    let render = |mut audio: Vec<Vec<f32>>| -> Result<Vec<Vec<f32>>> {
        let srf = sr.as_f64() as f32;
        let out = match name.as_str() {
            "normalize" => {
                soundcraft_dsp::offline::normalize(&mut audio, get("target_db", -0.1), false);
                audio
            }
            "reverse" => {
                soundcraft_dsp::offline::reverse(&mut audio);
                audio
            }
            "invert" => {
                soundcraft_dsp::offline::invert(&mut audio);
                audio
            }
            "gain" if soundcraft_dsp::plugin_info("gain").is_none() || params.iter().any(|(k, _)| k == "db") => {
                soundcraft_dsp::offline::gain(&mut audio, get("db", 0.0));
                audio
            }
            "duplicate" => audio,
            "time_stretch" => soundcraft_dsp::offline::time_stretch(&audio, ratio, srf),
            "pitch_shift" => soundcraft_dsp::offline::pitch_shift(&audio, semitones, srf),
            "varispeed" => soundcraft_dsp::offline::resample(&audio, sr.hz(), to),
            "speed_ramp" => soundcraft_dsp::offline::speed_ramp(&audio, change, selection, fades),
            plugin if hosted => apply_hosted(plugin, &params, &audio, srf)?,
            plugin => {
                if reverse_effect {
                    soundcraft_dsp::offline::reverse(&mut audio);
                }
                apply(plugin, &params, &mut audio, srf)?;
                if reverse_effect {
                    soundcraft_dsp::offline::reverse(&mut audio);
                }
                audio
            }
        };
        Ok(out)
    };

    match region {
        RegionMode::StereoPair => return stereo_pair::Pair::selection(e, p)?.render(e, &name, use_in_playlist, most, sample_budget, render),
        RegionMode::Continuous => return render_continuous(e, p, &name, use_in_playlist, most, render, sample_budget),
        RegionMode::AllOccurrences => return occurrences::process(e, p, &name, most, sample_budget, render),
        RegionMode::Clips => {}
    }
    let ids = clip_scope_ids(e, p, scope)?;
    if ids.is_empty() {
        return Err(bad("audiosuite.process", "select audio clips first"));
    }
    // Each clip once: a clip listed again would otherwise process the result of its first pass
    // (an expanding process compounding its length every time).
    let mut seen = std::collections::HashSet::new();
    let ids: Vec<_> = ids.into_iter().filter(|id| seen.insert(*id)).collect();
    // Refuse before processing anything. Every result is kept as a new source for the life of
    // the command (and undo holds it), so cap the total output across clips, not just each one.
    // (pitch_shift resamples its stretched result back to the input length)
    let grows = if name == "pitch_shift" { 1.0 } else { growth(&name, ratio, semitones, sr.as_f64(), to, selection).max(1.0) };
    validate_budget(e.session(), &ids, scope, most, grows, sample_budget, use_in_playlist)?;
    let shared_peak = shared_normalization.then(|| selection_peak(e.session(), &ids, scope));
    let render = |mut audio: Vec<Vec<f32>>| {
        let Some(peak) = shared_peak else { return render(audio) };
        soundcraft_dsp::offline::normalize_with_peak(&mut audio, get("target_db", -0.1), peak);
        Ok(audio)
    };
    let mut sources = Vec::new();
    for id in ids {
        let Some((track, clip)) = e.session().find_clip(id).map(|(t, c)| (t, c.clone())) else { continue };
        if !clip.is_audio() {
            continue;
        }
        let handles = Handles::for_clip(e.session(), &clip, scope);
        let tail = selectable_tail_frames(e.session(), track, &clip, scope) as usize;
        let out = render_clip_audio(e.session(), track, &clip, handles, tail, &render)?;
        let frames = out.first().map_or(0, Vec::len);
        if frames == 0 {
            continue;
        }
        let buf = AudioBuffer { sample_rate: sr.hz(), channels: out };
        let new_name = format!("{}-{}", clip.name, short(&name));
        let s = e.session_mut();
        let src = crate::io::add_source(s, &new_name, buf, None, FileFormat::Wav);
        sources.push(src);
        if !use_in_playlist {
            continue;
        }
        let mut nc: Clip = clip.clone();
        nc.name = new_name;
        nc.content = ClipContent::Audio { source: src, offset: handles.rendered_start(&name) };
        if !scope.keeps_trim() {
            nc.length = i64::try_from(frames).unwrap_or(nc.length);
        }
        clear_rendered_fades(&mut nc, tail > 0);
        nc.clamp_fades();
        // The render already has the clip's stretch applied; keeping it would stretch the new file again.
        nc.stretch = 1.0;
        // The processor received source audio at unity clip gain.
        if !editable_gain {
            nc.gain_db = 0.0;
            nc.gain_env.clear();
        }
        super::more_util::replace_clip(s, track, id, nc);
    }
    if use_in_playlist {
        Ok(json!({"processed": sources.len(), "process": name}))
    } else {
        Ok(json!({"processed": sources.len(), "process": name, "sources": sources}))
    }
}

fn normalization_scope(p: &Value, name: &str, region: RegionMode) -> Result<bool> {
    match p.get("normalize_scope").map(Value::as_str) {
        None | Some(Some("clip")) => Ok(false),
        Some(Some("selection")) if name == "normalize" && matches!(region, RegionMode::Clips) => Ok(true),
        Some(Some("selection")) => Err(bad("audiosuite.process", "selection analysis requires normalization with separate clips")),
        _ => Err(bad("audiosuite.process", "normalize_scope must be clip or selection")),
    }
}

fn selection_peak(s: &Session, ids: &[ClipId], scope: ClipScope) -> f32 {
    ids.iter()
        .filter_map(|id| s.find_clip(*id).filter(|(_, clip)| clip.is_audio()))
        .map(|(track, clip)| {
            let input = render_input(s, track, clip, Handles::for_clip(s, clip, scope), true);
            soundcraft_dsp::offline::peak(&input)
        })
        .fold(0.0, f32::max)
}

fn validate_budget(s: &Session, ids: &[ClipId], scope: ClipScope, limit: usize, growth: f64, mut budget: usize, replace: bool) -> Result<()> {
    for &id in ids {
        let Some((track, clip)) = s.find_clip(id).filter(|(_, clip)| clip.is_audio()) else { continue };
        check_source_scope(s, clip, scope, replace)?;
        let channels = s.track(track).map_or(1, |t| t.channels()).max(1);
        let frames = Handles::for_clip(s, clip, scope).span(clip).len().saturating_add(selectable_tail_frames(s, track, clip, scope));
        crate::io::refuse_longer(s, "audiosuite.process", &clip.name, "process", frames, limit.min(crate::io::render_limit(channels)))?;
        let samples = ((frames.max(0) as f64 * growth).ceil() as usize).saturating_mul(channels);
        budget = budget.checked_sub(samples).ok_or_else(|| bad("audiosuite.process", "too much audio to process in one command"))?;
    }
    Ok(())
}

fn check_source_scope(s: &Session, clip: &Clip, scope: ClipScope, replace: bool) -> Result<()> {
    if matches!(scope, ClipScope::Handles(_)) {
        return Ok(());
    }
    if let ClipScope::SelectedTails(range) = scope
        && (clip.start < range.start || clip.end() > range.end)
    {
        return Err(bad("audiosuite.process", "the entire input clip must lie within the effect tail selection"));
    }
    if replace && (clip.edit_locked || matches!(scope, ClipScope::SelectedTails(_)) && clip.time_locked) {
        return Err(bad("audiosuite.process", crate::edit::LOCKED_IN_RANGE));
    }
    let audio = clip
        .source()
        .and_then(|source| s.pool.get(source))
        .filter(|audio| audio.frames() > 0)
        .ok_or_else(|| bad("audiosuite.process", format!("the source for `{}` must be online", clip.name)))?;
    if scope == ClipScope::WholeSource {
        let (start, end) = super::edit::file_span(clip, audio.frames() as Samples);
        if start < -MAX_POSITION || end > MAX_POSITION || start > clip.start || end < clip.end() {
            return Err(bad("audiosuite.process", format!("the whole source for `{}` is outside the renderable range", clip.name)));
        }
    }
    Ok(())
}

fn validate_continuous(p: &Value, name: &str, scope: ClipScope) -> Result<()> {
    let cmd = "audiosuite.process";
    if !audio_process_supports_handles(name) {
        return Err(bad(cmd, "this process does not support a continuous selection"));
    }
    if scope != ClipScope::Handles(0) {
        return Err(bad(cmd, "handles, whole-source processing and per-clip tails require processing individual clips"));
    }
    if p.get("clips").is_some() || p.get("clip").is_some() {
        return Err(bad(cmd, "a continuous render takes an edit range and audio tracks"));
    }
    Ok(())
}

fn render_continuous(
    e: &mut Engine,
    p: &Value,
    name: &str,
    use_in_playlist: bool,
    limit: usize,
    render: impl Fn(Vec<Vec<f32>>) -> Result<Vec<Vec<f32>>>,
    sample_budget: usize,
) -> Result<Value> {
    let cmd = "audiosuite.process";
    let range = range_param(e, cmd, p)?;
    if range.start < 0 || range.is_empty() {
        return Err(bad(cmd, "select an audio range for continuous processing"));
    }
    let tracks = tracks_param(e, cmd, p)?;
    let plan = continuous_tracks(e.session(), &tracks, range, use_in_playlist, limit, sample_budget)?;
    let mut sources = Vec::new();
    let mut clips = Vec::new();
    for (id, label) in plan {
        let audio = render(soundcraft_mix::render_clips(e.session(), id, range))?;
        if audio.is_empty() || audio.iter().any(|c| c.len() as Samples != range.len()) {
            return Err(bad(cmd, "continuous processing must preserve the selection length"));
        }
        let s = e.session_mut();
        let buffer = AudioBuffer { sample_rate: s.sample_rate.hz(), channels: audio };
        let name = format!("{label}-{}", short(name));
        let source = crate::io::add_source(s, &name, buffer, None, FileFormat::Wav);
        sources.push(source);
        if use_in_playlist {
            let clip_id = s.new_clip_id();
            let clip = Clip::audio(clip_id, &name, source, 0, range.start, range.len());
            crate::edit::place_clip(s, id, clip);
            clips.push(clip_id);
        }
    }
    if use_in_playlist {
        let s = e.session_mut();
        let surviving = s.edit.selected_clips.iter().copied().filter(|id| s.find_clip(*id).is_some()).collect();
        s.edit.selected_clips = surviving;
    }
    Ok(json!({"processed": sources.len(), "process": name, "sources": sources, "clips": clips}))
}

fn continuous_tracks(
    s: &Session,
    tracks: &[TrackId],
    range: Range,
    replace: bool,
    limit: usize,
    mut budget: usize,
) -> Result<Vec<(TrackId, String)>> {
    let cmd = "audiosuite.process";
    let mut planned = Vec::new();
    for track in tracks.iter().filter_map(|id| s.track(*id)).filter(|t| t.kind == TrackKind::Audio) {
        if !track.clips().iter().any(|clip| clip.is_audio() && clip.range().overlaps(&range)) {
            continue;
        }
        if replace && crate::edit::holds_locked(s, track.id, range) {
            return Err(bad(cmd, crate::edit::LOCKED_IN_RANGE));
        }
        let channels = track.channels().max(1);
        crate::io::refuse_longer(s, cmd, &track.name, "process", range.len(), limit.min(crate::io::render_limit(channels)))?;
        budget = budget
            .checked_sub((range.len() as usize).saturating_mul(channels))
            .ok_or_else(|| bad(cmd, "too much audio to process in one command"))?;
        planned.push((track.id, track.name.clone()));
    }
    if planned.is_empty() {
        return Err(bad(cmd, "select a range containing audio on an audio track"));
    }
    Ok(planned)
}

fn clear_rendered_fades(clip: &mut Clip, clear: bool) {
    if clear {
        clip.fade_in = Default::default();
        clip.fade_out = Default::default();
    }
}

fn render_clip_audio(
    s: &Session,
    track: TrackId,
    clip: &Clip,
    handles: Handles,
    tail: usize,
    render: &impl Fn(Vec<Vec<f32>>) -> Result<Vec<Vec<f32>>>,
) -> Result<Vec<Vec<f32>>> {
    let mut input = render_input(s, track, clip, handles, tail == 0);
    if tail == 0 {
        return render(input);
    }
    let frames = input.first().map_or(0, Vec::len);
    for channel in &mut input {
        channel.resize(channel.len() + tail, 0.0);
    }
    let mut output = render(input)?;
    trim_rendered_tail(&mut output, frames);
    Ok(output)
}

fn render_input(s: &Session, track: TrackId, clip: &Clip, handles: Handles, editable_fades: bool) -> Vec<Vec<f32>> {
    let mut tmp = s.clone();
    let span = handles.span(clip);
    let mut input = clip.clone();
    // Tails need the fade at its original edge as input to the effect.
    clear_rendered_fades(&mut input, editable_fades);
    input.gain_db = 0.0;
    input.gain_env.clear();
    if handles.before > 0 {
        input.trim_start_to(span.start);
    }
    if handles.after > 0 {
        input.trim_end_to(span.end);
    }
    if let Some(pl) = tmp.track_mut(track).and_then(|t| t.playlist_mut()) {
        pl.clips.clear();
        pl.clips.push(input);
    }
    soundcraft_mix::render_clips(&tmp, track, span)
}

/// Fill `r` on each selected audio track with a new clip from the generator `name`, over
/// whatever was there, like Pro Tools' Signal Generator.
fn generate(e: &mut Engine, p: &Value, name: &str, params: &[(String, f32)], r: Range, use_in_playlist: bool, mut budget: usize) -> Result<Value> {
    let sr = e.session().sample_rate;
    let tracks = tracks_param(e, "audiosuite.process", p)?;
    // Refuse before generating anything, rather than cut the clip short.
    for t in tracks.iter().filter_map(|t| e.session().track(*t)).filter(|t| t.kind == TrackKind::Audio) {
        let channels = t.channels().max(1);
        crate::io::refuse_longer(e.session(), "audiosuite.process", &t.name, "generate on", r.len(), crate::io::render_limit(channels))?;
        // Each track keeps its generated buffer for the life of the command (and undo holds it), so
        // cap the total samples generated across tracks, not just each one.
        let frames = usize::try_from(r.len()).unwrap_or(0).min(crate::io::render_limit(channels));
        budget = budget
            .checked_sub(frames.saturating_mul(channels))
            .ok_or_else(|| bad("audiosuite.process", "too much audio to generate in one command"))?;
    }
    let mut clips = Vec::new();
    let mut sources = Vec::new();
    for track in tracks {
        let Some(t) = e.session().track(track).filter(|t| t.kind == TrackKind::Audio) else { continue };
        let channels = t.channels().max(1);
        let frames = usize::try_from(r.len()).unwrap_or(0).min(crate::io::render_limit(channels));
        let clip_name = format!("{}-{}", t.name, short(name));
        let mut audio = vec![vec![0.0; frames]; channels];
        apply(name, params, &mut audio, sr.as_f64() as f32)?;
        let s = e.session_mut();
        let src = crate::io::add_source(s, &clip_name, AudioBuffer { sample_rate: sr.hz(), channels: audio }, None, FileFormat::Wav);
        sources.push(src);
        if use_in_playlist {
            let id = s.new_clip_id();
            crate::edit::place_clip(s, track, Clip::audio(id, &clip_name, src, 0, r.start, i64::try_from(frames).unwrap_or(0)));
            clips.push(id.0);
        }
    }
    if sources.is_empty() {
        return Err(bad("audiosuite.process", "select an audio track to generate on"));
    }
    if use_in_playlist {
        Ok(json!({"processed": clips.len(), "process": name, "clips": clips}))
    } else {
        Ok(json!({"processed": sources.len(), "process": name, "sources": sources}))
    }
}

/// Run plugin `id` with `params` over `audio`, in place.
fn apply(id: &str, params: &[(String, f32)], audio: &mut [Vec<f32>], srf: f32) -> Result<()> {
    let Some(mut pl) = soundcraft_dsp::create(id) else { return Err(bad("audiosuite.process", format!("cannot create `{id}`"))) };
    pl.prepare(srf, 1024, audio.len().max(1));
    for (k, v) in params {
        pl.set_param(k, *v);
    }
    soundcraft_dsp::offline::apply_plugin(audio, pl.as_mut(), srf);
    Ok(())
}

fn apply_hosted(id: &str, params: &[(String, f32)], audio: &[Vec<f32>], rate: f32) -> Result<Vec<Vec<f32>>> {
    let err = |reason: &str| bad("audiosuite.process", format!("`{id}`: {reason}"));
    let mut plugin = if id.starts_with(soundcraft_clap_host::ID_PREFIX) {
        soundcraft_clap_host::instantiate(id).map_err(|cause| err(&cause.to_string()))?
    } else if id.starts_with(soundcraft_vst3_host::ID_PREFIX) {
        soundcraft_vst3_host::instantiate(id).map_err(|cause| err(&cause.to_string()))?
    } else {
        return Err(err("Audio Units are unavailable for offline effects"));
    };
    if plugin.info().is_instrument {
        return Err(err("offline processing requires an audio effect"));
    }
    for (param, _) in params {
        if plugin.info().param(param).is_none() {
            return Err(err(&format!("unknown parameter `{param}`")));
        }
    }
    soundcraft_dsp::offline::render_hosted_effect(audio, plugin.as_mut(), params, rate, soundcraft_model::MAX_DELAY_COMPENSATION_SAMPLES as usize)
        .map_err(err)
}

fn short(n: &str) -> String {
    let s: String = n.split('_').map(|w| w.chars().take(4).collect::<String>()).collect::<Vec<_>>().join("");
    s.chars().take(8).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_audio::AudioBuffer;
    use soundcraft_model::{ChannelFormat, Session, TrackKind};

    fn gained_clip() -> (crate::Engine, soundcraft_model::ClipId) {
        let mut s = Session::default();
        let t = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Tone"));
        let buf = AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.5; 64]] };
        let src = crate::io::add_source(&mut s, "tone", buf, None, FileFormat::Wav);
        let id = s.new_clip_id();
        let mut c = Clip::audio(id, "tone", src, 0, 0, 64);
        c.gain_db = -6.0;
        c.gain_env = vec![(0, 0.0), (32, -12.0)];
        crate::edit::place_clip(&mut s, t, c);
        s.edit.selected_clips = vec![id];
        (crate::Engine::new(s), id)
    }

    #[test]
    fn unavailable_hosted_plugins_are_refused_with_the_reason() {
        let (mut e, id) = gained_clip();
        for plugin in ["clap:com.example.reverb", "vst3:00112233445566778899AABBCCDDEEFF", "au:aufx:dely:appl"] {
            let err = e.execute("audiosuite.process", &json!({"process": plugin, "clips": [id.0]})).unwrap_err().to_string();
            assert!(err.contains(plugin), "{plugin}: {err}");
            assert!(err.contains("plugin") || err.contains("offline effects"), "{err}");
        }
    }

    #[test]
    fn invert_and_duplicate_keep_clip_gain() {
        let (mut e, id) = gained_clip();
        e.execute("audiosuite.process", &json!({"process": "invert", "clips": [id.0]})).unwrap();
        let c = e.session().tracks[0].clips()[0].clone();
        assert!((c.gain_db + 6.0).abs() < 1e-6, "{}", c.gain_db);
        assert_eq!(c.gain_env, vec![(0, 0.0), (32, -12.0)]);
        let sample = e.session().pool.get(c.source().unwrap()).unwrap().buffer.channels[0][0];
        assert!((sample + 0.5).abs() < 1e-3, "invert flips the file and leaves the gain on the clip, got {sample}");

        let (mut e, id) = gained_clip();
        e.execute("audiosuite.process", &json!({"process": "duplicate", "clips": [id.0]})).unwrap();
        let c = e.session().tracks[0].clips()[0].clone();
        assert!((c.gain_db + 6.0).abs() < 1e-6, "{}", c.gain_db);
        assert_eq!(c.gain_env, vec![(0, 0.0), (32, -12.0)]);
        let sample = e.session().pool.get(c.source().unwrap()).unwrap().buffer.channels[0][0];
        assert!((sample - 0.5).abs() < 1e-3, "duplicate keeps the file level and the clip gain, got {sample}");
    }

    #[test]
    fn reverse_swaps_asymmetric_handles_around_the_same_visible_clip() {
        let mut s = Session::default();
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Reverse"));
        let input: Vec<_> = (0..720).map(|i| i as f32 / 720.0).collect();
        let buf = AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![input.clone()] };
        let source = crate::io::add_source(&mut s, "Asymmetric source", buf, None, FileFormat::Wav);
        let clip = Clip::audio(s.new_clip_id(), "Interior", source, 100, 1_000, 240);
        let id = clip.id;
        crate::edit::place_clip(&mut s, track, clip.clone());
        let mut e = Engine::new(s);
        let before = e.session_arc();
        let unsupported = json!({"process": "speed_ramp", "clip": id.0, "handle_seconds": 0.005});
        assert!(e.execute("audiosuite.process", &unsupported).is_err());
        assert_eq!(e.session(), before.as_ref());
        e.execute("audiosuite.process", &json!({"process": "reverse", "clip": id.0, "handle_seconds": 0.005})).unwrap();
        let s = e.session();
        let result = s.find_clip(id).unwrap().1;
        assert_eq!(result.range(), clip.range());
        assert_eq!(result.source_offset(), 240);
        assert_eq!(s.pool.get(result.source().unwrap()).unwrap().buffer.channels[0], input[..580].iter().rev().copied().collect::<Vec<_>>());
        assert_eq!(soundcraft_mix::render_clips(s, track, clip.range())[0], input[100..340].iter().rev().copied().collect::<Vec<_>>());
    }

    #[test]
    fn shortening_process_clamps_fades_to_the_new_length() {
        let (mut e, id) = gained_clip();
        {
            let c = e.session_mut().find_clip_mut(id).unwrap();
            c.fade_in.len = 60;
            c.fade_out.len = 40;
        }
        e.execute("audiosuite.process", &json!({"process": "time_stretch", "params": {"ratio": 0.25}, "clips": [id.0]})).unwrap();
        let c = e.session().tracks[0].clips()[0].clone();
        assert!(c.length < 64, "{}", c.length);
        assert!(c.fade_in.len <= c.length, "fade in {} > length {}", c.fade_in.len, c.length);
        assert_eq!(c.fade_out.len, 40.min(c.length));
    }

    #[test]
    fn processed_clip_does_not_keep_the_stretch_it_baked() {
        for stretch in [0.5, 2.0] {
            for process in ["invert", "duplicate"] {
                let (mut e, id) = gained_clip();
                e.session_mut().find_clip_mut(id).unwrap().stretch = stretch;
                e.execute("audiosuite.process", &json!({"process": process, "clips": [id.0]})).unwrap();
                let c = e.session().tracks[0].clips()[0].clone();
                let frames = e.session().pool.get(c.source().unwrap()).unwrap().buffer.channels[0].len();
                assert_eq!(c.stretch, 1.0, "{process} at {stretch}");
                assert_eq!(c.length, i64::try_from(frames).unwrap(), "{process} at {stretch}");
            }
        }
    }

    #[test]
    fn speed_ramp_ramps_the_speed_and_extend_lengthens_the_clip() {
        // A mono clip at 480 whose samples rise from 0 to 1, so each output sample shows where it was read.
        let run = |params: Value| {
            let mut s = Session::default();
            let t = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Ramp"));
            let buf = AudioBuffer { sample_rate: 48_000, channels: vec![(0..4800).map(|i| i as f32 / 4800.0).collect()] };
            let src = crate::io::add_source(&mut s, "ramp", buf, None, FileFormat::Wav);
            let id = s.new_clip_id();
            crate::edit::place_clip(&mut s, t, Clip::audio(id, "ramp", src, 0, 480, 4800));
            let mut e = crate::Engine::new(s);
            e.execute("audiosuite.process", &json!({"process": "speed_ramp", "params": params, "clips": [id.0]})).unwrap();
            let c = e.session().tracks[0].clips()[0].clone();
            let audio = e.session().pool.get(c.source().unwrap()).unwrap().buffer.channels[0].clone();
            (c.start, c.length, c.name, audio)
        };
        // The defaults: Slow Down, Fit To, Fades On. Halfway through, the read position is 11/16 of the
        // way through the first two thirds, and the gain is the speed there, 3/4.
        let (start, length, name, audio) = run(json!({}));
        assert_eq!((start, length, name.as_str()), (480, 4800, "ramp-speeramp"));
        let want = (2.0 / 3.0 * 11.0 / 16.0) * 0.75;
        assert!((audio[2400] - want).abs() < 2e-3, "slow down halfway: got {}, want {want}", audio[2400]);
        assert!(audio[4790].abs() < 0.01, "the fade-out ends near silence, got {}", audio[4790]);
        // Speed Up with Extend and no fades: all of the clip is played over 150 % of its length, and the
        // clip still starts at 480.
        let (start, length, _, audio) = run(json!({"change": 1, "selection": 1, "fades": 0}));
        assert_eq!((start, length), (480, 7200));
        assert!((audio[3600] - 5.0 / 16.0).abs() < 2e-3, "speed up halfway: got {}", audio[3600]);
        let r = 1.0 - 7100.0 / 7200.0;
        let want = 1.0 - (3.0 * r - r * r * r) / 2.0;
        assert!((audio[7100] - want).abs() < 2e-3, "speed up near the end: got {}, want {want}", audio[7100]);
    }

    #[test]
    fn signal_generator_fills_the_selection_with_a_clip() {
        let (mut e, _) = gained_clip();
        let tone = e.session().tracks[0].id;
        let t = e.session_mut().add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Empty"));
        e.execute("edit.select", &json!({"tracks": [t.0], "start": 48_000, "end": 96_000})).unwrap();
        assert!(matches!(e.execute("audiosuite.process", &json!({"process": "normalize"})), Err(crate::EngineError::BadParams(..))));

        let generator = json!({"process": "signal_generator", "params": {"freq": 440.0, "level": -6.0}});
        assert_eq!(e.execute("audiosuite.process", &generator).unwrap()["processed"], 1);
        let c = e.session().tracks[1].clips()[0].clone();
        assert_eq!((c.start, c.length), (48_000, 48_000));
        let buf = &e.session().pool.get(c.source().unwrap()).unwrap().buffer;
        assert_eq!(buf.channels.len(), 2);
        let peak = buf.channels[1].iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!((peak - 0.5).abs() < 0.01, "-6 dB sine peaks near 0.5, got {peak}");

        // Over existing audio it replaces just the selection.
        e.execute("edit.select", &json!({"tracks": [tone.0], "start": 32, "end": 96})).unwrap();
        e.execute("audiosuite.process", &generator).unwrap();
        let ranges: Vec<_> = e.session().tracks[0].clips().iter().map(|c| (c.start, c.length)).collect();
        assert_eq!(ranges, vec![(0, 32), (32, 64)]);
    }

    #[test]
    fn a_source_only_generator_leaves_audio_under_the_selection_intact() {
        let (mut e, id) = gained_clip();
        let track = e.session().find_clip(id).unwrap().0;
        let before = e.session_arc();
        let args = json!({
            "process": "signal_generator", "tracks": [track.0], "start": 16, "end": 4_816,
            "params": {"freq": 440.0, "level": -6.0}, "use_in_playlist": false,
        });
        let result = e.execute("audiosuite.process", &args).unwrap();
        assert_eq!(result["processed"], 1);
        let source = soundcraft_model::SourceId(result["sources"][0].as_u64().unwrap());
        let s = e.session();
        assert_eq!(s.tracks, before.tracks);
        assert_eq!(s.edit, before.edit);
        let audio = s.pool.get(source).unwrap();
        assert_eq!(audio.frames(), 4_800);
        assert!((soundcraft_dsp::offline::peak(&audio.buffer.channels) - 0.5).abs() < 0.01);
        assert!(e.undo());
        assert_eq!(e.session(), before.as_ref());
    }

    #[test]
    fn continuous_output_refuses_to_replace_locked_audio_but_can_render_it_to_the_clip_list() {
        let (mut e, clip) = gained_clip();
        let track = e.session().find_clip(clip).unwrap().0;
        e.session_mut().find_clip_mut(clip).unwrap().edit_locked = true;
        let before = e.session_arc();
        let args = json!({"process": "invert", "continuous": true, "tracks": [track.0], "start": 0, "end": 128});
        let error = e.execute("audiosuite.process", &args).unwrap_err();
        assert!(error.to_string().contains(crate::edit::LOCKED_IN_RANGE));
        assert_eq!(e.session(), before.as_ref());
        let mut args = args;
        args["use_in_playlist"] = json!(false);
        let result = e.execute("audiosuite.process", &args).unwrap();
        assert_eq!(result["processed"], 1);
        let source = soundcraft_model::SourceId(result["sources"][0].as_u64().unwrap());
        assert_eq!(e.session().pool.get(source).unwrap().frames(), 128);
        assert_eq!(e.session().tracks, before.tracks);
    }

    #[test]
    fn duplicate_track_ids_generate_once_not_per_listing() {
        let mut e = Engine::new(Session::default());
        let t = e.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Tone"));
        e.execute("edit.select", &json!({"tracks": [t.0], "start": 0, "end": 4800})).unwrap();
        // The same track eight times over: it must generate once, not eight times (#896).
        let out = e
            .execute(
                "audiosuite.process",
                &json!({"process": "signal_generator", "tracks": [t.0, t.0, t.0, t.0, t.0, t.0, t.0, t.0], "params": {"freq": 440.0}}),
            )
            .unwrap();
        assert_eq!(out["processed"], 1);
        assert_eq!(e.session().tracks[0].clips().len(), 1, "one clip, not one per duplicate listing");
    }

    #[test]
    fn a_clip_listed_twice_is_processed_once() {
        let (mut e, id) = gained_clip();
        let out =
            e.execute("audiosuite.process", &json!({"process": "time_stretch", "params": {"ratio": 4.0}, "clips": [id.0, id.0, id.0]})).unwrap();
        assert_eq!(out["processed"], 1);
        let c = e.session().tracks[0].clips()[0].clone();
        assert!(c.length <= 64 * 4 + 64, "stretched once, not compounded: {}", c.length);
        assert_eq!(e.session().sources.len(), 2, "one new source, not one per listing");
    }

    #[test]
    fn process_refuses_a_total_budget_across_clips() {
        let mut s = Session::default();
        let t = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Tone"));
        let buf = AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.5; 64]] };
        let src = crate::io::add_source(&mut s, "tone", buf, None, FileFormat::Wav);
        // Three clips each within the per-clip limit whose results together exceed the budget.
        let len = (soundcraft_mix::MAX_RENDER_SAMPLES / 3 + 1) as i64;
        let ids: Vec<u64> = (0..3)
            .map(|k| {
                let id = s.new_clip_id();
                crate::edit::place_clip(&mut s, t, Clip::audio(id, "tone", src, 0, k * len, len));
                id.0
            })
            .collect();
        let mut e = crate::Engine::new(s);
        let before = serde_json::to_value(e.session()).unwrap();
        let out = e.execute("audiosuite.process", &json!({"process": "reverse", "clips": ids}));
        let ok = matches!(out, Err(crate::EngineError::BadParams(_, ref m)) if m.contains("too much audio"));
        assert!(ok, "three clips over budget, but got: {out:?}");
        assert_eq!(serde_json::to_value(e.session()).unwrap(), before, "refused before processing anything");
    }

    #[test]
    fn generate_refuses_a_total_budget_across_tracks() {
        let mut e = Engine::new(Session::default());
        // Two tracks each near the per-track limit: the second would push the total past the budget.
        for n in 0..2 {
            e.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some(&format!("T{n}")));
        }
        let t: Vec<_> = e.session().tracks.iter().map(|t| t.id.0).collect();
        // Select both tracks so signal_generator targets them.
        e.execute("edit.select", &json!({"tracks": [t[0], t[1]], "start": 0, "end": 4800})).unwrap();
        e.execute("audiosuite.process", &serde_json::json!({"process": "signal_generator", "track": t[0], "params": {"freq": 440.0}})).unwrap();
        assert_eq!(e.session().tracks[0].clips().len(), 1, "one track generates one clip");
        // Two distinct tracks over the total budget are refused (MAX_RENDER_SAMPLES is f32 samples
        // across all channels; a single track over the limit is already refused per-track).
        let len = (soundcraft_mix::MAX_RENDER_SAMPLES as i64) / 3 * 2;
        let out = e.execute(
            "audiosuite.process",
            &serde_json::json!({"process": "signal_generator", "tracks": [t[0], t[1]], "params": {"freq": 440.0}, "start": 0, "end": len}),
        );
        let ok = matches!(out, Err(crate::EngineError::BadParams(_, ref m)) if m.contains("too much audio"));
        assert!(ok, "two tracks over budget, but got: {out:?}");
    }
}
