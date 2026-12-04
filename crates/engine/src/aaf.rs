//! AAF boundary: the reusable interchange crate constructs the source document, then this module
//! verifies and decodes media and maps new tracks into the destination as one undoable edit.
mod export;
mod omf;
mod omf_bento;
mod render_fades;
mod translation_report;

pub use soundcraft_interchange::aaf::EffectMedia;
use translation_report::TranslationReport;
pub(crate) use translation_report::save as save_translation_report;

pub(crate) use export::{ExportFormat, ExportOptions, LinkedAudio, write_export};
pub(crate) use omf::import_omf;

use crate::{EngineError, Result};
use serde_json::{Value, json};
use soundcraft_interchange::{
    ImportError, ImportMarker, LinkedChannel, Media, Plan,
    aaf::{Essence, embedded_key},
    build_session,
};
use soundcraft_model::{ClipContent, ClipId, MarkerId, MarkerKind, MemoryLocation, Session, SourceAudio, SourceId, TrackId};
use soundcraft_time::MAX_POSITION;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::Arc,
};

const MAX_AAF_SAMPLES: u64 = 1 << 27;

fn bad(message: impl Into<String>) -> EngineError {
    EngineError::Io(message.into())
}

pub(crate) fn effect_media(params: &Value) -> Result<EffectMedia> {
    params.get("effect_media").map_or(Ok(EffectMedia::default()), |value| {
        value.as_str().and_then(EffectMedia::parse).ok_or_else(|| bad("`effect_media` must be supported, original or rendered"))
    })
}

pub fn preview(path: &str, media_dir: Option<&str>, composition: Option<&str>) -> Result<Value> {
    preview_with_effect_media(path, media_dir, composition, EffectMedia::default())
}

pub(crate) fn preview_with_effect_media(path: &str, media_dir: Option<&str>, composition: Option<&str>, effect_media: EffectMedia) -> Result<Value> {
    let parsed = crate::io::read_aaf_plan(path, media_dir, composition, effect_media, &HashSet::new(), |_, _| Ok(()))?;
    let marker_count = parsed.markers.len();
    let volume_tracks = parsed.tracks.iter().filter(|track| !track.volume.is_empty()).count();
    let embedded_sources = parsed.sources.iter().filter(|source| embedded_key(&source.path).is_some()).count();
    let translation_report = TranslationReport::new(&parsed.name, parsed.sample_rate, &parsed.warnings, &parsed.skipped_edits, 0)?;
    let plan = serde_json::to_value(&parsed).map_err(|error| bad(error.to_string()))?;
    let built = build_session(parsed).map_err(|e| bad(e.to_string()))?;
    let s = built.session;
    let tracks: Vec<_> = s
        .tracks
        .iter()
        .enumerate()
        .map(|(index, t)| json!({"index": index, "name": t.name, "channels": t.channels(), "clips": t.clips().len()}))
        .collect();
    Ok(json!({"plan": plan, "name": s.name, "sample_rate": s.sample_rate.hz(), "frame_rate": s.frame_rate.label(),
        "timecode_start": s.timecode_start, "start_timecode": s.format_position(0, soundcraft_time::TimeFormat::Timecode),
        "sources": s.sources.len(), "embedded_sources": embedded_sources, "markers": marker_count, "volume_tracks": volume_tracks, "tracks": tracks, "warnings": built.report.warnings, "translation_report": translation_report}))
}

