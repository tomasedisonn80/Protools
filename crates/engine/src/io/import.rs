use super::render::sanitize_name;
use super::{
    Arc, AudioBuffer, ChannelFormat, Clip, Engine, EngineError, FileFormat, OsStr, Path, PathBuf, Result, Samples, Session, Source, SourceAudio,
    SourceId, TrackId, TrackKind, Value, file_found, file_key, json, read_file, stored_path,
};
pub use soundcraft_dsp::offline::ResampleQuality;

/// Largest import we accept (samples per channel × channels), ~4 GiB of f32.
pub(crate) const MAX_IMPORT_SAMPLES: usize = 1 << 30;

/// The most a file's audio may grow when converted to the session rate. Sessions run at 8 kHz to
/// 768 kHz (96×); past this a file is lying about its rate, and converting a few kilobytes would
/// otherwise allocate and filter hundreds of megabytes.
pub(super) const MAX_RATE_EXPANSION: u32 = 128;

/// Why [`at_rate`] refused a conversion.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RateError {
    /// The converted audio would hold more samples than the limit.
    TooLarge,
    /// The file's rate is so far below the session's that converting would grow it past [`MAX_RATE_EXPANSION`].
    Ratio { from: u32, to: u32 },
}

impl RateError {
    /// The refusal as a sentence: `size` says what a size refusal means to the caller.
    pub(crate) fn message(&self, size: &str) -> String {
        match self {
            RateError::TooLarge => size.to_string(),
            RateError::Ratio { from, to } => {
                format!("its {from} Hz sample rate is too low to convert to the session's {to} Hz (at most {MAX_RATE_EXPANSION}-fold)")
            }
        }
    }
}

/// `buf` converted to `rate`, unless it would then hold more than `limit` samples, or grow more
/// than [`MAX_RATE_EXPANSION`]-fold: a file with a tiny sample rate grows by orders of magnitude.
pub(crate) fn at_rate(buf: AudioBuffer, rate: u32, limit: usize) -> std::result::Result<AudioBuffer, RateError> {
    at_rate_with_quality(buf, rate, limit, ResampleQuality::High)
}

fn at_rate_with_quality(mut buf: AudioBuffer, rate: u32, limit: usize, quality: ResampleQuality) -> std::result::Result<AudioBuffer, RateError> {
    let from = buf.sample_rate.max(1);
    // widened integers: dividing first would truncate 128.86-fold down to 128
    if u64::from(rate) > u64::from(from) * u64::from(MAX_RATE_EXPANSION) {
        return Err(RateError::Ratio { from, to: rate });
    }
    if buf.frames() as f64 * buf.num_channels() as f64 * f64::from(rate) / f64::from(from) > limit as f64 {
        return Err(RateError::TooLarge);
    }
    if from != rate {
        buf.channels = soundcraft_dsp::offline::resample_with_quality(&buf.channels, from, rate, quality);
        buf.sample_rate = rate;
    }
    Ok(buf)
}

/// A relative `Audio Files/` path no other source in `s` already uses.
fn unique_audio_rel(s: &Session, stem: &str) -> String {
    let stem = sanitize_name(stem);
    let (plain, prefix) = (format!("Audio Files/{stem}.wav"), format!("Audio Files/{stem}-"));
    let used: std::collections::HashSet<u64> = s
        .sources
        .iter()
        .filter_map(|src| {
            if src.path == plain {
                return Some(1);
            }
            let n = src.path.strip_prefix(&prefix)?.strip_suffix(".wav")?;
            n.parse().ok().filter(|i: &u64| *i > 1 && i.to_string() == n)
        })
        .collect();
    match (1..).find(|i| !used.contains(i)) {
        Some(n) if n > 1 => format!("{prefix}{n}.wav"),
        _ => plain,
    }
}

