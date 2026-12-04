use super::{MAX_AAF_SAMPLES, append_audio_tracks, bad};
use crate::Result;
use craft_aaf::{
    Report,
    model::{CItem, CKind, CTrack, Gain, Source},
    time::TICKS_PER_SECOND,
};
use craft_audio::{AudioBuffer, SampleFormat};
use serde_json::{Value, json};
use soundcraft_interchange::{ImportClip, ImportTrack, Media, Plan, Rational, TimecodeRate, build_session};
use soundcraft_model::{FileFormat, Session, SourceAudio};
use std::{collections::BTreeMap, path::Path, sync::Arc};

const MAX_OMF_BYTES: u64 = 128 * 1024 * 1024;

pub(crate) fn import_omf(destination: &Session, path: &Path, media_dir: Option<&Path>) -> Result<(Session, Value)> {
    if cfg!(target_arch = "wasm32") {
        return Err(bad("OMF import is available in the desktop build"));
    }
    let bytes = crate::io::read_interchange_file(path, MAX_OMF_BYTES)?;
    let bytes = super::omf_bento::ungroup(bytes).map_err(bad)?;
    let mut report = Report::default();
    let mut document = craft_aaf::omf::read(&bytes, &mut report).map_err(|error| bad(error.to_string()))?;
    drop(bytes);
    if !report.is_empty() {
        let details = report.entries.into_iter().map(|entry| entry.message).collect::<Vec<_>>().join("; ");
        return Err(bad(format!("Unsupported OMF content: {details}")));
    }
    let [composition] = document.compositions.as_mut_slice() else { return Err(bad("OMF import requires one audio composition")) };
    let rate = if destination.tracks.is_empty() && destination.sources.is_empty() { composition.sample_rate } else { destination.sample_rate.hz() };
    let media_dir = media_dir.unwrap_or_else(|| path.parent().filter(|path| !path.as_os_str().is_empty()).unwrap_or_else(|| Path::new(".")));
    let mut media = BTreeMap::new();
    let mut remaining_samples = MAX_AAF_SAMPLES;
    let tracks = composition
        .tracks
        .iter()
        .map(|track| plan_track(track, &mut document.sources, media_dir, &mut media, &mut remaining_samples))
        .collect::<Result<Vec<_>>>()?;
    if tracks.iter().all(|track| track.clips.is_empty()) {
        return Err(bad("The OMF contains no supported audio clips"));
    }
    let origin = composition.start_tc.checked_mul(composition.rate.den).ok_or_else(|| bad("OMF start timecode overflow"))?;
    let plan = Plan {
        schema_version: 1,
        name: composition.name.clone(),
        sample_rate: rate,
        timecode_start: Rational(origin, composition.rate.num),
        frame_rate: Some(TimecodeRate { rate: Rational(composition.rate.num, composition.rate.den), drop: composition.drop }),
        sources: media
            .values()
            .map(|(metadata, _)| Media {
                key: metadata.key.clone(),
                name: metadata.name.clone(),
                path: metadata.path.clone(),
                channels: metadata.channels,
                frames: metadata.frames,
                sample_rate: metadata.sample_rate,
                linked_channels: None,
            })
            .collect(),
        tracks,
        warnings: Vec::new(),
        markers: Vec::new(),
        skipped_edits: Vec::new(),
    };
    let mut incoming = build_session(plan).map_err(|error| bad(error.to_string()))?.session;
    let converted_samples = incoming.sources.iter().try_fold(0_u64, |used, source| {
        used.checked_add(source.frames.saturating_mul(u64::from(source.channels)))
            .filter(|used| *used <= MAX_AAF_SAMPLES)
            .ok_or_else(|| bad("OMF audio exceeds the session-rate import budget"))
    })?;
    for (source, (_, buffer)) in incoming.sources.iter().zip(media.into_values()) {
        let buffer = crate::io::at_rate(buffer, rate, MAX_AAF_SAMPLES as usize)
            .map_err(|error| bad(error.message("OMF audio exceeds the session-rate import budget")))?;
        if buffer.frames() as u64 != source.frames {
            return Err(bad("Converted OMF audio length differs from the edit plan"));
        }
        incoming.pool.insert(source.id, Arc::new(SourceAudio::new(buffer)));
    }
    let (target, tracks, sources) = append_audio_tracks(destination, incoming)?;
    Ok((target, json!({"path": path, "tracks": tracks, "sources": sources, "decoded_samples": converted_samples})))
}