/// No destination mutation until all options, times and decoded source files have been checked.
/// Each source comes from the checked AAF or from a file inside the linked media folder.
pub fn import_into(destination: &Session, params: &Value) -> Result<(Session, Value)> {
    let plan_value = params.get("plan").ok_or_else(|| bad("`plan` from file.preview_aaf is required"))?;
    let mut plan: Plan = serde_json::from_value(plan_value.clone()).map_err(|e| bad(e.to_string()))?;
    let import_markers =
        params.get("import_markers").map_or(Ok(false), |value| value.as_bool().ok_or_else(|| bad("import_markers must be a boolean")))?;
    effect_media(params)?;
    let volume = params
        .get("import_volume_automation")
        .map_or(Ok(false), |value| value.as_bool().ok_or_else(|| bad("`import_volume_automation` must be a boolean")))?;
    if !volume {
        for track in &mut plan.tracks {
            track.volume.clear();
        }
    }
    let markers = if import_markers { std::mem::take(&mut plan.markers) } else { Vec::new() };
    // The plan comes from the caller, so its media is confined again here, not only at analysis.
    let indices = params.get("selected").and_then(Value::as_array).ok_or_else(|| bad("`selected` track indices required"))?;
    let mut selected = HashSet::new();
    for v in indices {
        let n =
            v.as_u64().and_then(|n| usize::try_from(n).ok()).filter(|n| *n < plan.tracks.len()).ok_or_else(|| bad("invalid source track index"))?;
        if !selected.insert(n) {
            return Err(bad("duplicate source track selection"));
        }
    }
    if selected.is_empty() && markers.is_empty() {
        return Err(bad("select at least one source track or choose timeline markers"));
    }
    let mut i = 0;
    plan.tracks.retain(|_| {
        let keep = selected.contains(&i);
        i += 1;
        keep
    });
    let used: HashSet<String> = plan.tracks.iter().flat_map(|t| t.clips.iter().map(|c| c.source.clone())).collect();
    plan.sources.retain(|s| used.contains(&s.key));
    let mut skipped_edits = std::mem::take(&mut plan.skipped_edits);
    skipped_edits.retain(|edit| selected.contains(&edit.track_index));
    let empty = empty_destination(destination);
    if !empty {
        plan.sample_rate = destination.sample_rate.hz();
    }
    let original_media = plan.sources.clone();
    let built = build_session(plan).map_err(|e| bad(e.to_string()))?;
    let mut incoming = built.session;
    let media = params.get("media").and_then(Value::as_str).unwrap_or("copy");
    if media != "copy" {
        return Err(bad("only full-source copy is supported; external linking is not preserved by Save Session"));
    }
    let mapping = params.get("mapping").and_then(Value::as_str).unwrap_or("absolute");
    if !matches!(mapping, "absolute" | "relative") {
        return Err(bad("mapping must be absolute or relative"));
    }
    let offset = match params.get("offset_samples") {
        None => 0,
        Some(v) => v.as_i64().filter(|n| n.abs_diff(0) <= MAX_POSITION as u64).ok_or_else(|| bad("invalid track offset in samples"))?,
    };
    let origin = if empty { incoming.timecode_start } else { destination.timecode_start };
    let shift = if mapping == "absolute" { incoming.timecode_start.checked_sub(origin) } else { Some(0) }
        .and_then(|n| n.checked_add(offset))
        .ok_or_else(|| bad("time mapping overflow"))?;
    for t in &mut incoming.tracks {
        for c in &mut t.playlist_mut().ok_or_else(|| bad("source playlist missing"))?.clips {
            c.start = c
                .start
                .checked_add(shift)
                .filter(|n| *n >= 0 && *n <= MAX_POSITION)
                .ok_or_else(|| bad("mapped clip precedes session start or exceeds time limit; choose relative mapping or another offset"))?;
            if c.start.checked_add(c.length).is_none_or(|n| n > MAX_POSITION) {
                return Err(bad("mapped end exceeds time limit"));
            }
        }
    }
    for point in incoming.tracks.iter_mut().flat_map(|track| &mut track.automation).flat_map(|lane| &mut lane.points) {
        point.at = point
            .at
            .checked_add(shift)
            .filter(|at| (0..=MAX_POSITION).contains(at))
            .ok_or_else(|| bad("mapped volume automation is outside the session timeline"))?;
    }
    let translation_report = TranslationReport::new(&incoming.name, incoming.sample_rate.hz(), &built.report.warnings, &skipped_edits, shift)?;
    load_media(&mut incoming, params, original_media)?;
    let (mut target, track_ids, sources) = append_audio_tracks(destination, incoming)?;
    let markers = append_markers(&mut target, markers, shift)?;
    let first_clip = target.tracks.iter().filter(|t| track_ids.contains(&t.id)).flat_map(|t| t.clips()).map(|c| c.start).min();
    let report = json!({"first_clip_sample":first_clip,"tracks":track_ids,"sources":sources,"markers":markers,"warnings":built.report.warnings,"handles":built.report.handles,"mapping":mapping,"shift_samples":shift,"media":media,"translation_report":translation_report});
    Ok((target, report))
}

fn empty_destination(destination: &Session) -> bool {
    destination.tracks.is_empty() && destination.sources.is_empty() && destination.markers.is_empty()
}