/// Register decoded audio as a new source. Resamples to the session rate if needed.
pub fn add_source(s: &mut Session, name: &str, mut buf: AudioBuffer, path: Option<&str>, format: FileFormat) -> SourceId {
    let sr = s.sample_rate.hz();
    if buf.sample_rate != sr && buf.sample_rate > 0 {
        buf.channels = soundcraft_dsp::offline::resample(&buf.channels, buf.sample_rate, sr);
        buf.sample_rate = sr;
    }
    add_source_audio(s, name, Arc::new(SourceAudio::new(buf)), path, format)
}

/// Register audio already at the session rate, with its peaks built, as a new source.
pub(super) fn add_source_audio(s: &mut Session, name: &str, audio: Arc<SourceAudio>, path: Option<&str>, format: FileFormat) -> SourceId {
    let id = SourceId(s.alloc());
    let stem = Path::new(name).file_stem().and_then(OsStr::to_str).unwrap_or(name).to_string();
    let stored = match path {
        Some(p) => p.to_string(),
        None => unique_audio_rel(s, &stem),
    };
    s.sources.push(Source {
        id,
        name: stem.clone(),
        path: stored,
        channels: audio.buffer.num_channels(),
        frames: audio.frames() as u64,
        sample_rate: s.sample_rate.hz(),
        format,
        time_reference: 0,
        unsaved: true,
    });
    s.pool.insert(id, audio);
    id
}

/// A BWF time stamp (samples at the file's rate) at the session's rate, as the audio is resampled.
fn stamp_at_rate(stamp: u64, file_rate: u32, session_rate: u32) -> u64 {
    if file_rate == 0 || file_rate == session_rate {
        return stamp;
    }
    let (from, to) = (u128::from(file_rate), u128::from(session_rate));
    u64::try_from((u128::from(stamp) * to + from / 2) / from).unwrap_or(u64::MAX)
}

/// An audio file decoded, resampled to a session rate and given its waveform peaks: everything an
/// import costs except placing the clip. Making one needs no engine, so the app makes it on a
/// worker thread ([`decode_import`]) and hands it over with [`Engine::offer_import`] before it
/// runs `file.import_audio`, which then only places the clip (issue #597).
#[derive(Debug, Clone)]
pub struct DecodedImport {
    pub(crate) key: PathBuf,
    pub(crate) rate: u32,
    info: ImportInfo,
    audio: Arc<SourceAudio>,
    native_digest: Option<String>,
    native_depth: Option<super::pcm_depth::Depth>,
    production: Option<super::FieldRecorderMetadata>,
    pub(crate) loop_timing: Option<LoopTiming>,
    pub(crate) quality: ResampleQuality,
    pub(crate) reinterpreted: bool,
    pub(crate) depth_conversion: Option<(soundcraft_model::BitDepthSetting, bool)>,
    input_bits: u16,
    bwf: Option<craft_audio::BwfInfo>,
}

#[derive(Debug, Clone, Copy)]
struct ImportInfo {
    format: FileFormat,
    native_rate: u32,
    time_reference: Option<u64>,
    copy_to_wav: bool,
    plain_pcm_wave: bool,
}

impl From<&craft_audio::AudioInfo> for ImportInfo {
    fn from(info: &craft_audio::AudioInfo) -> Self {
        Self {
            format: FileFormat::of(info),
            native_rate: info.sample_rate,
            time_reference: info.bwf.as_ref().map(|bwf| bwf.time_reference),
            copy_to_wav: false,
            plain_pcm_wave: info.container == craft_audio::Container::Wav && info.codec == craft_audio::CodecId::Pcm && info.bwf.is_none(),
        }
    }
}

impl ImportInfo {
    fn managed_wav(native_rate: u32) -> Self {
        Self { format: FileFormat::Wav, native_rate, time_reference: None, copy_to_wav: true, plain_pcm_wave: false }
    }
}

impl DecodedImport {
    /// Frames at the session rate it was decoded for.
    pub fn frames(&self) -> usize {
        self.audio.frames()
    }