fn plan_track(
    track: &CTrack,
    sources: &mut [Source],
    media_dir: &Path,
    media: &mut BTreeMap<usize, (Media, AudioBuffer)>,
    remaining_samples: &mut u64,
) -> Result<ImportTrack> {
    if track.kind != CKind::Sound || !matches!(track.channels, 1 | 2) {
        return Err(bad(format!("Unsupported OMF channel layout on track {}", track.name)));
    }
    let mut cursor = 0_i64;
    let mut clips = Vec::new();
    for item in &track.items {
        let length = item.len().0;
        let end = cursor.checked_add(length).filter(|_| length >= 0).ok_or_else(|| bad("Invalid OMF component duration"))?;
        match item {
            CItem::Filler(_) => {}
            CItem::Transition(_) => return Err(bad(format!("OMF transitions are unsupported on track {}", track.name))),
            CItem::Clip(clip) => {
                let source = sources.get_mut(clip.source).ok_or_else(|| bad("OMF clip refers to a missing source"))?;
                if let std::collections::btree_map::Entry::Vacant(entry) = media.entry(clip.source) {
                    entry.insert(decode_source(source, clip.source, media_dir, remaining_samples)?);
                }
                let gain_db = match clip.gain {
                    None => None,
                    Some(Gain::Constant(amplitude)) if amplitude.is_finite() && amplitude > 0.0 => Some((20.0 * amplitude.log10()) as f32),
                    _ => return Err(bad(format!("Unsupported OMF clip gain on track {}", track.name))),
                };
                clips.push(ImportClip {
                    name: if clip.name.is_empty() { source.name.clone() } else { clip.name.clone() },
                    source: clip.source.to_string(),
                    start: Rational(cursor, TICKS_PER_SECOND),
                    end: Rational(end, TICKS_PER_SECOND),
                    offset: Rational(clip.start.0, TICKS_PER_SECOND),
                    gain_db,
                });
            }
        }
        cursor = end;
    }
    Ok(ImportTrack { name: track.name.clone(), channels: track.channels as u16, clips, crossfades: Vec::new(), volume: Vec::new() })
}

fn decode_source(source: &mut Source, index: usize, media_dir: &Path, remaining_samples: &mut u64) -> Result<(Media, AudioBuffer)> {
    let file_channels = u16::try_from(source.file_channels)
        .ok()
        .filter(|channels| (1..=64).contains(channels))
        .ok_or_else(|| bad("Unsupported OMF source layout"))?;
    if source.nested.is_some() || source.kind != CKind::Sound {
        return Err(bad("OMF sources must contain uncompressed PCM audio"));
    }
    let expected_depth = match source.bits {
        8 => SampleFormat::Int8,
        16 => SampleFormat::Int16,
        24 => SampleFormat::Int24,
        32 => SampleFormat::Int32,
        _ => return Err(bad("Unsupported OMF PCM depth")),
    };
    let bytes = if let Some(embedded) = source.embedded.take() {
        let stride = usize::from(source.bits / 8) * usize::from(file_channels);
        if !embedded.len().is_multiple_of(stride) {
            return Err(bad("Embedded OMF media ends in an incomplete sample frame"));
        }
        craft_audio::essence_pcm::wav_file(&embedded, file_channels, source.sample_rate, source.bits)
    } else {
        let location = source.path.as_ref().ok_or_else(|| bad(format!("No OMF media for {}", source.name)))?;
        let name = location
            .rsplit(['/', '\\'])
            .next()
            .filter(|name| !matches!(*name, "" | "." | ".."))
            .ok_or_else(|| bad("OMF media locator needs a file name"))?;
        let candidate = media_dir.join(name);
        crate::file_access::check_read(&candidate).map_err(bad)?;
        crate::io::check_in_media_dir(&candidate, media_dir)?;
        crate::io::read_interchange_file(&candidate, MAX_OMF_BYTES)?
    };
    let info = craft_audio::probe(&bytes, None).map_err(|error| bad(error.to_string()))?;
    let format = FileFormat::of(&info);
    if !matches!(format, FileFormat::Wav | FileFormat::Aiff)
        || info.sample_format != expected_depth
        || info.sample_rate != source.sample_rate
        || info.channels != file_channels
    {
        return Err(bad(format!("OMF PCM media disagrees with its descriptor: {}", source.name)));
    }
    *remaining_samples = remaining_samples
        .checked_sub(info.frames.saturating_mul(u64::from(info.channels)))
        .ok_or_else(|| bad("OMF audio exceeds the decoded import budget"))?;
    let (_, mut audio) = craft_audio::decode(&bytes, None).map_err(|error| bad(error.to_string()))?;
    if let Some(channel) = source.channel {
        if channel >= u32::from(audio.num_channels()) {
            return Err(bad("OMF source channel is out of bounds"));
        }
        audio.channels = vec![audio.channels.swap_remove(channel as usize)];
    }
    let name = source.name.clone();
    let metadata = Media {
        key: index.to_string(),
        name,
        path: format!("omf-source-{}.wav", index + 1),
        channels: audio.num_channels(),
        frames: audio.frames() as u64,
        sample_rate: audio.sample_rate,
        linked_channels: None,
    };
    Ok((metadata, audio))
}