fn append_markers(target: &mut Session, markers: Vec<ImportMarker>, shift: i64) -> Result<Vec<MarkerId>> {
    if markers.len() > soundcraft_interchange::aaf::MAX_ITEMS {
        return Err(bad("Too many AAF markers"));
    }
    let rate = target.sample_rate.hz();
    let position = |time: soundcraft_interchange::Rational| {
        time.samples(rate)
            .map_err(|error| bad(error.to_string()))?
            .checked_add(shift)
            .filter(|sample| (0..=MAX_POSITION).contains(sample))
            .ok_or_else(|| bad("Mapped AAF marker lies outside the session"))
    };
    let mut number = target.markers.iter().map(|marker| marker.number).max().unwrap_or(0);
    let mut inserted = Vec::with_capacity(markers.len());
    for marker in markers {
        if marker.name.is_empty() || marker.name.chars().count() > soundcraft_model::MAX_NAME_CHARS || marker.comment.chars().count() > 4096 {
            return Err(bad("Invalid AAF marker name or comment"));
        }
        let start = position(marker.start)?;
        let end = position(marker.end)?;
        if end < start {
            return Err(bad("An AAF marker ends before its start"));
        }
        number = number.checked_add(1).ok_or_else(|| bad("No marker numbers remain"))?;
        let id = MarkerId(target.alloc());
        target.markers.push(MemoryLocation {
            id,
            number,
            name: marker.name,
            kind: if end == start { MarkerKind::Marker } else { MarkerKind::Selection },
            start,
            end,
            comments: marker.comment,
            color: None,
            ruler: 1,
            track: None,
        });
        inserted.push(id);
    }
    if !inserted.is_empty() {
        target.markers.sort_by_key(|marker| marker.start);
    }
    Ok(inserted)
}

fn append_audio_tracks(destination: &Session, incoming: Session) -> Result<(Session, Vec<TrackId>, usize)> {
    let mut target = destination.clone();
    if empty_destination(destination) {
        target.sample_rate = incoming.sample_rate;
        target.frame_rate = incoming.frame_rate;
        target.timecode_start = incoming.timecode_start;
        if target.name == "Untitled" {
            target.name = incoming.name.clone();
        }
    }
    let mut source_ids = HashMap::new();
    for mut src in incoming.sources {
        let old = src.id;
        src.id = SourceId(target.alloc());
        let audio = incoming.pool.get(old).ok_or_else(|| bad("decoded media missing"))?.clone();
        target.pool.insert(src.id, audio);
        source_ids.insert(old, src.id);
        // Save writes the whole decoded source into the destination Audio Files folder.
        src.unsaved = true;
        target.sources.push(src);
    }
    let mut track_ids = Vec::new();
    for mut track in incoming.tracks {
        track.id = TrackId(target.alloc());
        track.name = target.unique_track_name(&track.name);
        let name = track.name.clone();
        for playlist in &mut track.playlists {
            playlist.name = name.clone();
            for clip in &mut playlist.clips {
                clip.id = ClipId(target.alloc());
                if let ClipContent::Audio { source, .. } = &mut clip.content {
                    *source = *source_ids.get(source).ok_or_else(|| bad("source mapping missing"))?;
                }
            }
        }
        track_ids.push(track.id);
        target.tracks.push(track);
    }
    Ok((target, track_ids, source_ids.len()))
}