    /// A mono mix of the decoded audio, for owners such as scene sketch cells that store one
    /// channel. Multichannel files are averaged rather than dropping channels.
    pub fn mono_mix(&self) -> Vec<f32> {
        let channels = self.audio.buffer.channels.len().max(1);
        let mut mono = vec![0.0; self.frames()];
        for channel in &self.audio.buffer.channels {
            for (sample, input) in mono.iter_mut().zip(channel) {
                *sample += *input;
            }
        }
        if channels > 1 {
            let scale = 1.0 / channels as f32;
            for sample in &mut mono {
                *sample *= scale;
            }
        }
        mono
    }

    /// Applies the selected storage precision to the session-rate audio once, before placing it.
    pub fn convert_depth(&mut self, depth: soundcraft_model::BitDepthSetting, dither: bool) {
        use super::pcm_depth::CommitPrecision;
        use soundcraft_dsp::Plugin;

        let precision = super::import_depth::precision(depth);
        self.depth_conversion = Some((depth, dither));
        if precision == CommitPrecision::Float32 {
            return;
        }
        let mut buffer = match Arc::get_mut(&mut self.audio) {
            Some(audio) => std::mem::take(&mut audio.buffer.channels),
            None => self.audio.buffer.channels.clone(),
        };
        if dither && (self.input_bits > precision.bits() || !self.reinterpreted && self.info.native_rate != self.rate) {
            let mut plugin = soundcraft_dsp::plugins::utility::Dither::new();
            let frames = buffer[0].len();
            plugin.prepare(self.rate as f32, frames, buffer.len());
            plugin.set_param("bits", if precision == CommitPrecision::Int24 { 2.0 } else { 0.0 });
            plugin.process(&mut buffer, frames);
        } else {
            precision.apply(&mut buffer);
        }
        self.audio = Arc::new(SourceAudio::new(AudioBuffer { sample_rate: self.rate, channels: buffer }));
    }

    pub(crate) fn preserves_native(&self) -> bool {
        self.native_digest.is_some()
    }
}

/// Reads and decodes the audio file at `path` for a session at `rate`. Thread-safe and slow (the
/// whole file is read, decoded, resampled and given peaks): run it off the UI thread.
pub fn decode_import(path: &str, rate: u32) -> Result<DecodedImport> {
    decode_import_with_format(path, rate, false)
}

/// As [`decode_import`], with an optional native-copy requirement. Only same-rate, decodable
/// PCM WAV and AIFF can be kept without resampling or changing their container.
pub fn decode_import_with_format(path: &str, rate: u32, preserve_native: bool) -> Result<DecodedImport> {
    decode_import_with_quality(path, rate, preserve_native, ResampleQuality::High)
}

pub fn decode_import_with_quality(path: &str, rate: u32, preserve_native: bool, quality: ResampleQuality) -> Result<DecodedImport> {
    decode_file_at_rate(path, rate, preserve_native, quality, false)
}

/// Play all decoded frames at the session rate without interpolating the source samples.
pub fn decode_import_reinterpreted(path: &str, rate: u32, quality: ResampleQuality) -> Result<DecodedImport> {
    decode_file_at_rate(path, rate, false, quality, true)
}

