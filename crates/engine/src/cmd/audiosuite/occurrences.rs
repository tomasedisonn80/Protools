use super::{AudioBuffer, Clip, ClipContent, ClipId, ClipScope, Engine, FileFormat, Result, Session, Value, bad, json};
use soundcraft_model::SourceId;
use soundcraft_time::Samples;
use std::collections::{HashMap, HashSet};

const COMMAND: &str = "audiosuite.process";

pub(super) fn requested(params: &Value) -> Result<bool> {
    params.get("all_occurrences").map_or(Ok(false), |value| value.as_bool().ok_or_else(|| bad(COMMAND, "all_occurrences must be a boolean")))
}

pub(super) fn validate_options(process: &str, scope: ClipScope, continuous: bool, stereo_pair: bool, replace: bool) -> Result<()> {
    if !super::audio_process_supports_handles(process) || scope != ClipScope::Handles(0) || continuous || stereo_pair || !replace {
        return Err(bad(COMMAND, "all occurrences requires a length-preserving clip render to the playlist without extra handles"));
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Identity {
    source: SourceId,
    offset: Samples,
    length: Samples,
    stretch: u64,
}

impl Identity {
    fn of(clip: &Clip) -> Option<Self> {
        let ClipContent::Audio { source, offset } = clip.content else { return None };
        let stretch = if clip.stretch.is_finite() && clip.stretch > 0.0 { clip.stretch } else { 1.0 };
        Some(Self { source, offset, length: clip.length, stretch: stretch.to_bits() })
    }
}

struct Chosen {
    clips: HashSet<ClipId>,
    exemplars: Vec<(Identity, Clip)>,
}

impl Chosen {
    fn from_selection(e: &Engine, p: &Value) -> Result<Self> {
        let s = e.session();
        let clips: HashSet<_> = if p.get("sources").is_some() && p.get("clip").is_none() && p.get("clips").is_none() {
            HashSet::new()
        } else {
            super::clip_ids_param(e, p).into_iter().collect()
        };
        let mut exemplars = Vec::new();
        let mut identities = HashSet::new();
        let mut add = |clip: &Clip| {
            if let Some(identity) = Identity::of(clip)
                && identities.insert(identity)
            {
                exemplars.push((identity, clip.clone()));
            }
        };
        for clip in s.all_clips().filter(|clip| clips.contains(&clip.id)) {
            add(clip);
        }
        for clip in crate::captured_clips::list(s).filter(|clip| clips.contains(&clip.id)) {
            add(&clip);
        }
        for source in whole_files(s, p, &clips)? {
            let media = s.source(source).ok_or_else(|| bad(COMMAND, format!("no audio file with id {source}")))?;
            let frames = s.pool.get(source).ok_or_else(|| bad(COMMAND, format!("the source for `{}` must be online", media.name)))?.frames();
            add(&Clip::audio(ClipId(0), &media.name, source, 0, 0, frames as Samples));
        }
        if exemplars.is_empty() {
            return Err(bad(COMMAND, "select an audio clip or whole file in the Clip List"));
        }
        Ok(Self { clips, exemplars })
    }
}

fn whole_files(s: &Session, p: &Value, clips: &HashSet<ClipId>) -> Result<Vec<SourceId>> {
    if let Some(sources) = p.get("sources") {
        return serde_json::from_value(sources.clone()).map_err(|_| bad(COMMAND, "sources must be a list of audio source IDs"));
    }
    if clips.is_empty() {
        return Ok(s.edit.selected_sources.clone());
    }
    Ok(Vec::new())
}

pub(super) fn audition_ids(e: &Engine, p: &Value) -> Result<HashSet<ClipId>> {
    let chosen = Chosen::from_selection(e, p)?;
    let s = e.session();
    let active: HashSet<_> = chosen.clips.into_iter().filter(|id| s.find_clip(*id).is_some_and(|(_, clip)| clip.is_audio())).collect();
    if !active.is_empty() {
        return Ok(active);
    }
    let wanted: HashSet<_> = chosen.exemplars.into_iter().map(|(identity, _)| identity).collect();
    Ok(s.tracks
        .iter()
        .flat_map(|track| track.clips())
        .filter(|clip| Identity::of(clip).is_some_and(|id| wanted.contains(&id)))
        .map(|clip| clip.id)
        .collect())
}

pub(super) fn process(
    e: &mut Engine,
    p: &Value,
    effect: &str,
    limit: usize,
    mut budget: usize,
    render: impl Fn(Vec<Vec<f32>>) -> Result<Vec<Vec<f32>>>,
) -> Result<Value> {
    let chosen = Chosen::from_selection(e, p)?;
    let wanted: HashSet<_> = chosen.exemplars.iter().map(|(key, _)| *key).collect();
    let present = validate_occurrences(e.session(), &wanted)?;
    let mut output = Vec::new();
    for (identity, clip) in chosen.exemplars.into_iter().filter(|(key, _)| present.contains(key)) {
        let s = e.session();
        let source = s.pool.get(identity.source).ok_or_else(|| bad(COMMAND, format!("the source for `{}` must be online", clip.name)))?;
        let width = source.buffer.channels.len();
        if width == 0 || source.frames() == 0 {
            return Err(bad(COMMAND, format!("the source for `{}` has no audio", clip.name)));
        }
        crate::io::refuse_longer(s, COMMAND, &clip.name, "process", clip.length, limit.min(crate::io::render_limit(width)))?;
        let frames = usize::try_from(clip.length).unwrap_or(0);
        budget = budget.checked_sub(frames.saturating_mul(width)).ok_or_else(|| bad(COMMAND, "too much audio to process in one command"))?;
        let input =
            source.buffer.channels.iter().map(|channel| soundcraft_mix::render_clip_source_channel(channel, &clip, identity.offset)).collect();
        let channels = render(input)?;
        if frames == 0 || channels.len() != width || channels.iter().any(|channel| channel.len() != frames) {
            return Err(bad(COMMAND, "all-occurrence processing must preserve source width and clip length"));
        }
        let name = format!("{}-{}", clip.name, super::short(effect));
        output.push((identity, name, AudioBuffer { sample_rate: s.sample_rate.hz(), channels }));
    }
    Ok(publish(e.session_mut(), effect, output))
}

fn validate_occurrences(s: &Session, wanted: &HashSet<Identity>) -> Result<HashSet<Identity>> {
    let mut present = HashSet::new();
    for track in &s.tracks {
        for clip in track.playlists.iter().flat_map(|playlist| &playlist.clips) {
            if let Some(identity) = Identity::of(clip).filter(|key| wanted.contains(key)) {
                if track.frozen || clip.edit_locked {
                    return Err(bad(COMMAND, format!("unfreeze or unlock the matching clip `{}` first", clip.name)));
                }
                present.insert(identity);
            }
        }
    }
    if present.is_empty() {
        return Err(bad(COMMAND, "the selected source range has no occurrences on a playlist"));
    }
    Ok(present)
}

fn publish(s: &mut Session, effect: &str, output: Vec<(Identity, String, AudioBuffer)>) -> Value {
    let mut sources = Vec::new();
    let mut replacements = HashMap::new();
    for (identity, name, pcm) in output {
        let source = crate::io::add_source(s, &name, pcm, None, FileFormat::Wav);
        replacements.insert(identity, source);
        sources.push(source);
    }
    let mut clips = Vec::new();
    for clip in s.tracks.iter_mut().flat_map(|track| track.playlists.iter_mut()).flat_map(|pl| pl.clips.iter_mut()) {
        if let Some(source) = Identity::of(clip).and_then(|identity| replacements.get(&identity)) {
            clip.content = ClipContent::Audio { source: *source, offset: 0 };
            clip.stretch = 1.0;
            clips.push(clip.id);
        }
    }
    json!({"processed": clips.len(), "process": effect, "sources": sources, "clips": clips})
}