fn load_media(session: &mut Session, params: &Value, original_media: Vec<Media>) -> Result<()> {
    let aaf_path = params.get("path").and_then(Value::as_str);
    let explicit_folder = params.get("media_dir").and_then(Value::as_str).filter(|dir| !dir.is_empty());
    let folder = explicit_folder
        .map(Path::new)
        .or_else(|| aaf_path.map(|path| Path::new(path).parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."))));
    let mut total_samples = 0u64;
    for (source, original) in session.sources.iter().zip(&original_media) {
        let original_samples = original
            .linked_channels
            .as_ref()
            .map_or_else(|| original.frames.saturating_mul(u64::from(original.channels)), |pair| pair[0].frames.saturating_add(pair[1].frames));
        total_samples = total_samples.saturating_add(source.frames.saturating_mul(u64::from(source.channels)));
        if original_samples.max(total_samples) > MAX_AAF_SAMPLES {
            return Err(bad("selected media exceeds the decoded import memory limit (512 MiB)"));
        }
    }
    let mut pcm = read_embedded(session, params, &original_media, explicit_folder)?;
    for (source, original) in session.sources.iter_mut().zip(original_media) {
        let converted = if embedded_key(&source.path).is_some() {
            let samples = pcm.remove(&original.key).ok_or_else(|| bad("Referenced embedded PCM was not read"))?;
            source.path = format!("{}.wav", crate::io::sanitize_name(&source.name));
            samples
        } else {
            let folder = folder.ok_or_else(|| bad("`media_dir` used for file.preview_aaf is required"))?;
            crate::file_access::check_read(folder).map_err(EngineError::Io)?;
            let buffer = if let Some(pair) = &original.linked_channels {
                source.path = format!("{}.wav", crate::io::sanitize_name(&source.name));
                read_split_channels(&original, pair, folder)?
            } else {
                read_linked(&source.path, media_properties(&original), folder)?
            };
            convert_audio(buffer, source.sample_rate)?
        };
        if converted.frames() as u64 != source.frames {
            return Err(bad(format!("converted media length does not match the source duration: {}", source.path)));
        }
        session.pool.insert(source.id, Arc::new(SourceAudio::new(converted)));
    }
    Ok(())
}

fn read_embedded(
    session: &Session,
    params: &Value,
    original_media: &[Media],
    folder: Option<&str>,
) -> Result<HashMap<String, craft_audio::AudioBuffer>> {
    let embedded: HashMap<_, _> =
        original_media.iter().filter(|source| embedded_key(&source.path).is_some()).map(|source| (source.key.as_str(), source)).collect();
    if embedded.is_empty() {
        return Ok(HashMap::new());
    }
    let path = params.get("path").and_then(Value::as_str).ok_or_else(|| bad("`path` to the AAF is required for embedded PCM"))?;
    let keys = embedded.keys().map(|key| (*key).to_owned()).collect();
    let rate = session.sample_rate.hz();
    let mut converted = HashMap::new();
    crate::io::read_aaf_plan(path, folder, params.get("composition").and_then(Value::as_str), effect_media(params)?, &keys, |media, essence| {
        let original = embedded.get(media.key.as_str()).ok_or_else(|| ImportError("unexpected embedded PCM source".into()))?;
        if media.path != original.path || media_properties(media) != media_properties(original) {
            return Err(ImportError("embedded PCM changed since analysis".into()));
        }
        let bytes = match essence {
            Essence::Wave(wave) => wave,
            Essence::Pcm { data, bits } => craft_audio::essence_pcm::wav_file(&data, media.channels, media.sample_rate, bits),
        };
        let (_, buffer) = craft_audio::decode(&bytes, Some("wav")).map_err(|error| ImportError(error.to_string()))?;
        if (buffer.sample_rate, buffer.channels.len(), buffer.frames() as u64) != (media.sample_rate, usize::from(media.channels), media.frames) {
            return Err(ImportError("decoded embedded PCM differs from the AAF descriptor".into()));
        }
        let buffer = convert_audio(buffer, rate).map_err(|error| ImportError(error.to_string()))?;
        converted.insert(media.key.clone(), buffer);
        Ok(())
    })?;
    Ok(converted)
}

fn media_properties(media: &Media) -> (u32, u16, u64) {
    (media.sample_rate, media.channels, media.frames)
}

fn read_split_channels(original: &Media, pair: &[LinkedChannel; 2], folder: &Path) -> Result<craft_audio::AudioBuffer> {
    if original.channels != 2 {
        return Err(bad("A split-channel source requires two output channels"));
    }
    let mut channels = Vec::with_capacity(2);
    for leg in pair {
        let end = leg.start.checked_add(original.frames).filter(|end| *end <= leg.frames).ok_or_else(|| bad("Invalid split-channel media range"))?;
        let buffer = read_linked(&leg.path, (original.sample_rate, 1, leg.frames), folder)?;
        let samples = buffer
            .channels
            .first()
            .and_then(|samples| samples.get(leg.start as usize..end as usize))
            .ok_or_else(|| bad("Decoded split-channel media does not cover the requested range"))?;
        channels.push(samples.to_vec());
    }
    Ok(craft_audio::AudioBuffer { sample_rate: original.sample_rate, channels })
}

fn read_linked(source_path: &str, expected: (u32, u16, u64), folder: &Path) -> Result<craft_audio::AudioBuffer> {
    let path = Path::new(source_path);
    if !path.is_absolute() {
        return Err(bad("source paths must be absolute"));
    }
    crate::io::check_in_media_dir(path, folder)?;
    let bytes = crate::io::read_interchange_file(path, 512 * 1024 * 1024)?;
    let info = craft_audio::probe(&bytes, Some("wav")).map_err(|error| bad(error.to_string()))?;
    if (info.sample_rate, info.channels, info.frames) != expected || soundcraft_model::FileFormat::of(&info) != soundcraft_model::FileFormat::Wav {
        return Err(bad(format!("media changed since analysis: {source_path}")));
    }
    let (_, buffer) = craft_audio::decode(&bytes, Some("wav")).map_err(|error| bad(error.to_string()))?;
    Ok(buffer)
}

fn convert_audio(buffer: craft_audio::AudioBuffer, sample_rate: u32) -> Result<craft_audio::AudioBuffer> {
    crate::io::at_rate(buffer, sample_rate, MAX_AAF_SAMPLES as usize)
        .map_err(|error| bad(error.message("selected media exceeds the decoded import memory limit (512 MiB)")))
}