fn decode_file_at_rate(path: &str, rate: u32, preserve_native: bool, quality: ResampleQuality, reinterpret: bool) -> Result<DecodedImport> {
    if preserve_native && cfg!(target_arch = "wasm32") {
        return Err(EngineError::Io("Preserving native audio files requires the desktop filesystem".into()));
    }
    let converted = decode_managed_import(Path::new(path), preserve_native)?;
    if let Some(buf) = converted {
        let info = ImportInfo::managed_wav(buf.sample_rate);
        let audio = finish_import_audio(path, buf, rate, quality, reinterpret)?;
        return Ok(DecodedImport {
            key: file_key(Path::new(path)),
            rate,
            info,
            audio,
            native_digest: None,
            native_depth: None,
            production: None,
            loop_timing: None,
            quality,
            reinterpreted: reinterpret,
            depth_conversion: None,
            input_bits: 32,
            bwf: None,
        });
    }
    let bytes =
        if preserve_native { super::read_interchange_file(Path::new(path), super::native_source::MAX_NATIVE_BYTES)? } else { read_file(path)? };
    let name = Path::new(path).file_name().and_then(OsStr::to_str).unwrap_or("Audio");
    let (info, audio) = decode_import_bytes_with_quality(name, &bytes, rate, preserve_native, quality, reinterpret)?;
    let native_digest = preserve_native.then(|| super::native_source::fingerprint(&bytes));
    let pcm_depth = super::pcm_depth::read(&bytes, FileFormat::of(&info));
    let input_bits = pcm_depth.map_or_else(
        || match info.sample_format {
            craft_audio::SampleFormat::Int8 => 8,
            craft_audio::SampleFormat::Int16 => 16,
            craft_audio::SampleFormat::Int24 => 24,
            _ => 32,
        },
        |depth| depth.valid,
    );
    let native_depth = pcm_depth.filter(|_| preserve_native);
    let production = super::field_recorder::parse_wave(&bytes, audio.buffer.num_channels());
    let loop_timing = declared_wave_loop_timing(&bytes).map(|mut timing| {
        if reinterpret {
            timing.bpm *= f64::from(rate) / f64::from(info.sample_rate);
        }
        timing
    });
    Ok(DecodedImport {
        key: file_key(Path::new(path)),
        rate,
        info: ImportInfo::from(&info),
        audio,
        native_digest,
        native_depth,
        production,
        loop_timing,
        quality,
        reinterpreted: reinterpret,
        depth_conversion: None,
        input_bits,
        bwf: info.bwf,
    })
}

