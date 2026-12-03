use super::bad;
use crate::Result;
use craft_aaf::{
    Identity, Report,
    aaf::{WriteOptions, write},
    model::{CClip, CItem, CKind, CTrack, Composition, Document, Gain, Source},
    time::{FrameRate, Tick},
};
use serde_json::{Value, json};
use soundcraft_model::{Session, SourceAudio, SourceId, Track, TrackId, TrackKind};
use soundcraft_time::Range;
use std::{collections::HashMap, path::Path, sync::Arc};

const MAX_EXPORT_TRACKS: usize = 128;
const MAX_EXPORT_CLIPS: usize = 10_000;
const MAX_EXPORT_SAMPLES: u64 = 1 << 27;

pub(crate) type LinkedAudio = (String, Arc<SourceAudio>);

#[derive(Default)]
struct LinkedSources {
    slots: HashMap<SourceId, usize>,
    metadata: Vec<Source>,
    waves: Vec<LinkedAudio>,
    samples: u64,
    clips: usize,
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
            return Err(bad("AAF export exceeds the linked audio size limit"));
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

    fn track(&mut self, session: &Session, track: &Track, prefix: &str, rate: FrameRate, range: Range, number: u32) -> Result<Option<CTrack>> {
        let channels = track.channels() as u32;
        if !matches!(channels, 1 | 2) {
            return Err(bad(format!("AAF export supports mono and stereo tracks: {}", track.name)));
        }
        let tick = |samples| Tick::from_units(samples, i64::from(session.sample_rate.hz()));
        let mut cursor = 0;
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
            if self.clips > MAX_EXPORT_CLIPS || start < cursor {
                return Err(bad(format!("AAF export requires nonoverlapping edits and at most {MAX_EXPORT_CLIPS} clips: {}", track.name)));
            }
            if clip.fade_in.len > 0 || clip.fade_out.len > 0 || !clip.gain_env.is_empty() {
                self.report.warn("Clip fades and gain envelopes are omitted from the AAF edit");
            }
            let id = clip.source().ok_or_else(|| bad(format!("Clip has no audio source: {}", clip.name)))?;
            let source = self.register(session, id, prefix, channels, rate)?;
            let length = end - start;
            let offset = clip.source_offset().saturating_add(start - clip.start);
            let frames = session.source(id).map_or(0, |source| source.frames);
            if offset < 0 || offset.saturating_add(length) as u64 > frames {
                return Err(bad(format!("AAF clip extends outside its source: {}", clip.name)));
            }
            if start > cursor {
                items.push(CItem::Filler(tick(start - cursor)));
            }
            let gain = (clip.gain_db != 0.0).then(|| Gain::Constant(10_f64.powf(f64::from(clip.gain_db) / 20.0)));
            items.push(CItem::Clip(CClip { len: tick(length), source, start: tick(offset), gain, name: clip.name.clone() }));
            cursor = end;
        }
        Ok((!items.is_empty()).then_some(CTrack { kind: CKind::Sound, name: track.name.clone(), number, channels, items }))
    }
}

/// Export active, selected audio playlists with their whole source files and original timeline positions.
pub(crate) fn write_export(session: &Session, path: &Path, selected: &[TrackId], range: Range) -> Result<Value> {
    if cfg!(target_arch = "wasm32") {
        return Err(bad("Linked AAF export is available in the desktop build"));
    }
    if !path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("aaf")) {
        return Err(bad("Choose an .aaf destination"));
    }
    if selected.len() > MAX_EXPORT_TRACKS || session.timecode_start < 0 {
        return Err(bad("AAF export requires a nonnegative timecode start and no more than 128 tracks"));
    }
    let prefix = path.file_stem().and_then(|stem| stem.to_str()).ok_or_else(|| bad("Invalid AAF file name"))?;
    let prefix: String = crate::io::sanitize_name(prefix).chars().take(48).collect();
    let (num, den) = session.frame_rate.rational();
    let rate = FrameRate { num, den };
    let sample_rate = session.sample_rate.hz();
    let mut sources = LinkedSources::default();
    let mut tracks = Vec::new();
    for track in session.tracks.iter().filter(|track| selected.contains(&track.id)) {
        if !matches!(track.kind, TrackKind::Audio) {
            sources.report.warn("The selection includes non-audio tracks, which are omitted from AAF");
            continue;
        }
        if let Some(exported) = sources.track(session, track, &prefix, rate, range, tracks.len() as u32 + 1)? {
            tracks.push(exported);
        }
    }
    if tracks.is_empty() {
        return Err(bad("The selected tracks and range contain no exportable audio"));
    }
    let track_count = tracks.len();
    let name = session.name.clone();
    let start_tc = session.frame_rate.frames_at(session.timecode_start, session.sample_rate);
    if session.frame_rate.samples_at_frame(start_tc, session.sample_rate) != session.timecode_start {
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
    let doc = Document { compositions: vec![composition], sources: sources.metadata, ..Document::default() };
    let identity = Identity {
        company: "Craft",
        product: "SoundCraft",
        version: env!("CARGO_PKG_VERSION"),
        platform: std::env::consts::OS,
        product_id: *b"SoundCraft-aaf01",
    };
    let bytes = write(&doc, &WriteOptions { identity, small_sectors: false }, &mut sources.report).map_err(|error| bad(error.to_string()))?;
    let media = crate::io::write_aaf_and_linked_media(path, &bytes, sources.waves)?;
    Ok(json!({"path": path, "tracks": track_count, "clips": sources.clips, "media": media,
        "warnings": sources.report.warnings().map(|entry| entry.message.as_str()).collect::<Vec<_>>() }))
}
