use super::bad;
use crate::Result;
use craft_aaf::{
    Identity, Report,
    aaf::WriteOptions,
    model::{CClip, CItem, CKind, CTrack, Composition, Document, Gain, Source},
    time::{FrameRate, Tick},
};
use serde_json::{Value, json};
use soundcraft_model::{Session, SourceAudio, SourceId, Track, TrackId, TrackKind};
use soundcraft_time::Range;
use std::{collections::HashMap, path::Path, sync::Arc};

const MAX_EXPORT_TRACKS: usize = 128;
pub(super) const MAX_EXPORT_CLIPS: usize = 10_000;
pub(super) const MAX_EXPORT_SAMPLES: u64 = 1 << 27;

pub(crate) type LinkedAudio = (String, Arc<SourceAudio>);

#[derive(Clone, Copy)]
pub(crate) enum ExportFormat {
    Aaf,
    Omf,
}

impl ExportFormat {
    fn extension(self) -> &'static str {
        match self {
            Self::Aaf => "aaf",
            Self::Omf => "omf",
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct ExportOptions {
    pub format: ExportFormat,
    pub render_fades: bool,
    pub embedded: bool,
    pub align_to_frames: bool,
}

#[derive(Clone, Copy)]
struct ExportSpan {
    range: Range,
    grid_start: Option<i64>,
}

impl ExportSpan {
    fn align(self, session: &Session, position: i64) -> Result<i64> {
        let Some(origin) = self.grid_start else { return Ok(position) };
        let rate = session.frame_rate;
        let sample_rate = session.sample_rate;
        let absolute = origin.checked_add(position).ok_or_else(|| bad("AAF frame alignment overflows"))?;
        let frame = rate.frames_at(absolute, sample_rate);
        let earlier = rate.samples_at_frame(frame, sample_rate);
        let later = rate.samples_at_frame(frame.saturating_add(1), sample_rate);
        let nearest = if absolute.abs_diff(earlier) < absolute.abs_diff(later) { earlier } else { later };
        nearest.checked_sub(origin).ok_or_else(|| bad("AAF frame alignment overflows"))
    }
}

#[derive(Default)]
struct LinkedSources {
    slots: HashMap<SourceId, usize>,
    metadata: Vec<Source>,
    waves: Vec<LinkedAudio>,
    samples: u64,
    clips: usize,
    last_end: i64,
    report: Report,
}

impl LinkedSources {
    fn register(&mut self, session: &Session, id: SourceId, prefix: &str, channels: u32, rate: FrameRate) -> Result<usize> {
        let source = session.source(id).ok_or_else(|| bad("Clip source is missing"))?;
        let audio = session.pool.get(id).ok_or_else(|| bad(format!("Audio is offline: {}", source.name)))?;
        let sample_rate = session.sample_rate.hz();
        if u32::from(source.channels) != channels
            || source.sample_rate != sample_rate
            || source.frames != audio.buffer.frames() as u64
            || audio.buffer.sample_rate != sample_rate
            || audio.buffer.num_channels() as u32 != channels
        {
            return Err(bad(format!("AAF export requires matching source and track channels at the session rate: {}", source.name)));
        }
        if let Some(&index) = self.slots.get(&id) {
            return Ok(index);
        }
        self.samples = self.samples.saturating_add(source.frames.saturating_mul(u64::from(channels)));
        if self.samples > MAX_EXPORT_SAMPLES {
            return Err(bad("AAF export exceeds the audio size limit"));
        }
        let index = self.waves.len();
        let filename = format!("{prefix}-source-{}.wav", index + 1);
        self.slots.insert(id, index);
        self.metadata.push(Source {
            key: format!("soundcraft-{}", id.0),
            name: source.name.clone(),
            kind: CKind::Sound,
            path: Some(filename.clone()),
            channel: None,
            channels,
            file_channels: channels,
            width: 0,
            height: 0,
            frame_rate: rate,
            sample_rate,
            bits: 24,
            length: Tick::from_units(source.frames as i64, i64::from(sample_rate)),
            offset: Tick::ZERO,
            start_tc: None,
            tc_rate: rate,
            embedded: None,
            markers: Vec::new(),
            nested: None,
        });
        self.waves.push((filename, Arc::clone(audio)));
        Ok(index)
    }

    fn track(&mut self, session: &Session, track: &Track, prefix: &str, rate: FrameRate, span: ExportSpan, number: u32) -> Result<Option<CTrack>> {
        let channels = track.channels() as u32;
        if !matches!(channels, 1 | 2) {
            return Err(bad(format!("AAF export supports mono and stereo tracks: {}", track.name)));
        }
        let tick = |samples| Tick::from_units(samples, i64::from(session.sample_rate.hz()));
        let mut cursor = 0;
        let mut original_end = 0;
        let range = span.range;
        let mut items = Vec::new();
        for clip in track.clips() {
            let start = if range.is_empty() { clip.start } else { clip.start.max(range.start) };
            let end = if range.is_empty() { clip.end() } else { clip.end().min(range.end) };
            if end <= start {
                continue;
            }
            if clip.muted {
                self.report.warn("Muted clips are omitted from the AAF edit");
                continue;
            }
            self.clips += 1;
            if self.clips > MAX_EXPORT_CLIPS || start < original_end {
                return Err(bad(format!("AAF export requires nonoverlapping edits and at most {MAX_EXPORT_CLIPS} clips: {}", track.name)));
            }
            let bypassed = soundcraft_model::clip_gain::bypassed(&session.edit, clip.id);
            if clip.fade_in.len > 0 || clip.fade_out.len > 0 || (!bypassed && !clip.gain_env.is_empty()) {
                self.report.warn("Clip fades and gain envelopes are omitted from the AAF edit");
            }
            let id = clip.source().ok_or_else(|| bad(format!("Clip has no audio source: {}", clip.name)))?;
            let source = self.register(session, id, prefix, channels, rate)?;
            let offset = clip.source_offset().saturating_add(start - clip.start);
            let frames = session.source(id).map_or(0, |source| source.frames);
            if offset < 0 || offset.saturating_add(end - start) as u64 > frames {
                return Err(bad(format!("AAF clip extends outside its source: {}", clip.name)));
            }
            original_end = end;
            let start = span.align(session, start)?;
            let end = span.align(session, end)?;
            let length = end - start;
            if length <= 0 {
                return Err(bad(format!("AAF frame alignment would remove the entire clip: {}", clip.name)));
            }
            if offset.saturating_add(length) as u64 > frames {
                return Err(bad(format!("AAF frame alignment needs more source audio after the clip's in-point: {}", clip.name)));
            }
            if start > cursor {
                items.push(CItem::Filler(tick(start - cursor)));
            }
            let gain = (!bypassed && clip.gain_db != 0.0).then(|| Gain::Constant(10_f64.powf(f64::from(clip.gain_db) / 20.0)));
            items.push(CItem::Clip(CClip { len: tick(length), source, start: tick(offset), gain, name: clip.name.clone() }));
            cursor = end;
        }
        self.last_end = self.last_end.max(cursor);
        Ok((!items.is_empty()).then_some(CTrack { kind: CKind::Sound, name: track.name.clone(), number, channels, items }))
    }
}

fn embed_sources(sources: &mut LinkedSources) {
    use craft_audio::pcm_export::{self, PcmContainer, SampleFormat};

    const FRAMES_PER_BLOCK: usize = 4096;
    let mut interleaved = Vec::with_capacity(FRAMES_PER_BLOCK * 2);
    for (source, (_, audio)) in sources.metadata.iter_mut().zip(sources.waves.drain(..)) {
        let frames = audio.buffer.frames();
        let mut pcm = Vec::with_capacity(frames * audio.buffer.num_channels() as usize * SampleFormat::Int24.bytes());
        for start in (0..frames).step_by(FRAMES_PER_BLOCK) {
            interleaved.clear();
            for frame in start..(start + FRAMES_PER_BLOCK).min(frames) {
                interleaved.extend(audio.buffer.channels.iter().map(|channel| channel.get(frame).copied().unwrap_or(0.0)));
            }
            pcm_export::encode(PcmContainer::Wav, &interleaved, SampleFormat::Int24, &mut pcm);
        }
        source.path = None;
        source.embedded = Some(pcm);
    }
}

/// Export active, selected audio playlists with their whole source files and original timeline positions.
pub(crate) fn write_export(session: &Session, path: &Path, selected: &[TrackId], range: Range, options: ExportOptions) -> Result<Value> {
    let ExportOptions { format, render_fades, embedded, align_to_frames } = options;
    if cfg!(target_arch = "wasm32") {
        return Err(bad("AAF export is available in the desktop build"));
    }
    let extension = format.extension();
    if !path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case(extension)) {
        return Err(bad(format!("Choose a .{extension} destination")));
    }
    if selected.len() > MAX_EXPORT_TRACKS || session.timecode_start < 0 {
        return Err(bad("AAF export requires a nonnegative timecode start and no more than 128 tracks"));
    }
    let prefix = path.file_stem().and_then(|stem| stem.to_str()).ok_or_else(|| bad("Invalid AAF file name"))?;
    let prefix: String = crate::io::sanitize_name(prefix).chars().take(48).collect();
    let baked = render_fades.then(|| super::render_fades::prepare(session, selected, range)).transpose()?;
    let (session, rendered_fades) = baked.as_ref().map_or((session, 0), |(prepared, count)| (prepared, *count));
    let (num, den) = session.frame_rate.rational();
    let rate = FrameRate { num, den };
    let sample_rate = session.sample_rate.hz();
    let start_tc = session.frame_rate.frames_at(session.timecode_start, session.sample_rate);
    let grid_start = session.frame_rate.samples_at_frame(start_tc, session.sample_rate);
    let span = ExportSpan { range, grid_start: align_to_frames.then_some(grid_start) };
    let mut sources = LinkedSources::default();
    let mut tracks = Vec::new();
    for track in session.tracks.iter().filter(|track| selected.contains(&track.id)) {
        if !matches!(track.kind, TrackKind::Audio) {
            sources.report.warn("The selection includes non-audio tracks, which are omitted from AAF");
            continue;
        }
        if let Some(exported) = sources.track(session, track, &prefix, rate, span, tracks.len() as u32 + 1)? {
            tracks.push(exported);
        }
    }
    if tracks.is_empty() {
        return Err(bad("The selected tracks and range contain no exportable audio"));
    }
    let track_count = tracks.len();
    let name = session.name.clone();
    if matches!(format, ExportFormat::Omf) && (i32::try_from(sources.last_end).is_err() || i32::try_from(start_tc).is_err()) {
        return Err(bad("OMF timeline or timecode exceeds its 32-bit position range"));
    }
    if grid_start != session.timecode_start {
        sources.report.warn("AAF stores the session start on a whole timecode frame");
    }
    let composition = Composition {
        name,
        aaf_mob_id: None,
        rate,
        sample_rate,
        width: 1920,
        height: 1080,
        start_tc,
        drop: session.frame_rate.is_drop(),
        tracks,
        markers: Vec::new(),
    };
    if embedded {
        embed_sources(&mut sources);
    }
    let doc = Document { compositions: vec![composition], sources: sources.metadata, ..Document::default() };
    let identity = Identity {
        company: "Craft",
        product: "SoundCraft",
        version: env!("CARGO_PKG_VERSION"),
        platform: std::env::consts::OS,
        product_id: *b"SoundCraft-aaf01",
    };
    let bytes = match format {
        ExportFormat::Aaf => {
            soundcraft_interchange::aaf::write_audio_aaf(&doc, &WriteOptions { identity, small_sectors: false }, &mut sources.report)
                .map_err(|error| bad(error.to_string()))?
        }
        ExportFormat::Omf => {
            let bytes = craft_aaf::omf::write(&doc, &identity, &mut sources.report).map_err(|error| bad(error.to_string()))?;
            super::omf_bento::group(bytes).map_err(bad)?
        }
    };
    let manifest = if matches!(format, ExportFormat::Omf) {
        let document = path.file_name().and_then(|name| name.to_str()).ok_or_else(|| bad("Invalid OMF export name"))?;
        let tracks = doc.compositions.iter().flat_map(|composition| composition.tracks.iter().map(|track| track.name.as_str())).collect::<Vec<_>>();
        let media = doc
            .sources
            .iter()
            .map(|source| json!({"file": source.path, "channels": source.channels, "sample_rate": source.sample_rate, "depth": source.bits}))
            .collect::<Vec<_>>();
        let write = serde_json::to_vec_pretty(&json!({"schema": 1, "document": document, "tracks": tracks, "media": media}))
            .map_err(|error| bad(error.to_string()))?;
        Some((path.with_extension("omf-media.json"), write))
    } else {
        None
    };
    let manifest_path = manifest.as_ref().map(|(path, _)| path.clone());
    let media = crate::io::write_linked_audio_export(path, &bytes, sources.waves, manifest)?;
    Ok(json!({"path": path, "tracks": track_count, "clips": sources.clips, "media": media,
        "embedded_sources": if embedded { doc.sources.len() } else { 0 }, "manifest": manifest_path, "rendered_fades": rendered_fades, "warnings": sources.report.warnings().map(|entry| entry.message.as_str()).collect::<Vec<_>>() }))
}