fn decode_managed_import(path: &Path, preserve_native: bool) -> Result<Option<AudioBuffer>> {
    if super::mxf_import::has_extension(path) {
        if preserve_native {
            return Err(EngineError::Io("MXF audio is decoded to WAV. Use standard import.".into()));
        }
        return super::mxf_import::decode_file(path).map(Some);
    }
    if super::sd2_import::has_extension(path) {
        if preserve_native {
            return Err(EngineError::Io("Sound Designer II requires standard import to collect its decoded audio".into()));
        }
        return super::sd2_import::decode(path).map(Some);
    }
    Ok(None)
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct LoopTiming {
    pub bpm: f64,
    pub(super) ticks: i64,
}

// The documented ACID metadata chunk describes a WAV loop and its original tempo.
pub(super) fn declared_wave_loop_timing(bytes: &[u8]) -> Option<LoopTiming> {
    if !matches!(bytes.get(..4), Some(b"RIFF" | b"RF64")) || bytes.get(8..12)? != b"WAVE" {
        return None;
    }
    wave_loop_descriptor(super::pcm_depth::descriptor(bytes, b"acid", u32::from_le_bytes)?)
}

pub(super) fn wave_loop_descriptor(data: &[u8]) -> Option<LoopTiming> {
    let flags = u32::from_le_bytes(data.get(..4)?.try_into().ok()?);
    let beats = u32::from_le_bytes(data.get(12..16)?.try_into().ok()?);
    let denominator = u16::from_le_bytes(data.get(16..18)?.try_into().ok()?);
    let bpm = f64::from(f32::from_le_bytes(data.get(20..24)?.try_into().ok()?));
    if flags & 1 != 0 || beats == 0 || !crate::cmd::valid_declared_tempo(bpm) {
        return None;
    }
    let denominator = if denominator.is_power_of_two() && denominator <= 64 { i64::from(denominator) } else { 4 };
    let ticks = i64::from(beats) * soundcraft_time::TICKS_PER_QUARTER * 4 / denominator;
    Some(LoopTiming { bpm, ticks })
}

pub(super) fn decode_import_bytes(name: &str, bytes: &[u8], rate: u32, preserve_native: bool) -> Result<(craft_audio::AudioInfo, Arc<SourceAudio>)> {
    decode_import_bytes_with_quality(name, bytes, rate, preserve_native, ResampleQuality::High, false)
}

fn decode_import_bytes_with_quality(
    name: &str,
    bytes: &[u8],
    rate: u32,
    preserve_native: bool,
    quality: ResampleQuality,
    reinterpret: bool,
) -> Result<(craft_audio::AudioInfo, Arc<SourceAudio>)> {
    let ext = Path::new(name).extension().and_then(OsStr::to_str).map(str::to_ascii_lowercase);
    let (info, buf) = craft_audio::decode(bytes, ext.as_deref()).map_err(|err| EngineError::Io(format!("{name}: {err}")))?;
    if preserve_native {
        if info.sample_rate != rate {
            return Err(EngineError::Io(format!(
                "{name}: native import requires {rate} Hz; this file is {} Hz. Use standard import to resample it.",
                info.sample_rate
            )));
        }
        if super::native_source::extension(FileFormat::of(&info)).is_none() || info.codec != craft_audio::CodecId::Pcm || info.damaged != 0 {
            return Err(EngineError::Io(format!("{name}: native import requires intact PCM WAV or AIFF. Use standard import to decode this file.")));
        }
    }
    Ok((info, finish_import_audio(name, buf, rate, quality, reinterpret)?))
}

fn finish_import_audio(name: &str, mut buf: AudioBuffer, rate: u32, quality: ResampleQuality, reinterpret: bool) -> Result<Arc<SourceAudio>> {
    if reinterpret {
        buf.sample_rate = rate;
    }
    import_audio_at_rate(name, buf, rate, quality)
}

fn import_audio_at_rate(name: &str, buf: AudioBuffer, rate: u32, quality: ResampleQuality) -> Result<Arc<SourceAudio>> {
    let buf = at_rate_with_quality(buf, rate, MAX_IMPORT_SAMPLES, quality)
        .map_err(|e| EngineError::Io(format!("{name}: {}", e.message("file is too large to import"))))?;
    if buf.frames() == 0 {
        return Err(EngineError::Io(format!("{name}: no audio")));
    }
    Ok(Arc::new(SourceAudio::new(buf)))
}

/// Decode and place an audio file. With no target track, a new track of matching width is made.
pub fn import_audio_bytes(e: &mut Engine, name: &str, bytes: &[u8], path: Option<&str>, target: Option<TrackId>, at: Samples) -> Result<Value> {
    let rate = e.session().sample_rate.hz();
    let placement = AudioImportPlacement { target, at, source_offset: 0, conform_loop_tempo: false, align_end: false, convert_to_bwf: false };
    if super::mxf_import::has_extension(Path::new(name))
        || (craft_audio::detect_container(bytes, None).is_none() && craft_media::mxf::sniff(&bytes[..bytes.len().min(65_536 + 16)]))
    {
        let buf = super::mxf_import::decode(bytes, name)?;
        return place_mxf_audio(e, name, buf, placement);
    }
    let (info, audio) = decode_import_bytes(name, bytes, rate, false)?;
    let production = super::field_recorder::parse_wave(bytes, audio.buffer.num_channels());
    let details = ImportSourceDetails { path, production, ..ImportSourceDetails::default() };
    place_import(e, name, ImportInfo::from(&info), audio, details, placement)
}

pub(super) fn import_mxf_movie_audio(e: &mut Engine, name: &str, bytes: &[u8], at: Samples) -> Result<Value> {
    let pcm = super::mxf_import::decode_movie_audio(bytes, name)?;
    let placement = AudioImportPlacement { target: None, at, source_offset: 0, conform_loop_tempo: false, align_end: false, convert_to_bwf: false };
    place_mxf_audio(e, name, pcm, placement)
}

fn place_mxf_audio(e: &mut Engine, name: &str, buffer: AudioBuffer, placement: AudioImportPlacement) -> Result<Value> {
    let info = ImportInfo::managed_wav(buffer.sample_rate);
    let audio = import_audio_at_rate(name, buffer, e.session().sample_rate.hz(), ResampleQuality::High)?;
    place_import(e, name, info, audio, ImportSourceDetails::default(), placement)
}

#[derive(Clone, Copy)]
pub(crate) struct AudioImportPlacement {
    pub target: Option<TrackId>,
    pub at: Samples,
    /// Samples at the session rate, after any import resampling.
    pub source_offset: Samples,
    pub conform_loop_tempo: bool,
    pub align_end: bool,
    pub convert_to_bwf: bool,
}

/// Place audio from [`decode_import`] (made for this session's rate) as `import_audio_bytes` does.
pub(crate) fn place_decoded(e: &mut Engine, name: &str, d: DecodedImport, path: Option<&str>, placement: AudioImportPlacement) -> Result<Value> {
    let path = if d.info.copy_to_wav { None } else { path };
    let source_path = if path.is_some() {
        let path = std::path::absolute(&d.key).map_err(|error| EngineError::Io(error.to_string()))?;
        match path.to_str() {
            Some(path) => Some(path.to_owned()),
            None if d.preserves_native() => return Err(EngineError::Io("The native file path must be valid Unicode".into())),
            None => None,
        }
    } else {
        None
    };
    let details = ImportSourceDetails {
        conversion: d
            .depth_conversion
            .map(|(depth, _)| super::import_depth::precision(depth))
            .or_else(|| (d.reinterpreted && d.bwf.is_some()).then_some(super::pcm_depth::CommitPrecision::Float32))
            .map(|depth| super::import_depth::Storage { depth, bwf: d.bwf }),
        path: source_path.as_deref().or(path),
        native_digest: d.native_digest.as_deref(),
        depth: d.native_depth,
        production: d.production,
        loop_timing: d.loop_timing.filter(|_| placement.conform_loop_tempo),
    };
    place_import(e, name, d.info, d.audio, details, placement)
}

/// Keep imported media independent of a transfer-only root.
pub(crate) fn place_transfer_import(
    e: &mut Engine,
    name: &str,
    mut decoded: DecodedImport,
    placement: AudioImportPlacement,
    writes: &mut super::MediaWrites,
) -> Result<Value> {
    let Some(digest) = &decoded.native_digest else {
        return place_decoded(e, name, decoded, None, placement);
    };
    let project = e
        .path
        .as_deref()
        .and_then(|path| Path::new(path).parent())
        .ok_or_else(|| EngineError::Io("Save the session before copying original-format media from a transfer-only folder.".into()))?;
    let folder = super::canonical_path(if project.as_os_str().is_empty() { Path::new(".") } else { project })?.join("Audio Files");
    let extension = super::native_source::extension(decoded.info.format)
        .ok_or_else(|| EngineError::Io("The original audio format cannot be copied into the project.".into()))?;
    let bytes = super::native_source::verified_bytes(&decoded.key, digest)?;
    writes.mkdir(&folder, false)?;
    let stem = sanitize_name(Path::new(name).file_stem().and_then(OsStr::to_str).unwrap_or("Audio"));
    let (filename, created) = super::store_audio(&folder, &stem, extension, &bytes)?;
    let path = folder.join(&filename);
    if created {
        writes.files.push(path.clone());
    }
    let relative = super::source_folders::audio_path(Path::new(""), &filename);
    decoded.key = path;
    let result = place_decoded(e, name, decoded, Some(&relative), placement)?;
    let source_id = result.get("source").and_then(Value::as_u64);
    let source = e
        .session_mut()
        .sources
        .iter_mut()
        .find(|source| Some(source.id.0) == source_id)
        .ok_or_else(|| EngineError::Io("The imported source could not be found in the session.".into()))?;
    source.path = relative;
    source.unsaved = false;
    Ok(result)
}

#[derive(Default)]
struct ImportSourceDetails<'a> {
    conversion: Option<super::import_depth::Storage>,
    path: Option<&'a str>,
    native_digest: Option<&'a str>,
    depth: Option<super::pcm_depth::Depth>,
    production: Option<super::FieldRecorderMetadata>,
    loop_timing: Option<LoopTiming>,
}

fn place_import(
    e: &mut Engine,
    name: &str,
    info: ImportInfo,
    audio: Arc<SourceAudio>,
    details: ImportSourceDetails<'_>,
    placement: AudioImportPlacement,
) -> Result<Value> {
    let AudioImportPlacement { target, at, source_offset, align_end, .. } = placement;
    let channels = audio.buffer.channels.len();
    let file_rate = info.native_rate;
    let source_frames = i64::try_from(audio.frames()).unwrap_or(0);
    let frames = source_frames.saturating_sub(source_offset);
    if frames <= 0 || source_offset < 0 {
        return Err(EngineError::BadParams("file.import_audio".into(), "source offset must lie inside the audio file".into()));
    }
    let session = e.session();
    let length = details.loop_timing.map_or(frames, |timing| fitted_import_len(session, timing, at, align_end, frames, source_frames));
    let start = if align_end {
        at.checked_sub(length)
            .filter(|&start| start >= 0)
            .ok_or_else(|| EngineError::BadParams("file.import_audio".into(), "tail alignment would start the clip before the session".into()))?
    } else {
        at
    };
    let session_rate = session.sample_rate.hz();
    // An explicit non-audio target cannot play the clip: refuse it before registering
    // the source, like `clip.place_source` does.
    if let Some(t) = target
        && !session.track(t).is_some_and(|tr| tr.kind == TrackKind::Audio)
    {
        return Err(EngineError::BadParams("file.import_audio".into(), "audio files go on audio tracks".into()));
    }
    let s = e.session_mut();
    let src = add_source_audio(s, name, audio, details.path, info.format);
    if placement.convert_to_bwf && info.plain_pcm_wave {
        super::import_bwf::mark(s, src);
    }
    if let Some(digest) = details.native_digest {
        super::native_source::set_digest(s, src, digest);
        super::pcm_depth::set(s, src, details.depth);
    }
    if details.production.is_some() || info.time_reference.is_some() {
        let mut metadata = details.production.unwrap_or_default();
        metadata.has_sync_reference = info.time_reference.is_some();
        super::field_recorder::store(s, src, metadata);
    }
    if let (Some(stamp), Some(sx)) = (info.time_reference, s.sources.last_mut()) {
        sx.time_reference = stamp_at_rate(stamp, file_rate, session_rate);
    }
    if let Some(conversion) = details.conversion {
        super::import_depth::store(s, src, &conversion)?;
    }
    let track = match target {
        Some(t) => t,
        None => {
            let stem = Path::new(name).file_stem().and_then(OsStr::to_str).unwrap_or("Audio").to_string();
            let t = s.add_track(TrackKind::Audio, ChannelFormat::for_channels(channels), Some(&stem));
            crate::no_input::assign_first_input(s, t)
        }
    };
    let cid = s.new_clip_id();
    let stem = s.source(src).map(|x| x.name.clone()).unwrap_or_default();
    let mut clip = Clip::audio(cid, stem, src, source_offset, start, frames);
    if length != frames {
        clip = crate::cmd::prepare_elastic_clip(s, track, clip, length, length as f64 / frames as f64, "file.import_audio")?
            .ok_or_else(|| EngineError::Io("Could not render the imported WAV loop".into()))?;
    }
    let placed_frames = clip.length;
    crate::edit::place_clip(s, track, clip);
    Ok(json!({"track": track, "clip": cid, "source": src, "frames": placed_frames, "channels": channels}))
}

fn fitted_import_len(session: &Session, timing: LoopTiming, at: Samples, align_end: bool, frames: Samples, source_frames: Samples) -> Samples {
    let ticks = soundcraft_time::to_samples(timing.ticks as f64 * frames as f64 / source_frames as f64).max(1);
    let anchor = session.tempo.samples_to_ticks(at, session.sample_rate);
    let (start, end) = if align_end { (anchor.saturating_sub(ticks), anchor) } else { (anchor, anchor.saturating_add(ticks)) };
    let time = |tick| session.tempo.tick_to_samples(tick, session.sample_rate);
    time(end).saturating_sub(time(start)).max(1)
}

/// Loads an audio file's bytes into an instrument track's Sampler as one undo step ("Load
/// Sampler Sample"): for files that have no path, such as one dropped into the browser. The same
/// checks as `mix.sampler_load`; not journaled, since the bytes can be large.
pub fn load_sampler_bytes(e: &mut Engine, track: TrackId, name: &str, bytes: &[u8]) -> Result<Value> {
    let before = e.session_arc();
    let r = crate::cmd::sampler::attach(e, track, name, bytes, None, Vec::new())?;
    e.push_undo("Load Sampler Sample", before);
    Ok(r)
}

/// Resolve each movie referenced by the session file `session` ([`stored_path`]): keep the
/// resolved path when its file exists, else look for a file of the same name next to the session
/// (moved projects) and relink. A movie whose stored path is refused, or resolves to a file that
/// is not there, and has no such copy is marked offline. Returns the movies still missing.
pub fn relink_videos(s: &mut Session, session: &Path) -> Vec<String> {
    let session_dir = session.parent().unwrap_or(Path::new(""));
    let mut missing = Vec::new();
    for v in &mut s.videos {
        v.offline = None;
        let p = stored_path(&v.path, session);
        // The UI opens `path` as it is: keep the checked path, not one relative to the working
        // directory.
        if let Ok(found) = &p
            && file_found(found)
        {
            v.path = found.to_string_lossy().into_owned();
            continue;
        }
        let name = Path::new(&v.path).file_name().map(PathBuf::from).unwrap_or_default();
        let near = [session_dir.join(&name), session_dir.join("Video Files").join(&name)]
            .into_iter()
            .find(|c| !name.as_os_str().is_empty() && file_found(c));
        match (near, p) {
            (Some(c), _) => v.path = c.to_string_lossy().into_owned(),
            // The movie is gone: mark it offline, so the Video track never opens the stored
            // string (which the working directory would resolve). The string itself is kept as
            // stored, so saving does not swap a path relative to the session for this folder's.
            (None, Ok(p)) => {
                missing.push(format!("{} (video)", p.display()));
                v.offline = Some("file not found".into());
            }
            (None, Err(why)) => {
                missing.push(format!("{} (video): {why}", v.path));
                v.offline = Some(why);
            }
        }
    }
    missing
}

#[cfg(test)]
mod rate_tests {
    use super::*;

    #[test]
    fn a_tiny_sample_rate_is_refused_before_it_is_converted() {
        let buf = |rate| AudioBuffer { sample_rate: rate, channels: vec![vec![0.5; 100]; 2] };
        assert!(at_rate(buf(1), 48_000, 1_000_000).is_err());
        let ok = at_rate(buf(8_000), 48_000, 1_000_000).unwrap();
        assert_eq!((ok.sample_rate, ok.frames()), (48_000, 600));
    }

    #[test]
    fn an_extreme_rate_expansion_is_refused_whatever_the_sample_budget() {
        let buf = |rate| AudioBuffer { sample_rate: rate, channels: vec![vec![0.5; 100]; 2] };
        // 100 frames at 300 Hz would fit the budget as 128 000 samples, but grow 640-fold.
        assert_eq!(at_rate(buf(300), 192_000, usize::MAX).unwrap_err(), RateError::Ratio { from: 300, to: 192_000 });
        assert!(at_rate(buf(1_500), 192_000, usize::MAX).is_ok(), "128-fold is the supported extreme");
        assert!(at_rate(buf(8_000), 768_000, usize::MAX).is_ok(), "the slowest file at the fastest session");
        // 128.86-fold: integer division would truncate it to 128 and let it through
        assert_eq!(at_rate(buf(1_490), 192_000, usize::MAX).unwrap_err(), RateError::Ratio { from: 1_490, to: 192_000 });
        // a short file that is only over the sample budget is a size refusal, not a rate one
        assert_eq!(at_rate(buf(48_000), 48_000, 10).unwrap_err(), RateError::TooLarge);
        assert!(RateError::Ratio { from: 300, to: 192_000 }.message("big").contains("300 Hz"));
    }
}
